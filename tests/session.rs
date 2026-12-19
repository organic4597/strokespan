use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::Result;
use futures_util::{SinkExt, StreamExt};
use jpeg_encoder::{ColorType, Encoder};
use pencil_display::protocol::{DisplayRect, PenPhase, PixelPen};
use pencil_display::session::{
    BoundSessionServer, FrameSource, InputEvent, PenSink, SESSION_PATH, SessionBackend,
    SessionServerOptions,
};
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::{verify_tls12_signature, verify_tls13_signature};
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{ClientConfig, DigitallySignedStruct, SignatureScheme};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::sync::Notify;
use tokio::time::timeout;
use tokio_rustls::TlsConnector;
use tokio_rustls::client::TlsStream;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::http::{HeaderValue, StatusCode, header};
use tokio_tungstenite::tungstenite::{Error as WsError, Message as WsMessage};
use tokio_tungstenite::{WebSocketStream, client_async};

const TEST_TIMEOUT: Duration = Duration::from_secs(5);

struct TestFrameSource {
    counter: u8,
}

impl FrameSource for TestFrameSource {
    fn next_jpeg(&mut self) -> Result<Option<Vec<u8>>> {
        self.counter = self.counter.wrapping_add(1);
        let mut pixels = vec![0u8; 16 * 16 * 4];
        for chunk in pixels.as_chunks_mut::<4>().0 {
            chunk[0] = self.counter;
            chunk[1] = 128;
            chunk[2] = 200;
            chunk[3] = 255;
        }
        let mut frame = Vec::new();
        Encoder::new(&mut frame, 80).encode(&pixels, 16, 16, ColorType::Bgra)?;
        Ok(Some(frame))
    }
}

struct RecordingPenSink {
    fail_at: &'static [usize],
    events: Arc<Mutex<Vec<PixelPen>>>,
    notify: Arc<Notify>,
}

impl PenSink for RecordingPenSink {
    fn inject(&mut self, pen: PixelPen) -> Result<()> {
        self.events.lock().unwrap().push(pen);
        self.notify.notify_waiters();
        anyhow::ensure!(
            !self.fail_at.contains(&self.events.lock().unwrap().len()),
            "device unavailable"
        );
        Ok(())
    }
}

#[derive(Clone, Default)]
struct RecordingOverlay(Arc<Mutex<usize>>);
impl pencil_display::session::OverlaySink for RecordingOverlay {
    fn replace(&mut self, snapshot: &pencil_display::protocol::OverlaySnapshot) -> Result<()> {
        *self.0.lock().unwrap() = snapshot.strokes.iter().map(|s| s.points.len() / 3).sum();
        Ok(())
    }
}

struct TestBackend {
    overlay: RecordingOverlay,
    audio: Mutex<Option<tokio::sync::broadcast::Sender<axum::body::Bytes>>>,
    fail_at: &'static [usize],
    events: Arc<Mutex<Vec<PixelPen>>>,
    notify: Arc<Notify>,
}

impl TestBackend {
    fn new() -> Self {
        Self {
            overlay: RecordingOverlay::default(),
            audio: Mutex::new(None),
            fail_at: &[],
            events: Arc::new(Mutex::new(Vec::new())),
            notify: Arc::new(Notify::new()),
        }
    }
}

struct StaticScreen {
    codec: pencil_display::video::Codec,
}
impl pencil_display::video::Encoder for StaticScreen {
    fn next(&mut self, force_idr: bool) -> Result<Option<Vec<u8>>> {
        if force_idr {
            let keyframe = match self.codec {
                pencil_display::video::Codec::H264 => {
                    vec![0, 0, 1, 0x67, 2, 0, 0, 1, 0x68, 3, 0, 0, 1, 0x65, 0x80]
                }
                pencil_display::video::Codec::Hevc => vec![
                    0, 0, 1, 0x40, 0x01, 0x0c, 0, 0, 1, 0x42, 0x01, 0x0c, 0, 0, 1, 0x44, 0x01,
                    0x0c, 0, 0, 1, 0x26, 0x01, 0x0c,
                ],
            };
            return Ok(Some(keyframe));
        }
        std::thread::sleep(Duration::from_millis(2));
        Ok(None)
    }
}
impl SessionBackend for TestBackend {
    fn audio_enabled(&self) -> bool {
        true
    }
    fn start_audio(
        &self,
        sender: tokio::sync::broadcast::Sender<axum::body::Bytes>,
    ) -> Option<pencil_display::audio::AudioCaptureGuard> {
        *self.audio.lock().unwrap() = Some(sender);
        None
    }
    fn open_overlay(
        &self,
        _: DisplayRect,
    ) -> Result<Box<dyn pencil_display::session::OverlaySink>> {
        Ok(Box::new(self.overlay.clone()))
    }
    fn open_video(
        &self,
        _: DisplayRect,
        codec: pencil_display::video::Codec,
        _: Duration,
    ) -> Result<Box<dyn pencil_display::video::Encoder>> {
        Ok(Box::new(StaticScreen { codec }))
    }
    fn open_capture(&self, _display: DisplayRect) -> Result<Box<dyn FrameSource>> {
        Ok(Box::new(TestFrameSource { counter: 0 }))
    }

    fn open_pen(&self) -> Result<Box<dyn PenSink>> {
        Ok(Box::new(RecordingPenSink {
            fail_at: self.fail_at,
            events: Arc::clone(&self.events),
            notify: Arc::clone(&self.notify),
        }))
    }
}

#[derive(Debug)]
struct PinnedFingerprintVerifier {
    expected_fingerprint: String,
    algs: rustls::crypto::WebPkiSupportedAlgorithms,
}

impl PinnedFingerprintVerifier {
    fn new(expected_fingerprint: &str) -> Self {
        let provider = ClientConfig::builder().crypto_provider().clone();
        Self {
            expected_fingerprint: expected_fingerprint.to_owned(),
            algs: provider.signature_verification_algorithms,
        }
    }
}

impl ServerCertVerifier for PinnedFingerprintVerifier {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> std::result::Result<ServerCertVerified, rustls::Error> {
        let digest = ring::digest::digest(&ring::digest::SHA256, end_entity.as_ref());
        let actual = digest
            .as_ref()
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>();
        if actual == self.expected_fingerprint {
            Ok(ServerCertVerified::assertion())
        } else {
            Err(rustls::Error::General(format!(
                "certificate fingerprint mismatch: expected {}, got {actual}",
                self.expected_fingerprint
            )))
        }
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> std::result::Result<HandshakeSignatureValid, rustls::Error> {
        verify_tls12_signature(message, cert, dss, &self.algs)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> std::result::Result<HandshakeSignatureValid, rustls::Error> {
        verify_tls13_signature(message, cert, dss, &self.algs)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.algs.supported_schemes()
    }
}

struct TestServer {
    addr: SocketAddr,
    fingerprint: String,
    token: String,
    handle: axum_server::Handle<SocketAddr>,
    task: tokio::task::JoinHandle<Result<()>>,
    backend: Arc<TestBackend>,
}

impl TestServer {
    async fn start() -> Self {
        Self::start_with_authority(None).await
    }

    async fn start_with_authority(
        authority: Option<&pencil_display::authorization::Authority>,
    ) -> Self {
        let backend = Arc::new(TestBackend::new());
        let display = DisplayRect::new(-1920, 0, 0, 1080).unwrap();
        let options = SessionServerOptions::new(
            SocketAddrV4::new(Ipv4Addr::LOCALHOST, 0),
            display,
            Duration::from_millis(20),
        );
        let mut bound = BoundSessionServer::bind(options, Arc::clone(&backend) as Arc<_>).unwrap();
        let addr = bound.address();
        let fingerprint = bound.fingerprint().to_owned();
        let token = if let Some(authority) = authority {
            let token = authority
                .issue(
                    "test-host",
                    &fingerprint,
                    pencil_display::authorization::unix_time(),
                )
                .unwrap();
            bound.use_center(
                pencil_display::authorization::DirectVerifier::new(
                    &authority.public_key(),
                    "test-host",
                    &fingerprint,
                )
                .unwrap(),
            );
            token
        } else {
            bound.token().to_owned()
        };
        let handle = bound.handle();
        let task = tokio::spawn(async move { bound.serve().await });
        // Ensure accept loop is listening before clients connect.
        timeout(TEST_TIMEOUT, handle.listening())
            .await
            .expect("server listening timeout")
            .expect("server bound address");
        Self {
            addr,
            fingerprint,
            token,
            handle,
            task,
            backend,
        }
    }

    async fn connect_tls(&self) -> TlsStream<TcpStream> {
        let mut config = ClientConfig::builder()
            .dangerous()
            .with_custom_certificate_verifier(Arc::new(PinnedFingerprintVerifier::new(
                &self.fingerprint,
            )))
            .with_no_client_auth();
        config.alpn_protocols = vec![b"h2".to_vec(), b"http/1.1".to_vec()];
        let connector = TlsConnector::from(Arc::new(config));
        let tcp = timeout(TEST_TIMEOUT, TcpStream::connect(self.addr))
            .await
            .expect("tcp connect timeout")
            .expect("tcp connect");
        let server_name = ServerName::from(self.addr.ip());
        let tls = timeout(TEST_TIMEOUT, connector.connect(server_name, tcp))
            .await
            .expect("tls handshake timeout")
            .expect("tls handshake");
        assert_eq!(
            tls.get_ref().1.alpn_protocol(),
            Some(b"http/1.1".as_slice()),
            "server should negotiate HTTP/1.1 for WebSocket compatibility"
        );
        tls
    }

    async fn connect_ws(
        &self,
        bearer_token: Option<&str>,
    ) -> std::result::Result<
        (
            WebSocketStream<TlsStream<TcpStream>>,
            tokio_tungstenite::tungstenite::handshake::client::Response,
        ),
        WsError,
    > {
        let tls = self.connect_tls().await;
        let url = format!("wss://{}{SESSION_PATH}", self.addr);
        let mut request = url.into_client_request().unwrap();
        if let Some(token) = bearer_token {
            request.headers_mut().insert(
                header::AUTHORIZATION,
                HeaderValue::from_str(&format!("Bearer {token}")).unwrap(),
            );
        }
        timeout(TEST_TIMEOUT, client_async(request, tls))
            .await
            .expect("websocket handshake timeout")
    }

    async fn wait_for_pen_events(&self, expected_count: usize) -> Vec<PixelPen> {
        timeout(TEST_TIMEOUT, async {
            loop {
                let notified = self.backend.notify.notified();
                {
                    let guard = self.backend.events.lock().unwrap();
                    if guard.len() >= expected_count {
                        return guard.clone();
                    }
                }
                notified.await;
            }
        })
        .await
        .expect("timed out waiting for pen events")
    }

    async fn shutdown(self) {
        self.handle.shutdown();
        let _ = timeout(TEST_TIMEOUT, self.task).await;
    }
}

async fn next_binary_frame(ws: &mut WebSocketStream<TlsStream<TcpStream>>) -> Vec<u8> {
    timeout(TEST_TIMEOUT, async {
        while let Some(message) = ws.next().await {
            match message.expect("ws receive error") {
                WsMessage::Binary(bytes) => return bytes.to_vec(),
                WsMessage::Ping(_) | WsMessage::Pong(_) => continue,
                other => panic!("expected binary frame, got {other:?}"),
            }
        }
        panic!("stream ended before binary frame arrived");
    })
    .await
    .expect("timed out waiting for binary frame")
}

fn assert_valid_jpeg(bytes: &[u8]) {
    assert!(
        bytes.len() > 4,
        "JPEG frame too short: {} bytes",
        bytes.len()
    );
    assert_eq!(&bytes[..2], &[0xFF, 0xD8], "missing JPEG SOI marker");
    assert_eq!(
        &bytes[bytes.len() - 2..],
        &[0xFF, 0xD9],
        "missing JPEG EOI marker"
    );
}

#[tokio::test]
async fn center_ticket_streams_directly_and_cannot_be_replayed() {
    let authority = pencil_display::authorization::Authority::generate().unwrap();
    let server = TestServer::start_with_authority(Some(&authority)).await;
    assert!(
        server
            .connect_ws(Some("00000000000000000000000000000000"))
            .await
            .is_err()
    );
    let (mut client, _) = server.connect_ws(Some(&server.token)).await.unwrap();
    assert_valid_jpeg(&next_binary_frame(&mut client).await);
    client
        .send(WsMessage::Text(
            r#"{"phase":"down","x":0.5,"y":0.5,"pressure":0.5,"tilt_x":0,"tilt_y":0}"#.into(),
        ))
        .await
        .unwrap();
    server.wait_for_pen_events(1).await;
    drop(client);
    let events = server.wait_for_pen_events(2).await;
    assert_eq!(events.last().unwrap().phase, PenPhase::Up);
    // Cleanup completes before a fresh client can reserve the only slot.
    let response = timeout(TEST_TIMEOUT, async {
        loop {
            match server.connect_ws(Some(&server.token)).await {
                Err(WsError::Http(response)) if response.status() == StatusCode::CONFLICT => {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
                result => break result,
            }
        }
    })
    .await
    .unwrap()
    .unwrap_err();
    assert!(
        matches!(response, WsError::Http(response) if response.status()==StatusCode::UNAUTHORIZED)
    );
    let ticket = authority
        .issue(
            "test-host",
            &server.fingerprint,
            pencil_display::authorization::unix_time(),
        )
        .unwrap();
    let (mut client, _) = server.connect_ws(Some(&ticket)).await.unwrap();
    assert_valid_jpeg(&next_binary_frame(&mut client).await);
    drop(client);
    server.shutdown().await;
}

#[tokio::test]
async fn plain_https_without_auth_returns_401() {
    let server = TestServer::start().await;
    let mut tls = server.connect_tls().await;
    let req = format!(
        "GET {SESSION_PATH} HTTP/1.1\r\nHost: {}\r\nConnection: close\r\n\r\n",
        server.addr
    );
    timeout(TEST_TIMEOUT, tls.write_all(req.as_bytes()))
        .await
        .unwrap()
        .unwrap();
    let mut response = Vec::new();
    timeout(TEST_TIMEOUT, tls.read_to_end(&mut response))
        .await
        .unwrap()
        .unwrap();
    let text = String::from_utf8_lossy(&response);
    assert!(
        text.starts_with("HTTP/1.1 401 Unauthorized\r\n"),
        "unexpected HTTPS response: {text}"
    );
    server.shutdown().await;
}

#[tokio::test]
async fn wrong_token_websocket_upgrade_returns_401() {
    let server = TestServer::start().await;
    let err = server
        .connect_ws(Some("00000000000000000000000000000000"))
        .await
        .expect_err("wrong token must be rejected");
    match err {
        WsError::Http(response) => assert_eq!(response.status(), StatusCode::UNAUTHORIZED),
        other => panic!("expected HTTP 401 response, got {other:?}"),
    }
    server.shutdown().await;
}

#[tokio::test]
async fn valid_session_streams_jpeg_rejects_second_client_and_allows_reconnect() {
    let server = TestServer::start().await;

    // 1. Valid client connects and receives 101 + valid JPEG frame.
    let (mut client1, response1) = server
        .connect_ws(Some(&server.token))
        .await
        .expect("valid client should upgrade");
    assert_eq!(response1.status(), StatusCode::SWITCHING_PROTOCOLS);
    let first_frame = next_binary_frame(&mut client1).await;
    assert_valid_jpeg(&first_frame);

    // 2. Heartbeat Ping receives Pong while streaming.
    client1
        .send(WsMessage::Ping(b"hb".as_slice().into()))
        .await
        .unwrap();
    timeout(TEST_TIMEOUT, async {
        loop {
            match client1.next().await.unwrap().unwrap() {
                WsMessage::Pong(payload) if payload.as_ref() == b"hb" => break,
                WsMessage::Binary(_) => continue,
                other => panic!("unexpected message while awaiting pong: {other:?}"),
            }
        }
    })
    .await
    .expect("timed out waiting for Pong");

    // 3. Second concurrent client with valid token is rejected with 409 Conflict.
    let err = server
        .connect_ws(Some(&server.token))
        .await
        .expect_err("second concurrent client must be rejected");
    match err {
        WsError::Http(response) => assert_eq!(response.status(), StatusCode::CONFLICT),
        other => panic!("expected HTTP 409 Conflict, got {other:?}"),
    }

    // 4. Pen input flows through and abrupt disconnect releases contact.
    client1
        .send(WsMessage::Text(
            r#"{"phase":"down","x":1.0,"y":0.0,"pressure":0.5,"tilt_x":-15.0,"tilt_y":10.0}"#
                .into(),
        ))
        .await
        .unwrap();
    client1
        .send(WsMessage::Text(
            r#"{"phase":"move","x":0.5,"y":0.5,"pressure":0.75,"tilt_x":-5.0,"tilt_y":5.0}"#.into(),
        ))
        .await
        .unwrap();
    let events = server.wait_for_pen_events(2).await;
    assert_eq!(events[0].phase, PenPhase::Down);
    assert_eq!((events[0].x, events[0].y, events[0].pressure), (-1, 0, 512));
    assert_eq!(events[1].phase, PenPhase::Move);

    // Disconnect without sending "up".
    client1.close(None).await.unwrap();
    drop(client1);

    // Server must inject synthetic PenPhase::Up on disconnect.
    let events = server.wait_for_pen_events(3).await;
    assert_eq!(events[2].phase, PenPhase::Up);
    assert_eq!(events[2].pressure, 0);
    assert_eq!((events[2].x, events[2].y), (events[1].x, events[1].y));

    // 5. After disconnect, a new client can reconnect and receive a JPEG frame.
    let mut reconnected = None;
    for _ in 0..20 {
        match server.connect_ws(Some(&server.token)).await {
            Ok((ws, response)) => {
                assert_eq!(response.status(), StatusCode::SWITCHING_PROTOCOLS);
                reconnected = Some(ws);
                break;
            }
            Err(WsError::Http(response)) if response.status() == StatusCode::CONFLICT => {
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
            Err(other) => panic!("unexpected reconnect error: {other:?}"),
        }
    }
    let mut client2 = reconnected.expect("reconnect should succeed after first client closes");
    let reconnect_frame = next_binary_frame(&mut client2).await;
    assert_valid_jpeg(&reconnect_frame);

    client2.close(None).await.unwrap();
    server.shutdown().await;
}

#[tokio::test]
async fn invalid_pen_payload_closes_session_and_releases_slot() {
    let server = TestServer::start().await;
    let (mut client1, response) = server.connect_ws(Some(&server.token)).await.unwrap();
    assert_eq!(response.status(), StatusCode::SWITCHING_PROTOCOLS);
    let _ = next_binary_frame(&mut client1).await;

    // Out-of-range x (1.5) should terminate the session.
    client1
        .send(WsMessage::Text(
            r#"{"phase":"down","x":1.5,"y":0.5,"pressure":0.5,"tilt_x":0,"tilt_y":0}"#.into(),
        ))
        .await
        .unwrap();

    // Drain until the server closes the connection.
    timeout(TEST_TIMEOUT, async {
        while let Some(Ok(msg)) = client1.next().await {
            if matches!(msg, WsMessage::Close(_)) {
                break;
            }
        }
    })
    .await
    .expect("server should close session on invalid pen payload");
    drop(client1);

    // Slot should be freed for a new connection.
    let mut reconnected = None;
    for _ in 0..20 {
        match server.connect_ws(Some(&server.token)).await {
            Ok((ws, _)) => {
                reconnected = Some(ws);
                break;
            }
            Err(WsError::Http(response)) if response.status() == StatusCode::CONFLICT => {
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
            Err(other) => panic!("unexpected reconnect error: {other:?}"),
        }
    }
    let mut client2 =
        reconnected.expect("slot should be released after invalid payload disconnect");
    assert_valid_jpeg(&next_binary_frame(&mut client2).await);

    client2.close(None).await.unwrap();
    server.shutdown().await;
}

#[test]
fn rejects_public_listen_address() {
    let backend = Arc::new(TestBackend::new());
    let display = DisplayRect::new(0, 0, 1920, 1080).unwrap();
    let options = SessionServerOptions::new(
        SocketAddrV4::new(Ipv4Addr::new(8, 8, 8, 8), 45902),
        display,
        Duration::from_millis(40),
    );
    assert!(BoundSessionServer::bind(options, backend).is_err());
}

#[test]
fn identity_certificate_is_stable_for_same_ip() {
    use pencil_display::identity::Identity;
    let first = pencil_display::session::create_identity_tls("127.0.0.1").unwrap();
    let identity = Identity {
        key_der: first.key_der.clone(),
        cert_der: first.cert_der.clone(),
        cert_ip: first.cert_ip.clone(),
        ..Default::default()
    };
    let second = pencil_display::session::resume_identity_tls(&identity, "127.0.0.1").unwrap();
    assert_eq!(first.fingerprint, second.fingerprint);
    assert_eq!(first.cert_der, second.cert_der);
}

#[test]
fn address_change_reissues_with_same_key() {
    use pencil_display::identity::Identity;
    let first = pencil_display::session::create_identity_tls("127.0.0.1").unwrap();
    let identity = Identity {
        key_der: first.key_der.clone(),
        cert_der: first.cert_der.clone(),
        cert_ip: first.cert_ip.clone(),
        ..Default::default()
    };
    let second = pencil_display::session::resume_identity_tls(&identity, "127.0.0.2").unwrap();
    assert_ne!(first.fingerprint, second.fingerprint);
    assert_eq!(first.key_der, second.key_der);
}

fn inject_script(phases: &[PenPhase], fail_at: &'static [usize]) -> (Result<()>, Vec<PixelPen>) {
    use pencil_display::protocol::PenSample;
    let backend = Arc::new(TestBackend {
        fail_at,
        ..TestBackend::new()
    });
    let (tx, rx) = tokio::sync::mpsc::channel(phases.len());
    for (i, &phase) in phases.iter().enumerate() {
        tx.try_send(InputEvent::Sample(PenSample {
            phase,
            x: i as f64 / 10.0,
            y: 0.5,
            pressure: 0.5,
            tilt_x: 0.,
            tilt_y: 0.,
            click: None,
            scroll_y: None,
            overlay: None,
            style: None,
        }))
        .unwrap();
    }
    drop(tx);
    let result = pencil_display::session::inject_samples(
        backend.clone(),
        DisplayRect::new(0, 0, 101, 101).unwrap(),
        rx,
    );
    let attempts = backend.events.lock().unwrap().clone();
    (result, attempts)
}

#[test]
fn failed_down_and_move_do_not_change_cleanup_contact() {
    use PenPhase::*;
    let (result, attempts) = inject_script(&[Down, Move, Down, Move], &[1, 3]);
    result.unwrap();
    assert_eq!(
        attempts.iter().map(|p| (p.phase, p.x)).collect::<Vec<_>>(),
        [(Down, 0), (Down, 20), (Move, 30), (Up, 20)]
    );
}

#[test]
fn release_retries_before_another_down_and_on_disconnect() {
    use PenPhase::*;
    let (result, attempts) = inject_script(&[Down, Up, Down], &[2, 5]);
    result.unwrap();
    assert_eq!(
        attempts.iter().map(|p| p.phase).collect::<Vec<_>>(),
        [Down, Up, Up, Down, Up, Up]
    );
}

#[test]
fn exhausted_up_retries_stop_input_and_cleanup_at_last_good_position() {
    use PenPhase::*;
    let (result, attempts) = inject_script(&[Down, Up, Down], &[2, 3, 4]);
    assert!(result.is_err());
    assert_eq!(attempts.len(), 5);
    assert!(attempts[1..].iter().all(|p| p.phase == Up));
    assert_eq!(attempts.last().unwrap().x, 0);
}

#[test]
fn a_one_shot_click_is_never_replayed_as_an_up_retry() {
    use pencil_display::protocol::{ClickButton, PenSample};
    let backend = Arc::new(TestBackend {
        fail_at: &[1],
        ..TestBackend::new()
    });
    let (tx, rx) = tokio::sync::mpsc::channel(1);
    tx.try_send(InputEvent::Sample(PenSample {
        phase: PenPhase::Up,
        x: 0.,
        y: 0.,
        pressure: 0.,
        tilt_x: 0.,
        tilt_y: 0.,
        click: Some(ClickButton::Left),
        scroll_y: None,
        overlay: None,
        style: None,
    }))
    .unwrap();
    drop(tx);
    let _ = pencil_display::session::inject_samples(
        backend.clone(),
        DisplayRect::new(0, 0, 101, 101).unwrap(),
        rx,
    );
    assert_eq!(backend.events.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn negotiated_video_recovers_on_a_static_desktop_then_returns_to_jpeg() {
    let server = TestServer::start().await;
    let mut request = format!("wss://{}{SESSION_PATH}", server.addr)
        .into_client_request()
        .unwrap();
    request.headers_mut().insert(
        header::AUTHORIZATION,
        format!("Bearer {}", server.token).parse().unwrap(),
    );
    request.headers_mut().insert(
        "x-strokespan-codecs",
        HeaderValue::from_static("hevc,h264,jpeg"),
    );
    let (mut socket, _) = client_async(request, server.connect_tls().await)
        .await
        .unwrap();
    assert_eq!(next_binary_frame(&mut socket).await, b"VSELhevc");
    for seq in 0..=1u32 {
        let frame = next_binary_frame(&mut socket).await;
        assert_eq!(&frame[..5], b"VID1\x0f");
        assert_eq!(&frame[5..9], &seq.to_le_bytes());
        let cmd = if seq == 0 { "video:idr" } else { "video:jpeg" };
        socket.send(WsMessage::Text(cmd.into())).await.unwrap();
    }
    assert_valid_jpeg(&next_binary_frame(&mut socket).await);
    socket.close(None).await.unwrap();
    server.shutdown().await;
}

#[tokio::test]
async fn wifi_mic_allows_large_replacement_before_desktop_input() {
    let server = TestServer::start().await;
    let mut request = format!("wss://{}{SESSION_PATH}", server.addr)
        .into_client_request()
        .unwrap();
    request.headers_mut().insert(
        header::AUTHORIZATION,
        format!("Bearer {}", server.token).parse().unwrap(),
    );
    request
        .headers_mut()
        .insert("x-strokespan-mic", HeaderValue::from_static("MIC1"));
    let (mut socket, _) = client_async(request, server.connect_tls().await)
        .await
        .unwrap();
    let drawing =
        serde_json::json!({"overlay":"replace","strokes":[{"points":vec![32768u16; 65537*3]}]});
    socket
        .send(WsMessage::Text(drawing.to_string().into()))
        .await
        .unwrap();
    socket
        .send(WsMessage::Text(
            r#"{"phase":"up","click":"left","x":0.5,"y":0.5,"pressure":0.5,"tilt_x":0,"tilt_y":0}"#
                .into(),
        ))
        .await
        .unwrap();
    assert_eq!(
        server.wait_for_pen_events(1).await[0].click,
        Some(pencil_display::protocol::ClickButton::Left)
    );
    assert_eq!(*server.backend.overlay.0.lock().unwrap(), 65_537);
    socket.close(None).await.unwrap();
    server.shutdown().await;
}

#[tokio::test]
async fn audio_lane_is_single_use_and_ends_with_video() {
    exercise_lane(false).await;
}

#[tokio::test]
async fn opus_lane_failure_restores_pcm_and_keeps_video() {
    exercise_lane(true).await;
}

async fn exercise_lane(opus: bool) {
    let server = TestServer::start().await;
    let mut request = format!("wss://{}{SESSION_PATH}", server.addr)
        .into_client_request()
        .unwrap();
    request.headers_mut().insert(
        header::AUTHORIZATION,
        format!("Bearer {}", server.token).parse().unwrap(),
    );
    request.headers_mut().insert(
        "x-strokespan-audio",
        HeaderValue::from_static(if opus { "split1-opus" } else { "split1" }),
    );
    let (mut video, _) = client_async(request, server.connect_tls().await)
        .await
        .unwrap();
    let ticket = next_binary_frame(&mut video).await;
    assert!(ticket.starts_with(b"SND1"));
    let key = std::str::from_utf8(&ticket[4..]).unwrap();
    let audio_request = |token: &str| {
        let mut req = format!("wss://{}/audio", server.addr)
            .into_client_request()
            .unwrap();
        req.headers_mut().insert(
            header::AUTHORIZATION,
            format!("Bearer {token}").parse().unwrap(),
        );
        req
    };
    assert!(
        matches!(client_async(audio_request(&server.token),server.connect_tls().await).await,Err(WsError::Http(r)) if r.status()==StatusCode::UNAUTHORIZED)
    );
    let (mut audio, _) = client_async(audio_request(key), server.connect_tls().await)
        .await
        .unwrap();
    assert_eq!(next_binary_frame(&mut audio).await, b"AOK1");
    assert!(
        matches!(client_async(audio_request(key),server.connect_tls().await).await,Err(WsError::Http(r)) if r.status()==StatusCode::UNAUTHORIZED)
    );
    // Leave the video socket unread while sending a synthetic audio stream.
    let sender = server.backend.audio.lock().unwrap().clone().unwrap();
    if opus {
        let pcm = pencil_display::audio::encode_pcm16_packet(48_000, 2, &[1; 1920]);
        sender.send(pcm.clone()).unwrap();
        assert!(next_binary_frame(&mut audio).await.starts_with(b"AUD2"));
        audio.close(None).await.unwrap();
        let mut resumed = false;
        timeout(TEST_TIMEOUT, async {
            loop {
                sender.send(pcm.clone()).unwrap();
                let frame = next_binary_frame(&mut video).await;
                if frame == b"PCM1" {
                    resumed = true;
                    continue;
                }
                if frame == pcm {
                    assert!(resumed);
                    break;
                }
                assert_valid_jpeg(&frame);
            }
        })
        .await
        .unwrap();
        video.close(None).await.unwrap();
        server.shutdown().await;
        return;
    }
    for i in 0..64u8 {
        let packet = axum::body::Bytes::from(vec![i; 3840]);
        sender.send(packet.clone()).unwrap();
        assert_eq!(next_binary_frame(&mut audio).await, packet);
    }
    video.close(None).await.unwrap();
    let ended = timeout(TEST_TIMEOUT, audio.next()).await.unwrap();
    assert!(matches!(
        ended,
        None | Some(Err(_)) | Some(Ok(WsMessage::Close(_)))
    ));
    server.shutdown().await;
}

#[tokio::test]
async fn rtt_feedback_is_negotiated_only_for_capable_clients() {
    let server = TestServer::start().await;
    let request = |feedback: bool, ack: bool| {
        let mut req = format!("wss://{}{SESSION_PATH}", server.addr)
            .into_client_request()
            .unwrap();
        req.headers_mut().insert(
            header::AUTHORIZATION,
            format!("Bearer {}", server.token).parse().unwrap(),
        );
        req.headers_mut().insert(
            "x-strokespan-view",
            HeaderValue::from_static("view1:1536:2048:1"),
        );
        req.headers_mut()
            .insert("x-strokespan-codecs", HeaderValue::from_static("h264,jpeg"));
        if feedback {
            req.headers_mut()
                .insert("x-strokespan-feedback", HeaderValue::from_static("rtt1"));
        }
        if ack {
            req.headers_mut().insert(
                "x-strokespan-feedback-ack",
                HeaderValue::from_static("ack1"),
            );
        }
        req
    };
    let (mut old, _) = client_async(request(false, false), server.connect_tls().await)
        .await
        .unwrap();
    assert_eq!(next_binary_frame(&mut old).await, b"QOK1");
    assert_ne!(next_binary_frame(&mut old).await, b"FOK1");
    old.close(None).await.unwrap();
    timeout(TEST_TIMEOUT, async {
        loop {
            match old.next().await {
                None | Some(Err(_)) | Some(Ok(WsMessage::Close(_))) => break,
                _ => {}
            }
        }
    })
    .await
    .unwrap();

    let (mut new, _) = client_async(request(true, false), server.connect_tls().await)
        .await
        .unwrap();
    assert_eq!(next_binary_frame(&mut new).await, b"QOK1");
    assert_eq!(next_binary_frame(&mut new).await, b"FOK1");
    new.send(WsMessage::Text("video:rtt:80".into()))
        .await
        .unwrap();
    // Feed the first encoder until its selection tag arrives, then rotate.
    let mut first = Vec::new();
    while first != b"VSELh264" {
        first = next_binary_frame(&mut new).await;
    }
    new.send(WsMessage::Text("video:view:1200:1600".into()))
        .await
        .unwrap();
    let mut restarted = Vec::new();
    while restarted != b"VSELh264" {
        restarted = next_binary_frame(&mut new).await;
    }
    new.close(None).await.unwrap();
    timeout(TEST_TIMEOUT, async {
        loop {
            match new.next().await {
                None | Some(Err(_)) | Some(Ok(WsMessage::Close(_))) => break,
                _ => {}
            }
        }
    })
    .await
    .unwrap();

    let (mut ack, _) = client_async(request(true, true), server.connect_tls().await)
        .await
        .unwrap();
    assert_eq!(next_binary_frame(&mut ack).await, b"QOK1");
    assert_eq!(next_binary_frame(&mut ack).await, b"FOK2");
    let mut frame = Vec::new();
    while frame != b"VSELh264" {
        frame = next_binary_frame(&mut ack).await;
    }
    while !frame.starts_with(b"VID1") {
        frame = next_binary_frame(&mut ack).await;
    }
    ack.send(WsMessage::Text("video:ack:0".into()))
        .await
        .unwrap();
    ack.send(WsMessage::Text("video:view:1100:1500".into()))
        .await
        .unwrap();
    let mut restarted = Vec::new();
    while restarted != b"VSELh264" {
        restarted = next_binary_frame(&mut ack).await;
    }
    ack.close(None).await.unwrap();
    server.shutdown().await;
}
