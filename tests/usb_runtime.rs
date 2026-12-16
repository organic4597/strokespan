use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use anyhow::Result;
use futures_util::{SinkExt, StreamExt};
use pencil_display::protocol::{ClickButton, DisplayRect, PenPhase, PixelPen};
use pencil_display::session::{FrameSource, PenSink, SessionBackend};
use pencil_display::usb_runtime::RunningUsbSession;
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::mpsc;
use tokio::time::timeout;
use tokio_tungstenite::tungstenite::Message;

const CODE: &str = "0123456789abcdef0123456789abcdef";

struct Backend {
    opens: AtomicUsize,
    sent: AtomicUsize,
    events: mpsc::UnboundedSender<PixelPen>,
}

struct Screen(Option<Vec<u8>>);
struct Pen(mpsc::UnboundedSender<PixelPen>);

impl FrameSource for Screen {
    fn next_jpeg(&mut self) -> Result<Option<Vec<u8>>> {
        Ok(self.0.take())
    }
}

impl PenSink for Pen {
    fn inject(&mut self, pen: PixelPen) -> Result<()> {
        self.0.send(pen)?;
        Ok(())
    }
}

impl SessionBackend for Backend {
    fn video_started(&self, format: &'static str) {
        assert_eq!(format, "JPEG");
        self.sent.fetch_add(1, Ordering::SeqCst);
    }

    fn open_capture(&self, _: DisplayRect) -> Result<Box<dyn FrameSource>> {
        self.opens.fetch_add(1, Ordering::SeqCst);
        Ok(Box::new(Screen(Some(vec![1, 2, 3]))))
    }

    fn open_pen(&self) -> Result<Box<dyn PenSink>> {
        self.opens.fetch_add(1, Ordering::SeqCst);
        Ok(Box::new(Pen(self.events.clone())))
    }
}

async fn exercise(token: &str, drag: bool) -> Result<()> {
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let client = TcpStream::connect(listener.local_addr()?).await?;
    let (peer, _) = listener.accept().await?;
    let (events, mut received) = mpsc::unbounded_channel();
    let backend = Arc::new(Backend {
        opens: AtomicUsize::new(0),
        sent: AtomicUsize::new(0),
        events,
    });
    let start = RunningUsbSession::from_stream(
        Box::new(client),
        "test".into(),
        token.into(),
        backend.clone(),
        DisplayRect::new(0, 0, 100, 100).unwrap(),
        Duration::from_millis(10),
    );
    let handshake = async {
        let mut ws = tokio_tungstenite::accept_async(peer).await.unwrap();
        let auth = ws.next().await.unwrap().unwrap();
        let body: serde_json::Value = serde_json::from_str(auth.to_text().unwrap()).unwrap();
        assert_eq!(body["usb_token"], token);
        assert_eq!(backend.opens.load(Ordering::SeqCst), 0);
        let reply = if body["usb_token"] == CODE {
            "ready"
        } else {
            "denied"
        };
        ws.send(Message::Text(reply.into())).await.unwrap();
        ws
    };
    let (session, mut ws) = tokio::join!(start, handshake);
    if token != CODE {
        assert!(session.is_err());
        assert_eq!(backend.opens.load(Ordering::SeqCst), 0);
        return Ok(());
    }
    let session = session?;
    assert_eq!(
        ws.next().await.unwrap()?,
        Message::Binary(vec![1, 2, 3].into())
    );
    let sample = serde_json::json!({
        "phase":"down", "x":0.5, "y":0.5, "pressure":0.5,
        "tilt_x":0, "tilt_y":0, "click":drag.then_some("drag")
    });
    ws.send(Message::Text(sample.to_string().into())).await?;
    assert_eq!(received.recv().await.unwrap().phase, PenPhase::Down);
    if drag {
        session.stop().await?;
    } else {
        drop(ws);
        let _ = session.wait().await;
    }
    let up = received.try_recv()?;
    assert_eq!(up.phase, PenPhase::Up);
    assert_eq!(up.click, drag.then_some(ClickButton::Drag));
    assert_eq!(up.pressure, 0);
    assert!(received.try_recv().is_err());
    Ok(())
}

#[tokio::test]
async fn rejects_wrong_code_before_capture() -> Result<()> {
    timeout(Duration::from_secs(8), exercise(&"f".repeat(32), false)).await?
}

#[tokio::test]
async fn cable_loss_releases_pen() -> Result<()> {
    timeout(Duration::from_secs(8), exercise(CODE, false)).await?
}

#[tokio::test]
async fn manual_stop_releases_mouse_drag() -> Result<()> {
    timeout(Duration::from_secs(8), exercise(CODE, true)).await?
}

mod v2_pairing_tests {
    use super::*;
    use futures_util::{SinkExt, StreamExt};
    use pencil_display::usb_auth::{
        PROTOCOL_VERSION, WireMsg, derive_pair_keys, from_hex, pair_proof, resume_proof, to_hex,
    };
    use pencil_display::usb_pairing_store;
    use ring::agreement::{self, EphemeralPrivateKey, UnparsedPublicKey, X25519};
    use ring::rand::{SecureRandom, SystemRandom};
    use tokio::net::TcpListener;
    use tokio_tungstenite::accept_async;
    use tokio_tungstenite::tungstenite::Message;

    fn v2_backend() -> Arc<Backend> {
        let (tx, _rx) = mpsc::unbounded_channel();
        Arc::new(Backend {
            opens: AtomicUsize::new(0),
            sent: AtomicUsize::new(0),
            events: tx,
        })
    }

    fn temp_dir() -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("strokespan-usb-v2-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[tokio::test]
    #[ignore = "CI supplies the compiled Swift CryptoKit peer"]
    async fn swift_wire_peer() -> Result<()> {
        use pencil_display::usb::UsbStream;
        use pencil_display::usb_auth::{pair_client, resume_client};
        use std::io::{BufRead, BufReader, Write};
        use std::process::{Command, Stdio};
        let mut process = Command::new(std::env::var("SWIFT_USB_PEER")?)
            .arg("--wire-peer")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()?;
        let mut input = process.stdin.take().unwrap();
        let mut output = BufReader::new(process.stdout.take().unwrap());
        let (a, b) = tokio::io::duplex(8192);
        let stream: Box<dyn UsbStream> = Box::new(a);
        let dir = temp_dir();
        let host = async {
            let (mut socket, _) =
                tokio_tungstenite::client_async("ws://localhost/usb", stream).await?;
            let (cred, _) = pair_client(&mut socket, "004219", "ipad", &dir).await?;
            resume_client(&mut socket, &cred).await
        };
        let ipad = async {
            let mut socket = accept_async(b).await?;
            for _ in 0..4 {
                let msg = socket.next().await.unwrap()?;
                writeln!(input, "{}", msg.to_text()?)?;
                let mut reply = String::new();
                anyhow::ensure!(output.read_line(&mut reply)? > 0, "Swift peer closed");
                socket
                    .send(Message::Text(reply.trim_end().to_owned().into()))
                    .await?;
            }
            Ok::<_, anyhow::Error>(())
        };
        let result = tokio::try_join!(host, ipad);
        drop(input);
        let status = process.wait()?;
        std::fs::remove_dir_all(dir)?;
        result?;
        assert!(status.success());
        Ok(())
    }

    enum Ack {
        Ready,
        StorageFailure,
        Mismatch,
        Stall(tokio::sync::oneshot::Sender<()>),
    }

    async fn mock_ipad_pair_server(
        expected_code: &'static str,
        pairing_id: &'static str,
        ack: Ack,
    ) -> (
        std::net::SocketAddr,
        tokio::task::JoinHandle<Option<[u8; 32]>>,
    ) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let handle = tokio::spawn(async move {
            let (tcp, _) = listener.accept().await.unwrap();
            let mut ws = accept_async(tcp).await.unwrap();
            let Some(Ok(Message::Text(txt))) = ws.next().await else {
                return None;
            };
            let WireMsg::PairHello {
                v: 2,
                c_pub,
                c_nonce,
                ..
            } = serde_json::from_str(&txt).unwrap()
            else {
                return None;
            };
            let c_pub = from_hex::<32>(&c_pub).unwrap();
            let c_nonce = from_hex::<16>(&c_nonce).unwrap();

            let rng = SystemRandom::new();
            let s_priv = EphemeralPrivateKey::generate(&X25519, &rng).unwrap();
            let s_pub: [u8; 32] = s_priv
                .compute_public_key()
                .unwrap()
                .as_ref()
                .try_into()
                .unwrap();
            let mut s_nonce = [0u8; 16];
            rng.fill(&mut s_nonce).unwrap();

            let shared: [u8; 32] = agreement::agree_ephemeral(
                s_priv,
                &UnparsedPublicKey::new(&X25519, &c_pub),
                |r| -> Result<[u8; 32], ()> { Ok(r.try_into().unwrap()) },
            )
            .unwrap()
            .unwrap();
            let (auth_key, secret) =
                derive_pair_keys(&shared, &c_pub, &s_pub, &c_nonce, &s_nonce, expected_code);
            let s_proof = pair_proof(
                &auth_key,
                b"server-proof:",
                &c_pub,
                &s_pub,
                &c_nonce,
                &s_nonce,
            );

            let challenge = serde_json::to_string(&WireMsg::PairChallenge {
                v: PROTOCOL_VERSION,
                s_pub: to_hex(&s_pub),
                s_nonce: to_hex(&s_nonce),
                s_proof: to_hex(&s_proof),
                pairing_id: pairing_id.into(),
            })
            .unwrap();
            ws.send(Message::Text(challenge.into())).await.unwrap();

            let Some(Ok(Message::Text(fin))) = ws.next().await else {
                return None;
            };
            match serde_json::from_str::<WireMsg>(&fin).unwrap() {
                WireMsg::PairFinish { v: 2, c_proof } => {
                    let expected_c = pair_proof(
                        &auth_key,
                        b"client-proof:",
                        &c_pub,
                        &s_pub,
                        &c_nonce,
                        &s_nonce,
                    );
                    assert_eq!(from_hex::<32>(&c_proof).unwrap(), expected_c);
                }
                _ => return None,
            }

            if let Ack::Stall(finished) = ack {
                finished.send(()).unwrap();
                let _ = ws.next().await;
                return None;
            }
            if matches!(ack, Ack::StorageFailure) {
                let err = serde_json::to_string(&WireMsg::Error {
                    v: PROTOCOL_VERSION,
                    code: "ipad_storage_failed".into(),
                })
                .unwrap();
                ws.send(Message::Text(err.into())).await.unwrap();
                return None;
            }

            let ready = serde_json::to_string(&WireMsg::Ready {
                codecs: vec![],
                v: PROTOCOL_VERSION,
                paired: true,
                pairing_id: if matches!(ack, Ack::Mismatch) {
                    "other"
                } else {
                    pairing_id
                }
                .into(),
            })
            .unwrap();
            ws.send(Message::Text(ready.into())).await.unwrap();
            while let Some(Ok(msg)) = ws.next().await {
                if matches!(msg, Message::Close(_)) {
                    break;
                }
            }
            Some(secret)
        });
        (addr, handle)
    }

    async fn mock_ipad_resume_server(
        stored: Option<(&'static str, [u8; 32])>,
    ) -> std::net::SocketAddr {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let (tcp, _) = listener.accept().await.unwrap();
            let mut ws = accept_async(tcp).await.unwrap();
            let Some(Ok(Message::Text(txt))) = ws.next().await else {
                return;
            };
            let WireMsg::ResumeHello {
                v: 2,
                pairing_id,
                c_nonce,
                ..
            } = serde_json::from_str(&txt).unwrap()
            else {
                return;
            };
            let c_nonce = from_hex::<16>(&c_nonce).unwrap();
            let Some((expected_id, secret)) = stored else {
                let err = serde_json::to_string(&WireMsg::Error {
                    v: PROTOCOL_VERSION,
                    code: "unknown_pairing".into(),
                })
                .unwrap();
                let _ = ws.send(Message::Text(err.into())).await;
                return;
            };
            assert_eq!(pairing_id, expected_id);
            let s_nonce = [0x77u8; 16];
            let s_proof = resume_proof(&secret, b"resume-server:", &pairing_id, &c_nonce, &s_nonce);
            let ch = serde_json::to_string(&WireMsg::ResumeChallenge {
                v: PROTOCOL_VERSION,
                s_nonce: to_hex(&s_nonce),
                s_proof: to_hex(&s_proof),
            })
            .unwrap();
            ws.send(Message::Text(ch.into())).await.unwrap();
            let Some(Ok(Message::Text(fin))) = ws.next().await else {
                return;
            };
            let WireMsg::ResumeFinish { v: 2, c_proof } = serde_json::from_str(&fin).unwrap()
            else {
                return;
            };
            let expected_c =
                resume_proof(&secret, b"resume-client:", &pairing_id, &c_nonce, &s_nonce);
            assert_eq!(from_hex::<32>(&c_proof).unwrap(), expected_c);
            let ready = serde_json::to_string(&WireMsg::Ready {
                codecs: vec![],
                v: PROTOCOL_VERSION,
                paired: true,
                pairing_id,
            })
            .unwrap();
            ws.send(Message::Text(ready.into())).await.unwrap();
            while let Some(Ok(msg)) = ws.next().await {
                if matches!(msg, Message::Close(_)) {
                    break;
                }
            }
        });
        addr
    }

    #[tokio::test]
    async fn v2_resume_reports_first_usb_frame_and_stops() -> Result<()> {
        let secret = [0x19; 32];
        let credential = usb_pairing_store::PairingCredential {
            pairing_id: "saved".into(),
            device_hint: "ipad".into(),
            secret,
        };
        let backend = v2_backend();
        let addr = mock_ipad_resume_server(Some(("saved", secret))).await;
        let session = RunningUsbSession::resume_v2_from_stream(
            Box::new(TcpStream::connect(addr).await?),
            "ipad".into(),
            &credential,
            backend.clone(),
            DisplayRect::new(0, 0, 100, 100).unwrap(),
            Duration::from_millis(16),
        )
        .await?;
        timeout(Duration::from_secs(2), async {
            while backend.sent.load(Ordering::SeqCst) == 0 {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await?;
        let (stop, stopped) = tokio::sync::oneshot::channel();
        stop.send(()).unwrap();
        timeout(Duration::from_secs(2), session.wait_or_stop(stopped)).await??;
        assert_eq!(backend.sent.load(Ordering::SeqCst), 1);
        Ok(())
    }

    #[tokio::test]
    async fn v2_pair_leading_zero_persists_and_resumes_cleanly() {
        let dir = temp_dir();
        let previous = usb_pairing_store::PairingCredential {
            pairing_id: "old".into(),
            device_hint: "ipad-serial-1".into(),
            secret: [7; 32],
        };
        usb_pairing_store::save(&dir, &[previous]).unwrap();
        let (addr, server_handle) =
            mock_ipad_pair_server("004219", "pair-uuid-1", Ack::Ready).await;
        let stream = Box::new(tokio::net::TcpStream::connect(addr).await.unwrap());
        let (session, cred) = RunningUsbSession::pair_v2_from_stream(
            stream,
            "ipad-serial-1".into(),
            "004219".into(),
            &dir,
            v2_backend(),
            DisplayRect::new(0, 0, 100, 100).unwrap(),
            Duration::from_millis(20),
        )
        .await
        .unwrap();
        session.stop().await.unwrap();
        let server_secret = server_handle.await.unwrap().unwrap();
        assert_eq!(cred.pairing_id, "pair-uuid-1");
        assert_eq!(cred.secret, server_secret);
        assert!(usb_pairing_store::load(&dir).unwrap() == vec![cred.clone()]);

        // Now resume with persisted credential without any 6-digit code
        let resume_addr = mock_ipad_resume_server(Some(("pair-uuid-1", server_secret))).await;
        let stream2 = Box::new(tokio::net::TcpStream::connect(resume_addr).await.unwrap());
        let cred = usb_pairing_store::load(&dir).unwrap().pop().unwrap();
        let resumed = RunningUsbSession::resume_v2_from_stream(
            stream2,
            "ipad-serial-1".into(),
            &cred,
            v2_backend(),
            DisplayRect::new(0, 0, 100, 100).unwrap(),
            Duration::from_millis(20),
        )
        .await
        .unwrap();
        resumed.stop().await.unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn v2_pair_ipad_storage_failure_rolls_back_host_store() {
        let dir = temp_dir();
        let (addr, _server_handle) =
            mock_ipad_pair_server("012345", "pair-uuid-2", Ack::StorageFailure).await;
        let stream = Box::new(tokio::net::TcpStream::connect(addr).await.unwrap());
        let err = RunningUsbSession::pair_v2_from_stream(
            stream,
            "ipad-serial-2".into(),
            "012345".into(),
            &dir,
            v2_backend(),
            DisplayRect::new(0, 0, 100, 100).unwrap(),
            Duration::from_millis(20),
        )
        .await;
        assert!(err.is_err());
        assert!(usb_pairing_store::load(&dir).unwrap().is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn v2_repair_preserves_previous_store_until_matching_ready() {
        let dir = temp_dir();
        let previous = usb_pairing_store::PairingCredential {
            pairing_id: "old".into(),
            device_hint: "ipad".into(),
            secret: [7; 32],
        };
        usb_pairing_store::save(&dir, std::slice::from_ref(&previous)).unwrap();
        let (tx, rx) = tokio::sync::oneshot::channel();
        let (stalled, _waiting) = tokio::sync::oneshot::channel();
        for (ack, cancel) in [
            (Ack::StorageFailure, None),
            (Ack::Mismatch, None),
            (Ack::Stall(tx), Some(rx)),
            (Ack::Stall(stalled), None),
        ] {
            let expect_timeout = matches!(ack, Ack::Stall(_)) && cancel.is_none();
            let (addr, server) = mock_ipad_pair_server("000001", "new", ack).await;
            let stream = Box::new(TcpStream::connect(addr).await.unwrap());
            let start = RunningUsbSession::pair_v2_from_stream(
                stream,
                "ipad".into(),
                "000001".into(),
                &dir,
                v2_backend(),
                DisplayRect::new(0, 0, 100, 100).unwrap(),
                Duration::from_millis(20),
            );
            if let Some(cancel) = cancel {
                tokio::select! {
                    result = cancel => result.unwrap(),
                    _ = start => panic!("pairing ended before cancellation"),
                }
            } else {
                let err = timeout(Duration::from_secs(12), start)
                    .await
                    .unwrap()
                    .err()
                    .unwrap();
                assert_eq!(err.is::<tokio::time::error::Elapsed>(), expect_timeout);
            }
            server.await.unwrap();
            assert!(usb_pairing_store::load(&dir).unwrap() == std::slice::from_ref(&previous));
            assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[tokio::test]
    async fn v2_silent_websocket_peer_times_out_before_capture() {
        let (client, _silent_peer) = tokio::io::duplex(4096);
        let backend = v2_backend();
        let cred = usb_pairing_store::PairingCredential {
            pairing_id: "old".into(),
            device_hint: "ipad".into(),
            secret: [7; 32],
        };
        let start = RunningUsbSession::resume_v2_from_stream(
            Box::new(client),
            "ipad".into(),
            &cred,
            backend.clone(),
            DisplayRect::new(0, 0, 100, 100).unwrap(),
            Duration::from_millis(20),
        );
        let err = timeout(Duration::from_secs(7), start)
            .await
            .expect("unbounded upgrade")
            .err()
            .unwrap();
        assert!(err.is::<tokio::time::error::Elapsed>());
        assert_eq!(backend.opens.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn v2_pair_wrong_code_and_revoked_resume_fail_without_downgrade() {
        let dir = temp_dir();
        let (addr, _) = mock_ipad_pair_server("012345", "pair-uuid-3", Ack::Ready).await;
        let stream = Box::new(tokio::net::TcpStream::connect(addr).await.unwrap());
        let err = RunningUsbSession::pair_v2_from_stream(
            stream,
            "ipad-serial-3".into(),
            "999999".into(),
            &dir,
            v2_backend(),
            DisplayRect::new(0, 0, 100, 100).unwrap(),
            Duration::from_millis(20),
        )
        .await;
        assert!(err.is_err());
        assert!(usb_pairing_store::load(&dir).unwrap().is_empty());

        let resume_addr = mock_ipad_resume_server(None).await;
        let stream2 = Box::new(tokio::net::TcpStream::connect(resume_addr).await.unwrap());
        let fake_cred = usb_pairing_store::PairingCredential {
            pairing_id: "revoked-1".into(),
            device_hint: "ipad-serial-3".into(),
            secret: [9u8; 32],
        };
        let err2 = RunningUsbSession::resume_v2_from_stream(
            stream2,
            "ipad-serial-3".into(),
            &fake_cred,
            v2_backend(),
            DisplayRect::new(0, 0, 100, 100).unwrap(),
            Duration::from_millis(20),
        )
        .await;
        assert!(err2.is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
