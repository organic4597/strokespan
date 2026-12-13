use std::net::{SocketAddr, SocketAddrV4, TcpListener};
use std::sync::{
    Arc,
    atomic::{AtomicU8, Ordering},
};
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

pub trait FrameSource {
    fn reduce_quality(&mut self, _by: u8) {}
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

pub(crate) struct VideoBudget {
    interval: Duration,
    pressure: i32,
    reduction: Arc<AtomicU8>,
}

impl VideoBudget {
    pub(crate) fn new(interval: Duration) -> Self {
        Self {
            interval,
            pressure: 0,
            reduction: Arc::new(AtomicU8::new(0)),
        }
    }
    fn reduction(&self) -> u8 {
        self.reduction.load(Ordering::Relaxed)
    }
    pub(crate) fn record(&mut self, elapsed: Duration) {
        self.pressure = if elapsed > self.interval {
            self.pressure.max(0) + 1
        } else if elapsed < self.interval / 2 {
            self.pressure.min(0) - 1
        } else {
            0
        };
        // React to sustained backpressure, recover slowly to avoid oscillation.
        let next = match self.pressure {
            3.. => (self.reduction() + 5).min(20),
            ..=-20 => self.reduction().saturating_sub(5),
            _ => return,
        };
        self.reduction.store(next, Ordering::Relaxed);
        self.pressure = 0;
    }
}

pub(crate) struct Workers {
    pub frames: watch::Receiver<Option<Bytes>>,
    pub input: mpsc::Sender<PenSample>,
    pub capture: tokio::task::JoinHandle<Result<()>>,
    pub pen: tokio::task::JoinHandle<Result<()>>,
    pub budget: VideoBudget,
}

impl Workers {
    pub fn start(
        backend: Arc<dyn SessionBackend>,
        display: DisplayRect,
        interval: Duration,
    ) -> Self {
        let (tx, frames) = watch::channel(None);
        let (input, events) = mpsc::channel(256);
        let (activity, wake) = watch::channel(Instant::now());
        let budget = VideoBudget::new(interval);
        let reduction = budget.reduction.clone();
        let screen = backend.clone();
        let capture = tokio::task::spawn_blocking(move || {
            capture_frames(screen, display, interval, tx, wake, reduction)
        });
        let pen = tokio::task::spawn_blocking(move || {
            inject_with_activity(backend, display, events, activity)
        });
        Self {
            frames,
            input,
            capture,
            pen,
            budget,
        }
    }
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
    let (audio_tx, mut audio_rx) = mpsc::channel(8);
    let _audio_guard = if config.backend.audio_enabled() {
        crate::audio::spawn_loopback_capture(audio_tx)
    } else {
        None
    };
    let display = config.display;
    let client_timeout = config.client_timeout;
    let write_timeout = config.write_timeout;
    let Workers {
        mut frames,
        input,
        capture,
        mut pen,
        mut budget,
    } = Workers::start(config.backend, display, config.interval);
    let (mut writer, mut reader) = socket.split();

    let started = Instant::now();
    let mut queue_drops = 0u64;
    let mut pen_finished = false;
    let reason = tokio::select! {
        _ = stopping.changed() => "stopped",
        _ = async {
            if let Some(deadline) = deadline {
                tokio::time::sleep(Duration::from_secs(deadline.saturating_sub(unix_time()))).await;
            } else { std::future::pending::<()>().await; }
        } => "expired",
        result = &mut pen => {
            log_worker("Pen", result);
            pen_finished = true;
            "input_worker"
        }
        reason = async {
            let mut heartbeat = tokio::time::interval(Duration::from_secs(10));
            heartbeat.tick().await;
            loop {
                let mut video = false;
                let msg = tokio::select! {
                    biased;
                    changed = frames.changed() => {
                        if changed.is_err() {
                            break "capture_worker";
                        }
                        let Some(frame) = frames.borrow_and_update().clone() else {
                            continue;
                        };
                        video = true;
                        Message::Binary(frame)
                    }
                    Some(audio_pkt) = audio_rx.recv() => Message::Binary(audio_pkt),
                    _ = heartbeat.tick() => Message::Ping(Bytes::new()),
                };
                let before = Instant::now();
                match timeout(write_timeout, writer.send(msg)).await {
                    Ok(Ok(())) => if video { budget.record(before.elapsed()); },
                    Ok(Err(_)) => break "write_error",
                    Err(_) => break "write_timeout",
                }
            }
        } => reason,
        reason = async {
            loop {
                let message = match timeout(client_timeout, reader.next()).await {
                    Err(_) => break "read_timeout",
                    Ok(None) => break "eof",
                    Ok(Some(Err(_))) => break "read_error",
                    Ok(Some(Ok(message))) => message,
                };
                match message {
                    Message::Text(text) => {
                        let Ok(sample) = serde_json::from_str::<PenSample>(text.as_str()) else {
                            break "invalid_json";
                        };
                        if !queue_sample_counted(&input, sample, display, &mut queue_drops).await {
                            break "invalid_or_stalled_input";
                        }
                    }
                    Message::Ping(_) | Message::Pong(_) => (),
                    Message::Close(_) => break "client_close",
                    Message::Binary(_) => break "unexpected_binary",
                }
            }
        } => reason,
    };

    drop(input);
    drop(frames);
    if !pen_finished {
        log_worker("Pen", pen.await);
    }
    log_worker("Desktop capture", capture.await);
    eprintln!(
        "session closed reason={reason} duration_ms={} queue_drops={queue_drops}",
        started.elapsed().as_millis()
    );
}

fn log_worker(worker: &str, result: Result<Result<()>, tokio::task::JoinError>) {
    match result {
        Ok(Ok(())) => (),
        Ok(Err(_)) => eprintln!("{worker}: device error"),
        Err(_) => eprintln!("{worker}: task failed"),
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

fn capture_interval(interval: Duration, idle: Duration) -> Duration {
    interval.max(match idle.as_secs() {
        0..=2 => Duration::ZERO,
        3..=9 => Duration::from_millis(33),
        _ => Duration::from_millis(83),
    })
}

pub(crate) fn capture_frames(
    backend: Arc<dyn SessionBackend>,
    display: DisplayRect,
    interval: Duration,
    frames: watch::Sender<Option<Bytes>>,
    mut wake: watch::Receiver<Instant>,
    reduction: Arc<AtomicU8>,
) -> Result<()> {
    let _timer_guard = HighResTimerGuard::acquire();
    let mut capture = backend.open_capture(display)?;
    let runtime = tokio::runtime::Handle::current();
    let mut last_change = Instant::now();
    let mut elapsed = Duration::ZERO;
    let mut polls = 0u64;
    let mut encoded = 0u64;
    while !frames.is_closed() {
        let start = Instant::now();
        capture.reduce_quality(reduction.load(Ordering::Relaxed));
        let frame = capture.next_jpeg()?;
        elapsed += start.elapsed();
        polls += 1;
        if let Some(jpeg) = frame {
            last_change = Instant::now();
            encoded += 1;
            if frames.send(Some(jpeg.into())).is_err() {
                break;
            }
        }
        let last_input = *wake.borrow_and_update();
        let period = capture_interval(interval, last_change.max(last_input).elapsed());
        let target = start + period;
        let remaining = target.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            continue;
        }
        if period <= interval && remaining <= Duration::from_millis(50) {
            // Active streaming: hybrid OS sleep + short spin-wait avoids Tokio timer-wheel jitter.
            let spin_margin = Duration::from_micros(1500);
            if let Some(sleep_dur) = remaining.checked_sub(spin_margin) {
                thread::sleep(sleep_dur);
            }
            while Instant::now() < target {
                if frames.is_closed() {
                    break;
                }
                std::hint::spin_loop();
            }
        } else {
            let stop = runtime.block_on(async {
                tokio::select! {
                    _ = frames.closed() => true,
                    changed = wake.changed() => changed.is_err(),
                    _ = tokio::time::sleep(remaining) => false,
                }
            });
            if stop {
                break;
            }
        }
    }
    eprintln!(
        "capture closed polls={polls} encoded={encoded} capture_encode_us={}",
        elapsed.as_micros()
    );
    Ok(())
}

pub(crate) async fn queue_sample_counted(
    input: &mpsc::Sender<PenSample>,
    sample: PenSample,
    display: DisplayRect,
    drops: &mut u64,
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
        return match input.try_send(sample) {
            Ok(()) => true,
            Err(mpsc::error::TrySendError::Closed(_)) => false,
            Err(mpsc::error::TrySendError::Full(_)) => {
                *drops += 1;
                true
            }
        };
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
    let mut drops = 0;
    assert!(queue_sample_counted(&tx, sample, display, &mut drops).await);
    sample.phase = PenPhase::Move;
    assert!(queue_sample_counted(&tx, sample, display, &mut drops).await);
    assert_eq!(drops, 1);
    sample.phase = PenPhase::Up;
    let (queued, first) = tokio::join!(
        queue_sample_counted(&tx, sample, display, &mut drops),
        rx.recv()
    );
    assert!(queued);
    assert_eq!(first.unwrap().phase, PenPhase::Down);
    assert_eq!(rx.try_recv().unwrap().phase, PenPhase::Up);
}

pub fn inject_samples(
    backend: Arc<dyn SessionBackend>,
    display: DisplayRect,
    events: mpsc::Receiver<PenSample>,
) -> Result<()> {
    inject_with_activity(backend, display, events, watch::channel(Instant::now()).0)
}

fn inject_with_activity(
    backend: Arc<dyn SessionBackend>,
    display: DisplayRect,
    mut events: mpsc::Receiver<PenSample>,
    activity: watch::Sender<Instant>,
) -> Result<()> {
    use crate::protocol::{ClickButton, PenPhase};
    let mut device = backend.open_pen()?;
    let mut stroke = Stroke::default();
    let mut result = Ok(());
    let mut consecutive_errors = 0;
    let mut dropped = 0u64;
    let mut injected = 0u64;
    while let Some(sample) = events.blocking_recv() {
        let release = sample.phase == PenPhase::Up
            && matches!(
                sample.click,
                None | Some(ClickButton::Drag | ClickButton::Smart)
            );
        match stroke.try_inject(sample, display, |pen| {
            if release {
                retry_release(|| device.inject(pen))
            } else {
                device.inject(pen)
            }
        }) {
            Ok(Some(_)) => {
                injected += 1;
                consecutive_errors = 0;
                activity.send_replace(Instant::now());
            }
            Ok(None) => dropped += 1,
            Err(error) => {
                dropped += 1;
                consecutive_errors += 1;
                if release || consecutive_errors >= 20 {
                    result = Err(error);
                    break;
                }
            }
        }
    }
    for pen in stroke.release_all() {
        result = result.and(retry_release(|| device.inject(pen)));
    }
    eprintln!(
        "input closed injected={injected} dropped_inputs={dropped} failed={}",
        result.is_err()
    );
    result
}

pub(crate) fn retry_release(mut release: impl FnMut() -> Result<()>) -> Result<()> {
    for _ in 0..2 {
        if release().is_ok() {
            return Ok(());
        }
        thread::sleep(Duration::from_millis(2));
    }
    release()
}

#[cfg(test)]
#[test]
fn unchanged_display_backs_off_without_exceeding_configured_rate() {
    let active = Duration::from_millis(16);
    assert_eq!(capture_interval(active, Duration::ZERO), active);
    assert_eq!(capture_interval(active, Duration::from_secs(2)), active);
    assert_eq!(
        capture_interval(active, Duration::from_secs(3)),
        Duration::from_millis(33)
    );
    assert_eq!(
        capture_interval(active, Duration::from_secs(10)),
        Duration::from_millis(83)
    );
    assert_eq!(
        capture_interval(Duration::from_secs(1), Duration::from_secs(10)),
        Duration::from_secs(1)
    );
}

#[cfg(test)]
#[tokio::test]
async fn idle_capture_wakes_on_successful_injection() {
    struct Backend;
    impl PenSink for Backend {
        fn inject(&mut self, _: PixelPen) -> Result<()> {
            Ok(())
        }
    }
    impl SessionBackend for Backend {
        fn open_capture(&self, _: DisplayRect) -> Result<Box<dyn FrameSource>> {
            unreachable!()
        }
        fn open_pen(&self) -> Result<Box<dyn PenSink>> {
            Ok(Box::new(Backend))
        }
    }
    let backend: Arc<dyn SessionBackend> = Arc::new(Backend);
    let (activity, mut wake) = watch::channel(Instant::now());
    let (tx, rx) = mpsc::channel(1);
    tx.try_send(
        serde_json::from_str(
            r#"{"phase":"down","x":0.5,"y":0.5,"pressure":0.5,"tilt_x":0,"tilt_y":0}"#,
        )
        .unwrap(),
    )
    .unwrap();
    drop(tx);
    let pen = tokio::task::spawn_blocking(move || {
        inject_with_activity(
            backend,
            DisplayRect::new(0, 0, 10, 10).unwrap(),
            rx,
            activity,
        )
    });
    timeout(Duration::from_secs(2), wake.changed())
        .await
        .unwrap()
        .unwrap();
    pen.await.unwrap().unwrap();
}

#[cfg(test)]
#[tokio::test]
async fn closing_receiver_interrupts_long_capture_wait() {
    struct Screen;
    impl FrameSource for Screen {
        fn next_jpeg(&mut self) -> Result<Option<Vec<u8>>> {
            Ok(Some(vec![1]))
        }
    }
    impl SessionBackend for Screen {
        fn open_capture(&self, _: DisplayRect) -> Result<Box<dyn FrameSource>> {
            Ok(Box::new(Screen))
        }
        fn open_pen(&self) -> Result<Box<dyn PenSink>> {
            unreachable!()
        }
    }
    let (tx, mut rx) = watch::channel(None);
    let task = tokio::task::spawn_blocking(move || {
        capture_frames(
            Arc::new(Screen),
            DisplayRect::new(0, 0, 10, 10).unwrap(),
            Duration::from_secs(10),
            tx,
            watch::channel(Instant::now()).1,
            Arc::new(AtomicU8::new(0)),
        )
    });
    rx.changed().await.unwrap();
    drop(rx);
    timeout(Duration::from_secs(1), task)
        .await
        .expect("capture blocked on timer")
        .unwrap()
        .unwrap();
}

#[test]
fn slow_writes_reduce_quality_and_recovery_respects_user_limit() {
    let mut budget = VideoBudget::new(Duration::from_millis(30));
    for _ in 0..15 {
        budget.record(Duration::from_millis(75));
    }
    assert_eq!(budget.reduction(), 20);
    for _ in 0..100 {
        budget.record(Duration::from_millis(2));
    }
    assert_eq!(budget.reduction(), 0);
}
