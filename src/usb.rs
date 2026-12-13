//! Apple usbmuxd protocol. Only the local Apple device service is contacted.
//! The device must already be paired using the OS "Trust this computer" flow.
use anyhow::{Context, Result, ensure};
use plist::{Dictionary, Value};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

pub const DEVICE_PORT: u16 = 45903;
const MAX_REPLY: usize = 1024 * 1024;

pub trait UsbStream: AsyncRead + AsyncWrite + Send + Unpin {}
impl<T: AsyncRead + AsyncWrite + Send + Unpin> UsbStream for T {}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UsbDevice {
    pub device_id: u64,
    pub serial: String,
    pub product_id: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UsbProbe {
    ServiceUnavailable,
    Ready(Vec<UsbDevice>),
}

pub async fn probe_devices() -> Result<UsbProbe> {
    tokio::time::timeout(std::time::Duration::from_secs(3), async {
        let mut list = match daemon().await {
            Ok(stream) => stream,
            Err(err) => {
                if let Some(io) = err.downcast_ref::<std::io::Error>()
                    && matches!(
                        io.kind(),
                        std::io::ErrorKind::ConnectionRefused | std::io::ErrorKind::NotFound
                    )
                {
                    return Ok(UsbProbe::ServiceUnavailable);
                }
                return Err(err);
            }
        };
        let reply = exchange(&mut list, message("ListDevices")).await?;
        Ok(UsbProbe::Ready(parse_devices(&reply)?))
    })
    .await
    .context("Apple device service timed out")?
}

fn parse_devices(reply: &Dictionary) -> Result<Vec<UsbDevice>> {
    let devices = reply
        .get("DeviceList")
        .and_then(Value::as_array)
        .context("Apple device service returned no device list")?;
    let mut candidates = Vec::new();
    for entry in devices {
        let Some(properties) = entry
            .as_dictionary()
            .and_then(|d| d.get("Properties"))
            .and_then(Value::as_dictionary)
        else {
            continue;
        };
        if properties.get("ConnectionType").and_then(Value::as_string) != Some("USB") {
            continue;
        }
        let Some(id) = entry
            .as_dictionary()
            .and_then(|d| d.get("DeviceID"))
            .and_then(Value::as_unsigned_integer)
        else {
            continue;
        };
        let name = properties
            .get("SerialNumber")
            .and_then(Value::as_string)
            .unwrap_or("");
        candidates.push(UsbDevice {
            device_id: id,
            serial: name.to_owned(),
            product_id: properties
                .get("ProductID")
                .and_then(Value::as_unsigned_integer),
        });
    }
    Ok(candidates)
}

pub async fn connect(serial: Option<&str>) -> Result<Box<dyn UsbStream>> {
    connect_device(resolve_device(serial).await?.device_id).await
}

pub async fn resolve_device(serial: Option<&str>) -> Result<UsbDevice> {
    let UsbProbe::Ready(mut candidates) = probe_devices().await? else {
        anyhow::bail!("Apple device service unavailable. Start Apple Devices or usbmuxd");
    };
    candidates.retain(|device| serial.is_none_or(|selected| selected == device.serial));
    ensure!(
        candidates.len() == 1,
        "connect exactly one trusted USB iPad, or use --usb-device <serial>. Found {} matching USB devices",
        candidates.len()
    );
    Ok(candidates.swap_remove(0))
}

pub async fn connect_device(device_id: u64) -> Result<Box<dyn UsbStream>> {
    let mut stream = daemon().await?;
    let mut request = message("Connect");
    request.insert("DeviceID".into(), Value::Integer(device_id.into()));
    request.insert(
        "PortNumber".into(),
        Value::Integer(u64::from(DEVICE_PORT.to_be()).into()),
    );
    let reply = exchange(&mut stream, request).await?;
    ensure!(
        reply.get("Number").and_then(Value::as_unsigned_integer) == Some(0),
        "USB port {DEVICE_PORT} unavailable. iPad에서 이 컴퓨터를 신뢰하고 Listen over USB를 실행하세요."
    );
    Ok(stream)
}

async fn daemon() -> Result<Box<dyn UsbStream>> {
    #[cfg(windows)]
    {
        let stream = tokio::net::TcpStream::connect(("127.0.0.1", 27015))
            .await
            .context("start Apple Mobile Device Service (install Apple Devices/iTunes drivers)")?;
        stream.set_nodelay(true)?;
        Ok(Box::new(stream))
    }
    #[cfg(unix)]
    {
        Ok(Box::new(
            tokio::net::UnixStream::connect("/var/run/usbmuxd")
                .await
                .context("connect to Apple's local usbmuxd service")?,
        ))
    }
}

fn message(kind: &str) -> Dictionary {
    let mut d = Dictionary::new();
    for (key, value) in [
        ("MessageType", kind),
        ("ClientVersionString", "StrokeSpan"),
        ("ProgName", "StrokeSpan"),
    ] {
        d.insert(key.into(), Value::String(value.into()));
    }
    d
}

async fn exchange<S: AsyncRead + AsyncWrite + Unpin + ?Sized>(
    stream: &mut S,
    request: Dictionary,
) -> Result<Dictionary> {
    let mut payload = Vec::new();
    Value::Dictionary(request).to_writer_xml(&mut payload)?;
    let mut header = Vec::with_capacity(16);
    for value in [(payload.len() + 16) as u32, 1, 8, 1] {
        header.extend_from_slice(&value.to_le_bytes());
    }
    stream.write_all(&header).await?;
    stream.write_all(&payload).await?;
    stream.flush().await?;
    let size = stream.read_u32_le().await? as usize;
    let version = stream.read_u32_le().await?;
    let kind = stream.read_u32_le().await?;
    let tag = stream.read_u32_le().await?;
    ensure!(
        (16..=MAX_REPLY).contains(&size) && version == 1 && kind == 8 && tag == 1,
        "invalid usbmuxd response header"
    );
    let mut bytes = vec![0; size - 16];
    stream.read_exact(&mut bytes).await?;
    Value::from_reader(std::io::Cursor::new(bytes))?
        .into_dictionary()
        .context("usbmuxd response is not a dictionary")
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn filters_network_devices_and_preserves_usb_metadata() {
        let mut reply = Dictionary::new();
        assert!(parse_devices(&reply).is_err());
        reply.insert("DeviceList".into(), Value::Array(vec![]));
        assert!(parse_devices(&reply).unwrap().is_empty());
        let mut entries = Vec::new();
        for (id, kind) in [(1_u64, "Network"), (2, "USB"), (3, "USB")] {
            let mut props = Dictionary::new();
            props.insert("ConnectionType".into(), Value::String(kind.into()));
            props.insert("SerialNumber".into(), Value::String(format!("dev{id}")));
            props.insert("ProductID".into(), Value::Integer(42.into()));
            let mut entry = Dictionary::new();
            entry.insert("Properties".into(), Value::Dictionary(props));
            entry.insert("DeviceID".into(), Value::Integer(id.into()));
            entries.push(Value::Dictionary(entry));
            reply.insert("DeviceList".into(), Value::Array(entries.clone()));
            let devices = parse_devices(&reply).unwrap();
            assert_eq!(devices.len(), id as usize - 1);
            if let Some(last) = devices.last() {
                assert_eq!(last.device_id, id);
                assert_eq!(last.serial, format!("dev{id}"));
                assert_eq!(last.product_id, Some(42));
            }
        }
    }

    #[tokio::test]
    async fn framing_accepts_valid_reply_and_rejects_unbounded_length() {
        for valid in [true, false] {
            let (mut client, mut server) = tokio::io::duplex(8192);
            let task = tokio::spawn(async move {
                let size = server.read_u32_le().await.unwrap() as usize;
                let mut rest = vec![0; size - 4];
                server.read_exact(&mut rest).await.unwrap();
                assert_eq!(u32::from_le_bytes(rest[..4].try_into().unwrap()), 1);
                let mut d = Dictionary::new();
                d.insert("Number".into(), Value::Integer(0.into()));
                let mut body = vec![];
                Value::Dictionary(d).to_writer_xml(&mut body).unwrap();
                for value in [
                    if valid {
                        (body.len() + 16) as u32
                    } else {
                        u32::MAX
                    },
                    1,
                    8,
                    1,
                ] {
                    server.write_u32_le(value).await.unwrap();
                }
                if valid {
                    server.write_all(&body).await.unwrap();
                }
            });
            assert_eq!(
                exchange(&mut client, message("Connect")).await.is_ok(),
                valid
            );
            task.await.unwrap();
        }
    }
}
