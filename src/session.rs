use std::net::{SocketAddr, SocketAddrV4, TcpListener};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, ensure};
use axum::body::Bytes;
use axum::extract::State;
use axum::extract::ws::{
    Message, WebSocket, WebSocketUpgrade, rejection::WebSocketUpgradeRejection,
};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::{Router, routing::get};
use axum_server::Handle;
use axum_server::accept::NoDelayAcceptor;
use axum_server::tls_rustls::{RustlsAcceptor, RustlsConfig};
use futures_util::{SinkExt, StreamExt};
use subtle::ConstantTimeEq;
use tokio::sync::{OwnedSemaphorePermit, Semaphore, mpsc, watch};
use tokio::time::timeout;
use uuid::Uuid;

use crate::authorization::{DirectVerifier, unix_time};
use crate::protocol::{DisplayRect, PenSample, PixelPen, Stroke};

pub const SESSION_PATH: &str = "/session";
const INPUT_LIMIT: usize = 512;
pub const DEFAULT_CLIENT_TIMEOUT: Duration = Duration::from_secs(25);
pub const DEFAULT_WRITE_TIMEOUT: Duration = Duration::from_secs(10);
const SLEEP_SLICE: Duration = Duration::from_millis(50);

pub trait FrameSource {
    /// Returns an encoded frame, or `None` when the display has not changed.
    fn next_jpeg(&mut self) -> Result<Option<Vec<u8>>>;
}

pub trait PenSink {
    fn inject(&mut self, pen: PixelPen) -> Result<()>;
}

pub trait SessionBackend: Send + Sync + 'static {
    fn open_capture(&self, display: DisplayRect) -> Result<Box<dyn FrameSource>>;
    fn open_pen(&self) -> Result<Box<dyn PenSink>>;
    fn audio_enabled(&self) -> bool {
        false
    }
}

#[derive(Clone, Copy, Debug)]
pub struct SessionServerOptions {
    pub listen: SocketAddrV4,
    pub display: DisplayRect,
    pub interval: Duration,
    pub client_timeout: Duration,
    pub write_timeout: Duration,
}

impl SessionServerOptions {
    pub fn new(listen: SocketAddrV4, display: DisplayRect, interval: Duration) -> Self {
        Self {
            listen,
            display,
            interval,
            client_timeout: DEFAULT_CLIENT_TIMEOUT,
            write_timeout: DEFAULT_WRITE_TIMEOUT,
        }
    }
}

#[derive(Clone)]
struct SessionConfig {
    token: Arc<str>,
    control: SessionControl,
    display: DisplayRect,
    interval: Duration,
    client_timeout: Duration,
    write_timeout: Duration,
    backend: Arc<dyn SessionBackend>,
    authorization: Arc<std::sync::RwLock<Option<DirectVerifier>>>,
    connected: Arc<watch::Sender<bool>>,
}

/// TLS material for the session listener, derived from the stored host identity.
pub struct SessionTls {
    pub config: RustlsConfig,
    pub fingerprint: String,
    pub cert_der: Vec<u8>,
    pub key_der: Vec<u8>,
    /// Address the certificate's SAN was issued for.
    pub cert_ip: String,
}

#[derive(Clone)]
pub(crate) struct SessionControl {
    slot: Arc<Semaphore>,
    stopping: watch::Sender<bool>,
}

impl SessionControl {
    pub(crate) async fn stop(&self) {
        self.stopping.send_replace(true);
        // Upgraded sockets retain the permit until both desktop workers exit.
        if let Ok(_permit) = self.slot.acquire().await {
            self.slot.close();
        }
    }
}

pub struct BoundSessionServer {
    pub(crate) control: SessionControl,
    address: SocketAddr,
    fingerprint: String,
    cert_der: Vec<u8>,
    key_der: Vec<u8>,
    token: String,
    handle: Handle<SocketAddr>,
    server: axum_server::Server<SocketAddr, RustlsAcceptor<NoDelayAcceptor>>,
    router: Router,
    authorization: Arc<std::sync::RwLock<Option<DirectVerifier>>>,
    connected: watch::Receiver<bool>,
}

impl BoundSessionServer {
    pub fn bind(options: SessionServerOptions, backend: Arc<dyn SessionBackend>) -> Result<Self> {
        let tls = create_identity_tls(&options.listen.ip().to_string())?;
        Self::bind_with_tls(options, backend, tls)
    }

    pub fn bind_with_tls(
        options: SessionServerOptions,
        backend: Arc<dyn SessionBackend>,
        tls: SessionTls,
    ) -> Result<Self> {
        let ip = options.listen.ip();
        ensure!(
            ip.is_private() || ip.is_link_local() || ip.is_loopback(),
            "use the specific LAN IPv4 address of this computer or 127.0.0.1"
        );
        let listener = TcpListener::bind(options.listen)
            .with_context(|| format!("listen on {}", options.listen))?;
        listener
            .set_nonblocking(true)
            .context("configure non-blocking listener")?;
        let SessionTls {
            config: tls,
            fingerprint,
            cert_der,
            key_der,
            ..
        } = tls;
        let address = listener.local_addr()?;
        let token = Uuid::new_v4().simple().to_string();
        let authorization = Arc::new(std::sync::RwLock::new(None));
        let (connected_tx, connected_rx) = watch::channel(false);
        let control = SessionControl {
            slot: Arc::new(Semaphore::new(1)),
            stopping: watch::channel(false).0,
        };
        let config = SessionConfig {
            token: Arc::from(token.as_str()),
            control: control.clone(),
            display: options.display,
            interval: options.interval,
            client_timeout: options.client_timeout,
            write_timeout: options.write_timeout,
            backend,
            authorization: Arc::clone(&authorization),
            connected: Arc::new(connected_tx),
        };
        let router = Router::new()
            .route(SESSION_PATH, get(upgrade))
            .with_state(config);
        let handle = Handle::new();
        let acceptor = RustlsAcceptor::new(tls).acceptor(NoDelayAcceptor::new());
        let server = axum_server::from_tcp(listener)?
            .acceptor(acceptor)
            .handle(handle.clone());
        Ok(Self {
            control,
            address,
            fingerprint,
            cert_der,
            key_der,
            token,
            handle,
            server,
            router,
            authorization,
            connected: connected_rx,
        })
    }

    pub fn address(&self) -> SocketAddr {
        self.address
    }

    pub fn fingerprint(&self) -> &str {
        &self.fingerprint
    }

    pub fn cert_der(&self) -> &[u8] {
        &self.cert_der
    }

    pub fn key_der(&self) -> &[u8] {
        &self.key_der
    }

    pub fn token(&self) -> &str {
        &self.token
    }

    pub fn pairing_link(&self) -> String {
        format!(
            "wss://{}{SESSION_PATH}#{}.{}",
            self.address, self.fingerprint, self.token
        )
    }

    pub fn handle(&self) -> Handle<SocketAddr> {
        self.handle.clone()
    }

    pub fn connected_rx(&self) -> watch::Receiver<bool> {
        self.connected.clone()
    }

    pub fn use_center(&mut self, verifier: DirectVerifier) {
        *self.authorization.write().unwrap() = Some(verifier);
    }

    pub async fn serve(self) -> Result<()> {
        self.server.serve(self.router.into_make_service()).await?;
        Ok(())
    }
}

/// Creates the first identity for `ip`. A later restart must reuse the key.
pub fn create_identity_tls(ip: &str) -> Result<SessionTls> {
    let key = rcgen::KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256)?;
    let key_der = key.serialize_der();
    let cert_der = certificate_for(ip, &key)?;
    tls_from_parts(cert_der, key_der, ip)
}

pub fn prepare_host_tls(
    origin: Option<&str>,
    dir: &std::path::Path,
    ip: &str,
) -> Result<(Option<crate::identity::Identity>, SessionTls)> {
    if origin.is_none() {
        return Ok((None, create_identity_tls(ip)?));
    }
    let mut saved = crate::identity::Identity::load(dir)?;
    if let (Some(origin), Some(identity)) = (origin, &saved) {
        ensure!(
            identity.origin == origin,
            "identity belongs to {}; use another --identity-dir or remove it deliberately",
            identity.origin
        );
    }
    let tls = match &saved {
        Some(identity) => resume_identity_tls(identity, ip)?,
        None => create_identity_tls(ip)?,
    };
    if let Some(identity) = &mut saved
        && (identity.cert_der != tls.cert_der
            || identity.cert_ip != tls.cert_ip
            || identity.fingerprint != tls.fingerprint)
    {
        identity.cert_der = tls.cert_der.clone();
        identity.cert_ip = tls.cert_ip.clone();
        identity.fingerprint = tls.fingerprint.clone();
        identity.save(dir)?;
    }
    Ok((saved, tls))
}

/// Reuses the stored key. Reissues the certificate only when the address changed,
/// so a same-address restart keeps the exact same fingerprint.
pub fn resume_identity_tls(identity: &crate::identity::Identity, ip: &str) -> Result<SessionTls> {
    let key = rcgen::KeyPair::from_pkcs8_der_and_sign_algo(
        &rustls::pki_types::PrivatePkcs8KeyDer::from(identity.key_der.clone()),
        &rcgen::PKCS_ECDSA_P256_SHA256,
    )
    .context("stored identity key is unusable")?;
    let cert_der = if identity.cert_ip == ip && !identity.cert_der.is_empty() {
        identity.cert_der.clone()
    } else {
        certificate_for(ip, &key)?
    };
    tls_from_parts(cert_der, identity.key_der.clone(), ip)
}

fn certificate_for(ip: &str, key: &rcgen::KeyPair) -> Result<Vec<u8>> {
    let mut params = rcgen::CertificateParams::new(vec![ip.to_string()])?;
    params.not_after = rcgen::date_time_ymd(2036, 12, 31);
    Ok(params.self_signed(key)?.der().to_vec())
}

fn tls_from_parts(cert_der: Vec<u8>, key_der: Vec<u8>, ip: &str) -> Result<SessionTls> {
    let digest = ring::digest::digest(&ring::digest::SHA256, &cert_der);
    let fingerprint = digest
        .as_ref()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect::<String>();
    let mut config = rustls::ServerConfig::builder()
        .with_no_client_auth()
        .with_single_cert(
            vec![cert_der.clone().into()],
            rustls::pki_types::PrivatePkcs8KeyDer::from(key_der.clone()).into(),
        )?;
    config.alpn_protocols = vec![b"http/1.1".to_vec()];
    Ok(SessionTls {
        config: RustlsConfig::from_config(Arc::new(config)),
        fingerprint,
        cert_der,
        key_der,
        cert_ip: ip.to_string(),
    })
}

async fn upgrade(
    State(config): State<SessionConfig>,
    headers: HeaderMap,
    socket: Result<WebSocketUpgrade, WebSocketUpgradeRejection>,
) -> Response {
    let token = headers
        .get(header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.strip_prefix("Bearer "));
    let Some(token) = token else {
        return StatusCode::UNAUTHORIZED.into_response();
    };
    let socket = match socket {
        Ok(socket) => socket,
        Err(rejection) => return rejection.into_response(),
    };
    let Ok(permit) = config.control.slot.clone().try_acquire_owned() else {
        return StatusCode::CONFLICT.into_response();
    };
    let deadline = {
        let authorization = config.authorization.read().unwrap();
        if let Some(verifier) = authorization.as_ref() {
            let Some(deadline) = verifier.consume(token, unix_time()) else {
                return StatusCode::UNAUTHORIZED.into_response();
            };
            Some(deadline)
        } else {
            if !bool::from(token.as_bytes().ct_eq(config.token.as_bytes())) {
                return StatusCode::UNAUTHORIZED.into_response();
            }
            None
        }
    };
    socket
        .max_frame_size(INPUT_LIMIT)
        .max_message_size(INPUT_LIMIT)
        .on_upgrade(move |socket| async move {
            if let Some(deadline) = deadline {
                // Do not cancel stream cleanup: ending the reader is handled by the
                // same path as a timeout, so the pen worker still releases contact.
                let mut config = config;
                config.client_timeout = config
                    .client_timeout
                    .min(Duration::from_secs(deadline.saturating_sub(unix_time())));
                stream_until(socket, config, permit, Some(deadline)).await;
            } else {
                stream_until(socket, config, permit, None).await;
            }
        })
}

struct ConnectionGuard(Arc<watch::Sender<bool>>);
impl Drop for ConnectionGuard {
    fn drop(&mut self) {
        let _ = self.0.send(false);
    }
}

async fn stream_until(
    socket: WebSocket,
    config: SessionConfig,
    _permit: OwnedSemaphorePermit,
    deadline: Option<u64>,
) {
    let mut stopping = config.control.stopping.subscribe();
    if *stopping.borrow() {
        return;
    }
    let _ = config.connected.send(true);
    let _connected_guard = ConnectionGuard(Arc::clone(&config.connected));
    let (frame_tx, mut frames) = watch::channel(None);
    let (audio_tx, mut audio_rx) = mpsc::channel(8);
    let _audio_guard = if config.backend.audio_enabled() {
        crate::audio::spawn_loopback_capture(audio_tx)
    } else {
        None
    };
    let (input, input_rx) = mpsc::channel(256);
    let display = config.display;
    let client_timeout = config.client_timeout;
    let write_timeout = config.write_timeout;
    let pen_backend = Arc::clone(&config.backend);
    let capture = tokio::task::spawn_blocking(move || {
        capture_frames(config.backend, display, config.interval, frame_tx)
    });
    let mut pen =
        tokio::task::spawn_blocking(move || inject_samples(pen_backend, display, input_rx));
    let (mut writer, mut reader) = socket.split();

    let pen_finished = tokio::select! {
        _ = stopping.changed() => false,
        _ = async {
            if let Some(deadline) = deadline {
                tokio::time::sleep(Duration::from_secs(deadline.saturating_sub(unix_time()))).await;
            } else { std::future::pending::<()>().await; }
        } => false,
        result = &mut pen => {
            log_worker("Pen", result);
            true
        }
        _ = async {
            let mut heartbeat = tokio::time::interval(Duration::from_secs(10));
            heartbeat.tick().await;
            loop {
                let msg = tokio::select! {
                    changed = frames.changed() => {
                        if changed.is_err() {
                            break;
                        }
                        let Some(frame) = frames.borrow_and_update().clone() else {
                            continue;
                        };
                        Message::Binary(frame)
                    }
                    Some(audio_pkt) = audio_rx.recv() => Message::Binary(audio_pkt),
                    _ = heartbeat.tick() => Message::Ping(Bytes::new()),
                };
                if !matches!(timeout(write_timeout, writer.send(msg)).await, Ok(Ok(()))) {
                    break;
                }
            }
        } => false,
        _ = async {
            while let Ok(Some(Ok(message))) = timeout(client_timeout, reader.next()).await {
                match message {
                    Message::Text(text) => {
                        let Ok(sample) = serde_json::from_str::<PenSample>(text.as_str()) else {
                            break;
                        };
                        if !queue_sample(&input, sample, display).await {
                            break;
                        }
                    }
                    Message::Ping(_) | Message::Pong(_) => (),
                    Message::Close(_) | Message::Binary(_) => break,
                }
            }
        } => false,
    };

    drop(input);
    drop(frames);
    if !pen_finished {
        log_worker("Pen", pen.await);
    }
    log_worker("Desktop capture", capture.await);
}

fn log_worker(worker: &str, result: Result<Result<()>, tokio::task::JoinError>) {
    match result {
        Ok(Ok(())) => (),
        Ok(Err(error)) => eprintln!("{worker}: {error:#}"),
        Err(error) => eprintln!("{worker}: {error}"),
    }
}

struct HighResTimerGuard;

impl HighResTimerGuard {
    fn acquire() -> Self {
        #[cfg(windows)]
        unsafe {
            windows_sys::Win32::Media::timeBeginPeriod(1);
        }
        Self
    }
}

impl Drop for HighResTimerGuard {
    fn drop(&mut self) {
        #[cfg(windows)]
        unsafe {
            windows_sys::Win32::Media::timeEndPeriod(1);
        }
    }
}

pub(crate) fn capture_frames(
    backend: Arc<dyn SessionBackend>,
    display: DisplayRect,
    interval: Duration,
    frames: watch::Sender<Option<Bytes>>,
) -> Result<()> {
    let _timer_guard = HighResTimerGuard::acquire();
    let mut capture = backend.open_capture(display)?;
    let spin_threshold = Duration::from_millis(2);
    let mut next_frame = Instant::now();
    while !frames.is_closed() {
        next_frame += interval;
        if let Some(jpeg) = capture.next_jpeg()?
            && frames.send(Some(jpeg.into())).is_err()
        {
            break;
        }
        let now = Instant::now();
        if now >= next_frame {
            // Frame overran budget: re-anchor deadline to avoid burst catch-up.
            next_frame = now;
            continue;
        }
        while !frames.is_closed() {
            let remaining = next_frame.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                break;
            }
            if remaining > spin_threshold {
                thread::sleep((remaining - spin_threshold).min(SLEEP_SLICE));
            } else {
                std::hint::spin_loop();
            }
        }
    }
    Ok(())
}

pub(crate) async fn queue_sample(
    input: &mpsc::Sender<PenSample>,
    sample: PenSample,
    display: DisplayRect,
) -> bool {
    use crate::protocol::{ClickButton, PenPhase};
    if sample.to_pixels(display).is_none() {
        return false;
    }
    if (matches!(
        sample.click,
        None | Some(ClickButton::Drag | ClickButton::Smart)
    ) && sample.phase == PenPhase::Move)
        || matches!(sample.click, Some(ClickButton::Scroll))
    {
        return matches!(
            input.try_send(sample),
            Ok(()) | Err(mpsc::error::TrySendError::Full(_))
        );
    }
    matches!(
        timeout(Duration::from_secs(2), input.send(sample)).await,
        Ok(Ok(()))
    )
}

#[cfg(test)]
#[tokio::test]
async fn saturated_queue_only_skips_motion() {
    use crate::protocol::{ClickButton, PenPhase};
    let display = DisplayRect::new(0, 0, 10, 10).unwrap();
    let (tx, mut rx) = mpsc::channel(1);
    let mut sample = PenSample {
        phase: PenPhase::Down,
        x: 0.5,
        y: 0.5,
        pressure: 0.5,
        tilt_x: 0.0,
        tilt_y: 0.0,
        click: Some(ClickButton::Drag),
        scroll_y: None,
    };
    assert!(queue_sample(&tx, sample, display).await);
    sample.phase = PenPhase::Move;
    assert!(queue_sample(&tx, sample, display).await);
    sample.phase = PenPhase::Up;
    let (queued, first) = tokio::join!(queue_sample(&tx, sample, display), rx.recv());
    assert!(queued);
    assert_eq!(first.unwrap().phase, PenPhase::Down);
    assert_eq!(rx.try_recv().unwrap().phase, PenPhase::Up);
}

pub fn inject_samples(
    backend: Arc<dyn SessionBackend>,
    display: DisplayRect,
    mut events: mpsc::Receiver<PenSample>,
) -> Result<()> {
    let mut device = backend.open_pen()?;
    let mut stroke = Stroke::default();
    let mut result = Ok(());
    let mut consecutive_errors: u32 = 0;
    while let Some(sample) = events.blocking_recv() {
        if let Some(pen) = stroke.accept(sample, display) {
            match device.inject(pen) {
                Ok(()) => {
                    consecutive_errors = 0;
                }
                Err(error) => {
                    consecutive_errors += 1;
                    eprintln!("Pen inject transient error ({consecutive_errors}): {error:#}");
                    if consecutive_errors >= 20 {
                        result = Err(error);
                        break;
                    }
                }
            }
        }
    }
    for pen in stroke.release_all() {
        let release = device.inject(pen);
        result = result.and(release);
    }
    result
}
