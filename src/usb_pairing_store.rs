//! Host storage for USB pairing credentials. Pairing and authentication
//! are intentionally separate: a discovery serial is never proof of identity.
use std::{
    fs, io,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};

use crate::identity::{seal, unseal, write_atomic};

const FILE: &str = "usb-pairings.bin";
const VERSION: u32 = 1;

/// A random pairing identifier and a high-entropy secret established by the
/// pairing protocol. `device_hint` only helps find a candidate USB device.
#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PairingCredential {
    pub pairing_id: String,
    pub device_hint: String,
    pub secret: [u8; 32],
}

/// Discovery identifiers are only used to select a candidate. The caller
/// must authenticate the peer with its stored credential before streaming.
pub fn automatic_candidate<'a>(
    devices: &'a [crate::usb::UsbDevice],
    last_device_hint: Option<&str>,
    manually_disconnected: bool,
    another_operation_active: bool,
) -> Option<&'a crate::usb::UsbDevice> {
    if manually_disconnected || another_operation_active || devices.len() != 1 {
        return None;
    }
    let device = &devices[0];
    last_device_hint
        .filter(|hint| !hint.is_empty() && *hint == device.serial)
        .map(|_| device)
}

#[derive(Default, Serialize, Deserialize)]
struct PairingFile {
    version: u32,
    pairings: Vec<PairingCredential>,
}

/// Read without replacing corrupt or undecryptable files.
pub fn load(dir: &Path) -> Result<Vec<PairingCredential>> {
    let path = dir.join(FILE);
    let sealed = match fs::read(&path) {
        Ok(bytes) => bytes,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(err) => return Err(err).context("read USB pairing store"),
    };
    let plain = unseal(&sealed).context("decrypt USB pairing store")?;
    let file: PairingFile = serde_json::from_slice(&plain).context("parse USB pairing store")?;
    ensure!(
        file.version == VERSION,
        "unsupported USB pairing store version"
    );
    validate(&file.pairings)?;
    Ok(file.pairings)
}

/// Atomically replace a sealed store. A failed write leaves the old
/// file untouched; the caller must not report a completed two-sided pairing
/// until both peers have acknowledged durable storage.
pub fn save(dir: &Path, pairings: &[PairingCredential]) -> Result<()> {
    save_to(dir, FILE, pairings)
}

fn save_to(dir: &Path, name: &str, pairings: &[PairingCredential]) -> Result<()> {
    validate(pairings)?;
    let file = PairingFile {
        version: VERSION,
        pairings: pairings.to_vec(),
    };
    let plain = serde_json::to_vec(&file)?;
    let protected = seal(&plain).context("protect USB pairing store")?;
    fs::create_dir_all(dir).context("create USB pairing store directory")?;
    write_atomic(&dir.join(name), &protected)
}

/// Keep the live store intact even if the pairing future is dropped while awaiting Ready.
pub(crate) struct PendingPairing {
    path: PathBuf,
    previous: Vec<PairingCredential>,
}

impl PendingPairing {
    pub(crate) fn stage(dir: &Path, cred: &PairingCredential) -> Result<Self> {
        let previous = load(dir)?;
        ensure!(
            previous
                .iter()
                .all(|item| item.pairing_id != cred.pairing_id
                    || item.device_hint == cred.device_hint),
            "USB pairing identifier belongs to another device"
        );
        let mut next = previous.clone();
        next.retain(|item| item.device_hint != cred.device_hint);
        next.push(cred.clone());
        let name = format!(".{FILE}.{}.pending", uuid::Uuid::new_v4());
        save_to(dir, &name, &next)?;
        Ok(Self {
            path: dir.join(name),
            previous,
        })
    }

    pub(crate) fn commit(self) -> Result<()> {
        let dir = self
            .path
            .parent()
            .context("missing USB pairing directory")?;
        ensure!(
            load(dir)? == self.previous,
            "USB pairing store changed during pairing"
        );
        fs::rename(&self.path, dir.join(FILE)).context("commit USB pairing store")
    }
}

impl Drop for PendingPairing {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

pub fn remove(dir: &Path, pairing_id: &str) -> Result<Vec<PairingCredential>> {
    let mut list = load(dir)?;
    list.retain(|item| item.pairing_id != pairing_id);
    save(dir, &list)?;
    Ok(list)
}

fn validate(pairings: &[PairingCredential]) -> Result<()> {
    for (index, item) in pairings.iter().enumerate() {
        ensure!(!item.pairing_id.is_empty(), "empty USB pairing identifier");
        ensure!(
            item.secret.iter().any(|byte| *byte != 0),
            "invalid USB pairing secret"
        );
        ensure!(
            pairings[..index]
                .iter()
                .all(|other| other.pairing_id != item.pairing_id),
            "duplicate USB pairing identifier"
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dpapi_roundtrip_and_corruption_preserves_file() {
        let dir =
            std::env::temp_dir().join(format!("strokespan-usb-store-{}", uuid::Uuid::new_v4()));
        let item = PairingCredential {
            pairing_id: "pair-1".into(),
            device_hint: "device".into(),
            secret: [42; 32],
        };
        assert!(load(&dir).unwrap().is_empty());
        save(&dir, std::slice::from_ref(&item)).unwrap();
        assert!(load(&dir).unwrap() == vec![item.clone()]);
        let path = dir.join(FILE);
        #[cfg(windows)]
        {
            assert!(
                !fs::read(&path)
                    .unwrap()
                    .windows(item.pairing_id.len())
                    .any(|w| w == item.pairing_id.as_bytes())
            );
        }
        assert!(save(&dir, &[item.clone(), item.clone()]).is_err());
        assert!(load(&dir).unwrap() == vec![item]);
        save(&dir, &[]).unwrap();
        assert!(load(&dir).unwrap().is_empty());
        fs::write(&path, b"corrupt").unwrap();
        assert!(load(&dir).is_err());
        assert_eq!(fs::read(&path).unwrap(), b"corrupt");
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn auto_candidate_requires_one_matching_device_and_no_manual_stop() {
        let device = crate::usb::UsbDevice {
            device_id: 1,
            serial: "one".into(),
            product_id: None,
        };
        let devices = vec![device.clone()];
        assert!(automatic_candidate(&devices, Some("one"), false, false).is_some());
        assert!(automatic_candidate(&devices, Some("other"), false, false).is_none());
        assert!(automatic_candidate(&devices, Some("one"), true, false).is_none());
        assert!(automatic_candidate(&devices, Some("one"), false, true).is_none());
        assert!(
            automatic_candidate(&[device.clone(), device], Some("one"), false, false).is_none()
        );
    }
}
