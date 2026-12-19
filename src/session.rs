mod audio_lane;
use std::collections::VecDeque;
use std::net::{SocketAddr, SocketAddrV4, TcpListener};
use std::sync::{
    Arc, Condvar, Mutex,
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
use crate::protocol::{
    ClientInput, DisplayRect, OverlayCommand, OverlaySnapshot, PenSample, PixelPen, Stroke,
};

pub const SESSION_PATH: &str = "/session";
pub(crate) const INPUT_LIMIT: usize = 8 * 1024 * 1024;
pub const DEFAULT_CLIENT_TIMEOUT: Duration = Duration::from_secs(25);
pub const DEFAULT_WRITE_TIMEOUT: Duration = Duration::from_secs(10);

/// Uncompressed top-down BGRA frame ready for parallel JPEG encoding.
pub struct RawFrame {
    pub pixels: Vec<u8>,
    /// Original width, height and bilinear filter when scaling is pending.
    pub source: Option<(u16, u16, bool)>,
    pub width: u16,
    pub height: u16,
    pub quality: u8,
    pub chroma_444: bool,
}

pub trait FrameSource {
    fn reduce_quality(&mut self, _by: u8) {}
    /// Returns an encoded frame, or `None` when the display has not changed.
    fn next_jpeg(&mut self) -> Result<Option<Vec<u8>>>;
    /// Optional fast path: captures raw BGRA pixels into `reuse` so the session
    /// can offload JPEG encoding across a 4-thread worker pool.
    fn next_raw(&mut self, _reuse: &mut Vec<u8>) -> Result<Option<RawFrame>> {
        Ok(None)
    }
    fn supports_parallel_encode(&self) -> bool {
        false
    }
}

pub trait PenSink {
    fn inject(&mut self, pen: PixelPen) -> Result<()>;
}

/// Draws live writing-mode strokes on the PC screen itself.
pub trait OverlaySink {
    fn stroke(&mut self, sample: PenSample) -> Result<()> {
        let _ = sample;
        Ok(())
    }
    fn replace(&mut self, snapshot: &OverlaySnapshot) -> Result<()> {
        self.clear()?;
        for stroke in &snapshot.strokes {
            let points: Vec<[f64; 3]> = stroke.normalized_points().collect();
            let Some(&first) = points.first() else {
                continue;
            };
            let mut emit = |phase, point: [f64; 3]| {
                self.stroke(PenSample {
                    phase,
                    x: point[0],
                    y: point[1],
                    pressure: if phase == crate::protocol::PenPhase::Up {
                        0.0
                    } else {
                        point[2]
                    },
                    tilt_x: 0.0,
                    tilt_y: 0.0,
                    click: None,
                    scroll_y: None,
                    overlay: Some(OverlayCommand::Stroke),
                    style: stroke.style,
                })
            };
            emit(crate::protocol::PenPhase::Down, first)?;
            if points.len() > 2 {
                for &point in &points[1..points.len() - 1] {
                    emit(crate::protocol::PenPhase::Move, point)?;
                }
            }
            emit(
                crate::protocol::PenPhase::Up,
                *points.last().expect("non-empty stroke"),
            )?;
        }
        Ok(())
    }
    fn clear(&mut self) -> Result<()> {
        Ok(())
    }
    fn hide(&mut self) -> Result<()> {
        self.clear()
    }
}

pub struct NoopOverlay;

impl OverlaySink for NoopOverlay {
    fn stroke(&mut self, _: PenSample) -> Result<()> {
        Ok(())
    }
}

pub trait SessionBackend: Send + Sync + 'static {
    fn with_edge_limit(&self, _edge: u16) -> Option<Arc<dyn SessionBackend>> {
        None
    }
    fn open_video(
        &self,
        _display: DisplayRect,
        _codec: crate::video::Codec,
        _interval: Duration,
    ) -> Result<Box<dyn crate::video::Encoder>> {
        anyhow::bail!("hardware unavailable")
    }
    fn open_capture(&self, display: DisplayRect) -> Result<Box<dyn FrameSource>>;
    fn open_pen(&self) -> Result<Box<dyn PenSink>>;
    fn open_overlay(&self, _display: DisplayRect) -> Result<Box<dyn OverlaySink>> {
        Ok(Box::new(NoopOverlay))
    }
    /// The session writer has sent the first frame of a new format.
    fn video_started(&self, _format: &'static str) {}
    fn audio_enabled(&self) -> bool {
        false
    }
    fn start_audio(
        &self,
        sender: tokio::sync::broadcast::Sender<Bytes>,
    ) -> Option<crate::audio::AudioCaptureGuard> {
        crate::audio::spawn_loopback_capture(sender)
    }
    fn mic_enabled(&self) -> bool {
        false
    }
    fn mic_output_device(&self) -> Option<String> {
        None
    }
}

/// Only announce a media change after the first corresponding write succeeds.
#[derive(Default)]
pub(crate) struct VideoProgress {
    compressed: Option<&'static str>,
    sent: Option<&'static str>,
}

impl VideoProgress {
    pub(crate) fn classify(&mut self, bytes: &[u8]) -> Option<&'static str> {
        match bytes {
            b"VSELh264" => self.compressed = Some("H.264"),
            b"VSELhevc" => self.compressed = Some("HEVC"),
            _ if bytes.starts_with(b"VID1") => return self.compressed,
            _ => {}
        }
        None
    }

    pub(crate) fn written(&mut self, format: Option<&'static str>, backend: &dyn SessionBackend) {
        if let Some(current) = format
            && self.sent != format
        {
            backend.video_started(current);
            self.sent = format;
        }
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

#[derive(Default)]
struct AckTracker {
    sent: Mutex<VecDeque<(u32, Instant)>>,
}

impl AckTracker {
    fn sent(&self, seq: u32, at: Instant) {
        let mut sent = self.sent.lock().unwrap();
        if sent.len() >= 256 {
            sent.pop_front();
        }
        sent.push_back((seq, at));
    }

    fn ack(&self, seq: u32, at: Instant) -> Option<u32> {
        let mut sent = self.sent.lock().unwrap();
        let index = sent.iter().position(|(candidate, _)| *candidate == seq)?;
        let (_, sent_at) = sent.remove(index)?;
        Some(
            at.saturating_duration_since(sent_at)
                .as_millis()
                .min(10_000) as u32,
        )
    }

    fn clear(&self) {
        self.sent.lock().unwrap().clear();
    }
}

#[derive(Clone)]
struct SessionConfig {
    lane: audio_lane::AudioLane,
    split: Option<bool>,
    viewport: Option<Viewport>,
    feedback: bool,
    feedback_ack: bool,
    udp_offer: bool,
    listen_ip: std::net::Ipv4Addr,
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
            lane: audio_lane::AudioLane::default(),
            split: None,
            viewport: None,
            feedback: false,
            feedback_ack: false,
            udp_offer: false,
            listen_ip: *options.listen.ip(),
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
            .route("/audio", get(audio_lane::upgrade_audio))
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
    let codecs = headers
        .get("x-strokespan-codecs")
        .and_then(|v| v.to_str().ok())
        .map(crate::video::offers)
        .unwrap_or_default();
    let mut config = config;
    config.viewport = headers
        .get("x-strokespan-view")
        .and_then(|v| v.to_str().ok())
        .and_then(Viewport::parse);
    config.feedback = headers
        .get("x-strokespan-feedback")
        .is_some_and(|value| value == "rtt1");
    config.feedback_ack = config.feedback
        && headers
            .get("x-strokespan-feedback-ack")
            .is_some_and(|value| value == "ack1");
    config.udp_offer = headers
        .get("x-strokespan-video-transport")
        .is_some_and(|value| value == "udp1");
    config.split = match headers
        .get("x-strokespan-audio")
        .and_then(|v| v.to_str().ok())
    {
        Some("split1") => Some(false),
        Some("split1-opus") => Some(true),
        _ => None,
    };
    let mic = headers.get("x-strokespan-mic").is_some_and(|v| v == "MIC1");
    // MIC1 is a binary packet size, not the limit for drawing messages.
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
                stream_until(socket, config, permit, Some(deadline), codecs, mic).await;
            } else {
                stream_until(socket, config, permit, None, codecs, mic).await;
            }
        })
}

#[derive(Clone, Copy)]
pub(crate) struct Viewport {
    width: u16,
    height: u16,
    pub adaptive: bool,
}

impl Viewport {
    pub fn parse(text: &str) -> Option<Self> {
        let mut parts = text.strip_prefix("view1:")?.split(':');
        let width = parts.next()?.parse().ok()?;
        let height = parts.next()?.parse().ok()?;
        let adaptive = match parts.next()? {
            "1" => true,
            "0" => false,
            _ => return None,
        };
        if parts.next().is_some()
            || !(128..=8192).contains(&width)
            || !(128..=8192).contains(&height)
        {
            return None;
        }
        Some(Self {
            width,
            height,
            adaptive,
        })
    }
    fn edge(self, display: DisplayRect) -> u16 {
        let (w, h) = display.size();
        let longest = i64::from(w.max(h));
        let edge = longest
            .min(longest * i64::from(self.width) / i64::from(w))
            .min(longest * i64::from(self.height) / i64::from(h));
        (edge as u16) & !1
    }
}

pub(crate) fn rtt_command(text: &str, updates: &watch::Sender<Option<u32>>) -> bool {
    let Some(ms) = text
        .strip_prefix("video:rtt:")
        .and_then(|value| value.parse::<u32>().ok())
    else {
        return false;
    };
    if ms > 10_000 {
        return false;
    }
    updates.send_replace(Some(ms));
    true
}

fn ack_command(text: &str) -> Option<u32> {
    text.strip_prefix("video:ack:")?.parse().ok()
}

pub(crate) fn viewport_command(text: &str) -> Option<Viewport> {
    let mut parts = text.strip_prefix("video:view:")?.split(':');
    let width = parts.next()?.parse().ok()?;
    let height = parts.next()?.parse().ok()?;
    if parts.next().is_some() || !(128..=8192).contains(&width) || !(128..=8192).contains(&height) {
        return None;
    }
    Some(Viewport {
        width,
        height,
        adaptive: true,
    })
}

pub(crate) fn quality_command(text: &str, updates: &watch::Sender<bool>) -> bool {
    match text {
        "video:auto:0" => updates.send_replace(false),
        "video:auto:1" => updates.send_replace(true),
        _ => return false,
    };
    true
}

const RTT_COOLDOWN: Duration = Duration::from_millis(250);

pub(crate) struct VideoBudget {
    adaptive: bool,
    interval: Duration,
    pressure: i32,
    hold_frames: u16,
    rtt_strikes: u8,
    last_rtt_adjust: Option<Instant>,
    reduction: Arc<AtomicU8>,
}

impl VideoBudget {
    pub(crate) fn new(interval: Duration) -> Self {
        Self {
            interval,
            pressure: 0,
            hold_frames: 0,
            rtt_strikes: 0,
            last_rtt_adjust: None,
            adaptive: true,
            reduction: Arc::new(AtomicU8::new(0)),
        }
    }
    fn reduction(&self) -> u8 {
        self.reduction.load(Ordering::Relaxed)
    }
    pub fn set_adaptive(&mut self, enabled: bool) {
        self.adaptive = enabled;
        self.pressure = 0;
        self.hold_frames = 0;
        self.rtt_strikes = 0;
        self.last_rtt_adjust = None;
        if !enabled {
            self.reduction.store(0, Ordering::Relaxed);
        }
    }
    fn viewport_changed(&mut self) {
        self.pressure = 0;
        self.hold_frames = 0;
        self.rtt_strikes = 0;
        self.last_rtt_adjust = None;
        self.reduction.store(0, Ordering::Relaxed);
    }
    fn record_rtt(&mut self, ms: u32) {
        self.record_rtt_at(ms, Instant::now());
    }
    fn record_rtt_at(&mut self, ms: u32, now: Instant) {
        if !self.adaptive {
            return;
        }
        if ms < 70 {
            self.rtt_strikes = 0;
            return;
        }
        if self
            .last_rtt_adjust
            .is_some_and(|at| now.saturating_duration_since(at) < RTT_COOLDOWN)
        {
            return;
        }
        let step = if ms >= 130 {
            10
        } else {
            self.rtt_strikes = self.rtt_strikes.saturating_add(1);
            if self.rtt_strikes < 2 {
                return;
            }
            5
        };
        self.rtt_strikes = 0;
        self.last_rtt_adjust = Some(now);
        self.reduction
            .store((self.reduction() + step).min(20), Ordering::Relaxed);
        self.pressure = 0;
        self.hold_frames = 120;
    }
    fn record_wifi(&mut self, elapsed: Duration) {
        if !self.adaptive {
            return;
        }
        if elapsed > Duration::from_millis(25) {
            self.reduction
                .store((self.reduction() + 5).min(20), Ordering::Relaxed);
            self.pressure = 0;
            self.hold_frames = 180;
        } else {
            self.record(elapsed);
        }
    }
    pub(crate) fn record(&mut self, elapsed: Duration) {
        if !self.adaptive {
            return;
        }
        if self.hold_frames > 0 {
            self.hold_frames -= 1;
            return;
        }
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

pub enum InputEvent {
    Sample(PenSample),
    Replace(OverlaySnapshot),
}

pub(crate) struct Workers {
    pub compressed: mpsc::Receiver<Bytes>,
    pub control: crate::video::Control,
    pub frames: watch::Receiver<Option<Bytes>>,
    pub input: mpsc::Sender<InputEvent>,
    pub capture: tokio::task::JoinHandle<Result<()>>,
    pub pen: tokio::task::JoinHandle<Result<()>>,
    pub budget: VideoBudget,
    pub view_updates: watch::Sender<Option<Viewport>>,
}

impl Workers {
    pub fn start(
        backend: Arc<dyn SessionBackend>,
        display: DisplayRect,
        interval: Duration,
        codecs: Vec<crate::video::Codec>,
        viewport: Option<Viewport>,
    ) -> Self {
        let (video_tx, compressed) = mpsc::channel(3);
        let control = crate::video::Control::default();
        let commands = control.clone();
        let (tx, frames) = watch::channel(None);
        let (input, events) = mpsc::channel(256);
        let (activity, wake) = watch::channel(Instant::now());
        let budget = VideoBudget::new(interval);
        let reduction = budget.reduction.clone();
        let (view_updates, mut view_rx) = watch::channel(viewport);
        let capture_backend = Arc::clone(&backend);
        let capture = tokio::task::spawn_blocking(move || {
            let timer = HighResTimerGuard::acquire();
            let mut screen;
            loop {
                let view = *view_rx.borrow_and_update();
                screen = view
                    .and_then(|v| capture_backend.with_edge_limit(v.edge(display)))
                    .unwrap_or_else(|| capture_backend.clone());
                let mut opened = false;
                for codec in crate::video::candidates(
                    &codecs,
                    &[crate::video::Codec::Hevc, crate::video::Codec::H264],
                ) {
                    match screen.open_video(display, codec, interval) {
                        Ok(mut encoder) => {
                            opened = true;
                            if let Err(err) = commands.stream(
                                encoder.as_mut(),
                                codec,
                                &video_tx,
                                reduction.clone(),
                                interval,
                            ) {
                                eprintln!("video fallback ({codec:?}): {err}");
                            }
                            break;
                        }
                        Err(err) => {
                            eprintln!("video open ({codec:?}) skipped: {err}");
                        }
                    }
                }
                if opened && commands.take_restart() {
                    continue;
                }
                break;
            }
            drop(timer);
            drop(video_tx);
            if tx.is_closed() {
                return Ok(());
            }
            capture_frames(screen, display, interval, tx, wake, reduction)
        });
        let pen = tokio::task::spawn_blocking(move || {
            inject_with_activity(backend, display, events, activity)
        });
        Self {
            compressed,
            control,
            frames,
            input,
            capture,
            pen,
            budget,
            view_updates,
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
    codecs: Vec<crate::video::Codec>,
    mic: bool,
) {
    let mut stopping = config.control.stopping.subscribe();
    if *stopping.borrow() {
        return;
    }
    let _ = config.connected.send(true);
    let _connected_guard = ConnectionGuard(Arc::clone(&config.connected));
    let (audio_tx, mut audio_rx) = crate::audio::wifi_audio();
    let mut skipped_audio = 0;
    let mut slow_writes = 0u64;
    let mut peak_video_queue = 0;
    let _audio_guard = if config.backend.audio_enabled() {
        config.backend.start_audio(audio_tx)
    } else {
        None
    };
    let mic_enabled = config.backend.mic_enabled();
    let mic_device = config.backend.mic_output_device();
    let display = config.display;
    let client_timeout = config.client_timeout;
    let write_timeout = config.write_timeout;
    let Workers {
        mut frames,
        mut compressed,
        control,
        input,
        capture,
        mut pen,
        mut budget,
        view_updates,
    } = Workers::start(
        config.backend.clone(),
        display,
        config.interval,
        codecs,
        config.viewport,
    );
    let (updates, mut quality) = watch::channel(config.viewport.is_none_or(|v| v.adaptive));
    let (rtt_updates, mut rtt) = watch::channel(None::<u32>);
    let mut view_changed = view_updates.subscribe();
    let ack_tracker = Arc::new(AckTracker::default());
    let udp_stats = Arc::new(crate::video::udp_transport::UdpDevStats::default());
    let udp_fallback = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let udp_session: Option<(
        std::net::UdpSocket,
        crate::video::udp_transport::UdpOffer,
        Arc<crate::video::udp_transport::UdpCipher>,
    )> = if config.udp_offer {
        crate::video::udp_transport::bind_candidate(config.listen_ip).and_then(|(sock, port)| {
            let offer = crate::video::udp_transport::UdpOffer::generate(port, 1).ok()?;
            let cipher =
                crate::video::udp_transport::UdpCipher::new(&offer.key, offer.nonce_salt).ok()?;
            udp_stats.port.store(u32::from(port), Ordering::Relaxed);
            udp_stats.epoch.store(1, Ordering::Relaxed);
            Some((sock, offer, Arc::new(cipher)))
        })
    } else {
        None
    };
    let (udp_peer_tx, mut udp_peer_rx) = watch::channel(None::<SocketAddr>);
    let udp_offer_bytes = udp_session
        .as_ref()
        .map(|(_, offer, _)| Bytes::copy_from_slice(&offer.encode()));
    let udp_sender_ctx = udp_session.as_ref().and_then(|(sock, _, cipher)| {
        let cloned = sock.try_clone().ok()?;
        let tx_stats = Arc::clone(&udp_stats);
        let probe_sock = sock.try_clone().ok()?;
        let probe_cipher = Arc::clone(cipher);
        let peer_tx = udp_peer_tx.clone();
        let probe_fallback = Arc::clone(&udp_fallback);
        tokio::task::spawn_blocking(move || {
            let deadline = Instant::now() + crate::video::udp_transport::PROBE_TIMEOUT;
            let mut buf = [0u8; 64];
            while Instant::now() < deadline && !probe_fallback.load(Ordering::Acquire) {
                match probe_sock.recv_from(&mut buf) {
                    Ok((n, src)) => match probe_cipher.open_probe(&buf[..n]) {
                        Ok(_) => {
                            let _ = peer_tx.send(Some(src));
                            tx_stats.active.store(true, Ordering::Release);
                            return;
                        }
                        Err(_) => {
                            tx_stats.aead_fail.fetch_add(1, Ordering::Relaxed);
                        }
                    },
                    Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(10));
                    }
                    Err(_) => break,
                }
            }
        });
        Some((Arc::new(cloned), Arc::clone(cipher)))
    });
    budget.set_adaptive(*quality.borrow());
    let (mut writer, mut reader) = socket.split();

    let mut microphone = crate::audio::Microphone::open(mic, mic_enabled, mic_device).await;
    let mic_ready = microphone.ready();
    let started = Instant::now();
    let mut queue_drops = 0u64;
    let mut invitation = None;
    let offered = config
        .split
        .filter(|_| config.backend.audio_enabled())
        .map(|opus| {
            let (ticket, rx) = config.lane.offer();
            invitation = Some(ticket);
            (rx, opus)
        });
    let (active, mut split_audio) = watch::channel(false);
    let lane_rx = audio_rx.resubscribe();
    let mut pen_finished = false;
    let reason = tokio::select! {
        // Keep the main session alive after a failed or closed audio connection.
        _ = async { audio_lane::stream(offered,lane_rx,&active).await; std::future::pending::<()>().await } => unreachable!(),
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
            if config.viewport.is_some() && !matches!(timeout(write_timeout,writer.send(Message::Binary(Bytes::from_static(b"QOK1")))).await,Ok(Ok(()))) {return "quality_ack_failed";}
            if config.feedback && !matches!(timeout(write_timeout,writer.send(Message::Binary(Bytes::from_static(if config.feedback_ack { b"FOK2" } else { b"FOK1" })))).await,Ok(Ok(()))) {return "feedback_ack_failed";}
            if let Some(offer_pkt) = udp_offer_bytes {
                let _ = timeout(write_timeout, writer.send(Message::Binary(offer_pkt))).await;
            }
            let mut udp_announced = false;
            let mut udp_pkt_seq = 0u32;
            let mut udp_epoch = 1u32;
            if let Some(ticket)=invitation && !matches!(timeout(write_timeout,writer.send(Message::Binary(ticket))).await,Ok(Ok(()))) {return "audio_offer_failed";}
            if mic_ready && !matches!(timeout(write_timeout,writer.send(Message::Binary(Bytes::from_static(b"MOK1")))).await,Ok(Ok(()))) {return "mic_ack_failed";}
            let mut heartbeat = tokio::time::interval(Duration::from_secs(10));
            heartbeat.tick().await;
            let mut progress = VideoProgress::default();
            loop {
                let mut video = None;
                let msg = tokio::select! {
                    biased;
                    Ok(()) = quality.changed()=>{budget.set_adaptive(*quality.borrow_and_update());continue;}
                    Ok(()) = rtt.changed()=>{
                        if let Some(ms)=*rtt.borrow_and_update() { budget.record_rtt(ms); }
                        continue;
                    }
                    Ok(()) = view_changed.changed()=>{
                        budget.viewport_changed();
                        ack_tracker.clear();
                        udp_epoch = udp_epoch.wrapping_add(1);
                        udp_stats.epoch.store(udp_epoch, Ordering::Relaxed);
                        continue;
                    }
                    Ok(()) = udp_peer_rx.changed() => {
                        if udp_peer_rx.borrow_and_update().is_some() && !udp_announced && !udp_fallback.load(Ordering::Acquire) {
                            udp_announced = true;
                            let _ = timeout(write_timeout, writer.send(Message::Binary(Bytes::from_static(crate::video::udp_transport::UACT_MAGIC)))).await;
                        }
                        continue;
                    }
                    Ok(()) = split_audio.changed() => {
                        if *split_audio.borrow_and_update() { continue; }
                        audio_rx = audio_rx.resubscribe();
                        Message::Binary(Bytes::from_static(b"PCM1"))
                    }
                    Some(audio_pkt) = crate::audio::next_audio(&mut audio_rx, &mut skipped_audio), if !*split_audio.borrow() => Message::Binary(audio_pkt),
                    Some(packet)=compressed.recv()=>{
                        peak_video_queue = peak_video_queue.max(compressed.len()+1);
                        if config.feedback_ack && packet.len() >= 9 && packet.starts_with(b"VID1") {
                            let seq = u32::from_le_bytes(packet[5..9].try_into().unwrap());
                            ack_tracker.sent(seq, Instant::now());
                        }
                        video = progress.classify(&packet);
                        if udp_announced
                            && !udp_fallback.load(Ordering::Acquire)
                            && let Some(peer) = { let p = *udp_peer_rx.borrow(); p } && let Some((sock, cipher)) = udp_sender_ctx.as_ref()
                            && packet.len() > 17
                            && packet.starts_with(b"VID1")
                        {
                            let flags = packet[4];
                            let fseq = u32::from_le_bytes(packet[5..9].try_into().unwrap());
                            let pts = u64::from_le_bytes(packet[9..17].try_into().unwrap());
                            let codec_id = u8::from(matches!(video, Some("HEVC")));
                            match crate::video::udp_transport::packetize_frame(
                                cipher,
                                udp_epoch,
                                &mut udp_pkt_seq,
                                fseq,
                                pts,
                                flags,
                                codec_id,
                                &packet[17..],
                            ) {
                                Ok(datagrams) => {
                                    let pkt_count = datagrams.len() as u64;
                                    let byte_count: u64 = datagrams.iter().map(|d| d.len() as u64).sum();
                                    let sock = Arc::clone(sock);
                                    let interval = config.interval;
                                    let sent = tokio::task::spawn_blocking(move || {
                                        crate::video::udp_transport::send_paced(&sock, peer, &datagrams, interval)
                                    }).await;
                                    if matches!(sent, Ok(Ok(()))) {
                                        udp_stats.tx_frames.fetch_add(1, Ordering::Relaxed);
                                        udp_stats.tx_pkts.fetch_add(pkt_count, Ordering::Relaxed);
                                        udp_stats.tx_bytes.fetch_add(byte_count, Ordering::Relaxed);
                                        progress.written(video, config.backend.as_ref());
                                        continue;
                                    }
                                    udp_fallback.store(true, Ordering::Release);
                                    udp_stats.active.store(false, Ordering::Release);
                                }
                                Err(_) => {
                                    // Frame exceeds 512 fragments or seq wrap -> degrade cleanly to TCP
                                    udp_fallback.store(true, Ordering::Release);
                                    udp_stats.active.store(false, Ordering::Release);
                                }
                            }
                        }
                        Message::Binary(packet)
                    },
                    changed = frames.changed() => {
                        if changed.is_err() {
                            break "capture_worker";
                        }
                        let Some(frame) = frames.borrow_and_update().clone() else {
                            continue;
                        };
                        video = Some("JPEG");
                        Message::Binary(frame)
                    }
                    _ = heartbeat.tick() => Message::Ping(Bytes::new()),
                };
                let before = Instant::now();
                match timeout(write_timeout, writer.send(msg)).await {
                    Ok(Ok(())) => {
                        let elapsed = before.elapsed();
                        if elapsed > Duration::from_millis(25) { slow_writes += 1; }
                        if video.is_some() || elapsed > Duration::from_millis(25) { budget.record_wifi(elapsed); }
                        progress.written(video, config.backend.as_ref());
                    },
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
                        let message = if text.len() > 512 {
                            let Ok(Ok(snapshot)) = tokio::task::spawn_blocking(move || {
                                serde_json::from_str::<OverlaySnapshot>(text.as_str())
                            }).await else { break "invalid_snapshot"; };
                            ClientInput::Snapshot(snapshot)
                        } else {
                            if config.feedback_ack
                                && let Some(seq) = ack_command(text.as_str())
                            {
                                if let Some(ms) = ack_tracker.ack(seq, Instant::now()) {
                                    rtt_updates.send_replace(Some(ms));
                                }
                                continue;
                            }
                            if config.feedback {
                                if let Some(view) = viewport_command(text.as_str()) {
                                    let current = *view_updates.borrow();
                                    if current.is_none_or(|v| v.width != view.width || v.height != view.height) {
                                        // Publish the size before waking the capture loop.
                                        view_updates.send_replace(Some(view));
                                        control.restart();
                                    }
                                    continue;
                                }
                                if rtt_command(text.as_str(), &rtt_updates) { continue; }
                            }
                            if text.as_str() == "video:tcp" {
                                udp_fallback.store(true, Ordering::Release);
                                udp_stats.active.store(false, Ordering::Release);
                                continue;
                            }
                            if udp_stats.record_stats_cmd(text.as_str()) { continue; }
                            if quality_command(text.as_str(),&updates) || control.handle(text.as_str()){continue;}
                            let Ok(message) = serde_json::from_str::<ClientInput>(text.as_str()) else {
                                break "invalid_json";
                            };
                            message
                        };
                        let accepted = match message {
                            ClientInput::Sample(sample) => queue_sample_counted(&input, sample, display, &mut queue_drops).await,
                            ClientInput::Snapshot(snapshot) => queue_snapshot_counted(&input, snapshot, display).await,
                        };
                        if !accepted {
                            break "invalid_or_stalled_input";
                        }
                    }
                    Message::Ping(_) | Message::Pong(_) => (),
                    Message::Close(_) => break "client_close",
                    Message::Binary(data) => if !microphone.accept(&data){ break "unexpected_binary"; },
                }
            }
        } => reason,
    };

    config.lane.clear();
    drop(input);
    drop(frames);
    drop(compressed);
    if !pen_finished {
        log_worker("Pen", pen.await);
    }
    log_worker("Desktop capture", capture.await);
    if crate::video::udp_transport::dev_mode_enabled() {
        eprintln!(
            "session closed reason={reason} duration_ms={} queue_drops={queue_drops} audio_skipped={skipped_audio} slow_writes={slow_writes} peak_video_queue={peak_video_queue} {}",
            started.elapsed().as_millis(),
            udp_stats.summary()
        );
    } else {
        eprintln!(
            "session closed reason={reason} duration_ms={} queue_drops={queue_drops} audio_skipped={skipped_audio} slow_writes={slow_writes} peak_video_queue={peak_video_queue}",
            started.elapsed().as_millis()
        );
    }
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

fn congested_interval(interval: Duration, pressure: u8) -> Duration {
    interval * (20 + u32::from(pressure.min(20))) / 20
}

const ENCODE_WORKERS: usize = 4;

struct EncodeQueue {
    jobs: VecDeque<(u64, RawFrame)>,
    closed: bool,
}

struct ParallelEncoderPool {
    queue: Arc<(Mutex<EncodeQueue>, Condvar)>,
    recycle: Arc<Mutex<Vec<Vec<u8>>>>,
    workers: Vec<thread::JoinHandle<()>>,
}

fn publish_jpeg(
    frames: &watch::Sender<Option<Bytes>>,
    latest: &Mutex<u64>,
    seq: u64,
    jpeg: &mut Vec<u8>,
) {
    // Check and publish together: an older worker can be descheduled between them.
    let mut last = latest.lock().unwrap_or_else(|e| e.into_inner());
    if seq > *last {
        *last = seq;
        let cap = jpeg.capacity();
        let owned = std::mem::replace(jpeg, Vec::with_capacity(cap));
        let _ = frames.send(Some(Bytes::from(owned)));
    }
}

#[test]
fn scale_workers_cannot_rewind_display() {
    let (tx, rx) = watch::channel(None);
    let latest = Mutex::new(0);
    let mut newer = b"new".to_vec();
    let mut older = b"old".to_vec();
    publish_jpeg(&tx, &latest, 2, &mut newer);
    publish_jpeg(&tx, &latest, 1, &mut older);
    assert_eq!(rx.borrow().as_deref(), Some(b"new".as_slice()));
}

impl ParallelEncoderPool {
    fn new(worker_count: usize, frames: watch::Sender<Option<Bytes>>) -> Self {
        let queue = Arc::new((
            Mutex::new(EncodeQueue {
                jobs: VecDeque::with_capacity(worker_count),
                closed: false,
            }),
            Condvar::new(),
        ));
        let recycle: Arc<Mutex<Vec<Vec<u8>>>> = Arc::new(Mutex::new(Vec::with_capacity(6)));
        let latest_sent = Arc::new(Mutex::new(0u64));
        let mut workers = Vec::with_capacity(worker_count);

        for idx in 0..worker_count {
            let queue = Arc::clone(&queue);
            let recycle = Arc::clone(&recycle);
            let frames = frames.clone();
            let latest_sent = Arc::clone(&latest_sent);
            let handle = thread::Builder::new()
                .name(format!("strokespan-enc-{idx}"))
                .spawn(move || {
                    let mut scaled = Vec::new();
                    let mut jpeg = Vec::with_capacity(256 * 1024);
                    loop {
                        let job = {
                            let (lock, cvar) = &*queue;
                            let mut state = lock.lock().unwrap_or_else(|e| e.into_inner());
                            while state.jobs.is_empty() && !state.closed {
                                state = cvar.wait(state).unwrap_or_else(|e| e.into_inner());
                            }
                            if state.closed {
                                None
                            } else {
                                state.jobs.pop_front()
                            }
                        };
                        let Some((seq, raw)) = job else {
                            break;
                        };
                        if frames.is_closed() {
                            break;
                        }
                        let Some(pixels) = crate::scale::scale_bgra(&raw, &mut scaled) else {
                            continue;
                        };
                        jpeg.clear();
                        let mut encoder = jpeg_encoder::Encoder::new(&mut jpeg, raw.quality);
                        encoder.set_sampling_factor(if raw.chroma_444 {
                            jpeg_encoder::SamplingFactor::F_1_1
                        } else {
                            jpeg_encoder::SamplingFactor::F_2_2
                        });
                        let ok = encoder
                            .encode(pixels, raw.width, raw.height, jpeg_encoder::ColorType::Bgra)
                            .is_ok();
                        // Return pixel buffer to the capture thread before publishing.
                        if let Ok(mut pool) = recycle.lock()
                            && pool.len() < 6
                        {
                            pool.push(raw.pixels);
                        }
                        if ok {
                            publish_jpeg(&frames, &latest_sent, seq, &mut jpeg);
                        }
                    }
                })
                .expect("spawn jpeg encoder worker");
            workers.push(handle);
        }

        Self {
            queue,
            recycle,
            workers,
        }
    }

    fn take_buffer(&self) -> Vec<u8> {
        self.recycle
            .lock()
            .ok()
            .and_then(|mut pool| pool.pop())
            .unwrap_or_default()
    }

    fn submit(&self, seq: u64, raw: RawFrame) {
        let mut dropped_pixels = Vec::new();
        {
            let (lock, cvar) = &*self.queue;
            let mut state = lock.lock().unwrap_or_else(|e| e.into_inner());
            if state.closed {
                return;
            }
            // Keep queue bounded to worker count so latency never accumulates.
            while state.jobs.len() >= ENCODE_WORKERS {
                if let Some((_, dropped)) = state.jobs.pop_front() {
                    dropped_pixels.push(dropped.pixels);
                }
            }
            state.jobs.push_back((seq, raw));
            cvar.notify_one();
        }
        if !dropped_pixels.is_empty()
            && let Ok(mut pool) = self.recycle.lock()
        {
            for buf in dropped_pixels {
                if pool.len() >= 6 {
                    break;
                }
                pool.push(buf);
            }
        }
    }
}

impl Drop for ParallelEncoderPool {
    fn drop(&mut self) {
        {
            let (lock, cvar) = &*self.queue;
            let mut state = lock.lock().unwrap_or_else(|e| e.into_inner());
            state.closed = true;
            state.jobs.clear();
            cvar.notify_all();
        }
        for worker in self.workers.drain(..) {
            let _ = worker.join();
        }
    }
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
    let pool = capture
        .supports_parallel_encode()
        .then(|| ParallelEncoderPool::new(ENCODE_WORKERS, frames.clone()));
    let runtime = tokio::runtime::Handle::current();
    let mut last_change = Instant::now();
    let mut elapsed = Duration::ZERO;
    let mut polls = 0u64;
    let mut encoded = 0u64;
    let mut seq = 0u64;
    let mut reuse = Vec::new();
    while !frames.is_closed() {
        let start = Instant::now();
        let pressure = reduction.load(Ordering::Relaxed);
        capture.reduce_quality(pressure);
        if let Some(pool) = pool.as_ref() {
            if reuse.capacity() == 0 {
                reuse = pool.take_buffer();
            }
            let raw = capture.next_raw(&mut reuse)?;
            elapsed += start.elapsed();
            polls += 1;
            if let Some(raw) = raw {
                last_change = Instant::now();
                encoded += 1;
                seq += 1;
                pool.submit(seq, raw);
            }
        } else {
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
        }
        let last_input = *wake.borrow_and_update();
        let period = congested_interval(
            capture_interval(interval, last_change.max(last_input).elapsed()),
            pressure,
        );
        let target = start + period;
        let remaining = target.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            continue;
        }
        if period <= interval && remaining <= Duration::from_millis(50) {
            // Active streaming: hybrid OS sleep + short spin-wait avoids Tokio timer-wheel jitter.
            let spin_margin = Duration::from_micros(500);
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
    input: &mpsc::Sender<InputEvent>,
    sample: PenSample,
    display: DisplayRect,
    drops: &mut u64,
) -> bool {
    use crate::protocol::{ClickButton, PenPhase};
    if sample.to_pixels(display).is_none() {
        return false;
    }
    let droppable_motion = sample.overlay.is_none()
        && ((matches!(
            sample.click,
            None | Some(
                ClickButton::Drag | ClickButton::Smart | ClickButton::Hover | ClickButton::Eraser
            )
        ) && sample.phase == PenPhase::Move)
            || matches!(sample.click, Some(ClickButton::Scroll)));
    if droppable_motion {
        return match input.try_send(InputEvent::Sample(sample)) {
            Ok(()) => true,
            Err(mpsc::error::TrySendError::Closed(_)) => false,
            Err(mpsc::error::TrySendError::Full(_)) => {
                *drops += 1;
                true
            }
        };
    }
    matches!(
        timeout(
            Duration::from_secs(2),
            input.send(InputEvent::Sample(sample))
        )
        .await,
        Ok(Ok(()))
    )
}

pub(crate) async fn queue_snapshot_counted(
    input: &mpsc::Sender<InputEvent>,
    snapshot: OverlaySnapshot,
    display: DisplayRect,
) -> bool {
    if !snapshot.is_valid()
        || snapshot.strokes.iter().any(|stroke| {
            stroke.normalized_points().any(|point| {
                PenSample {
                    phase: crate::protocol::PenPhase::Move,
                    x: point[0],
                    y: point[1],
                    pressure: point[2],
                    tilt_x: 0.0,
                    tilt_y: 0.0,
                    click: None,
                    scroll_y: None,
                    overlay: Some(OverlayCommand::Stroke),
                    style: stroke.style,
                }
                .to_pixels(display)
                .is_none()
            })
        })
    {
        return false;
    }
    matches!(
        timeout(
            Duration::from_secs(2),
            input.send(InputEvent::Replace(snapshot))
        )
        .await,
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
        overlay: None,
        style: None,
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
    let Some(InputEvent::Sample(first)) = first else {
        panic!("missing sample")
    };
    assert_eq!(first.phase, PenPhase::Down);
    let Some(InputEvent::Sample(last)) = rx.try_recv().ok() else {
        panic!("missing sample")
    };
    assert_eq!(last.phase, PenPhase::Up);
}

#[cfg(test)]
#[tokio::test]
async fn overlay_moves_are_not_dropped_when_queue_is_full() {
    use crate::protocol::{OverlayCommand, PenPhase};
    let display = DisplayRect::new(0, 0, 10, 10).unwrap();
    let (tx, mut rx) = mpsc::channel(1);
    let mut drops = 0;
    let mut sample = PenSample {
        phase: PenPhase::Down,
        x: 0.5,
        y: 0.5,
        pressure: 0.5,
        tilt_x: 0.0,
        tilt_y: 0.0,
        click: None,
        scroll_y: None,
        overlay: Some(OverlayCommand::Stroke),
        style: None,
    };
    assert!(queue_sample_counted(&tx, sample, display, &mut drops).await);
    sample.phase = PenPhase::Move;
    let (queued, first) = tokio::join!(
        biased;
        queue_sample_counted(&tx, sample, display, &mut drops),
        rx.recv()
    );
    assert!(queued);
    assert_eq!(drops, 0);
    let Some(InputEvent::Sample(first)) = first else {
        panic!("missing sample")
    };
    assert_eq!(first.phase, PenPhase::Down);
    let Some(InputEvent::Sample(last)) = rx.try_recv().ok() else {
        panic!("missing sample")
    };
    assert_eq!(last.phase, PenPhase::Move);
}

pub fn inject_samples(
    backend: Arc<dyn SessionBackend>,
    display: DisplayRect,
    events: mpsc::Receiver<InputEvent>,
) -> Result<()> {
    inject_with_activity(backend, display, events, watch::channel(Instant::now()).0)
}

fn inject_with_activity(
    backend: Arc<dyn SessionBackend>,
    display: DisplayRect,
    mut events: mpsc::Receiver<InputEvent>,
    activity: watch::Sender<Instant>,
) -> Result<()> {
    use crate::protocol::{ClickButton, PenPhase};
    let mut device = backend.open_pen()?;
    let mut overlay = match backend.open_overlay(display) {
        Ok(overlay) => overlay,
        Err(error) => {
            eprintln!("overlay unavailable: {error}");
            Box::new(NoopOverlay) as Box<dyn OverlaySink>
        }
    };
    let mut inject = |pen: PixelPen| -> Result<()> { device.inject(pen) };
    let mut stroke = Stroke::default();
    let mut result = Ok(());
    let mut consecutive_errors = 0;
    let mut dropped = 0u64;
    let mut injected = 0u64;
    while let Some(event) = events.blocking_recv() {
        let sample = match event {
            InputEvent::Replace(snapshot) => {
                match overlay.replace(&snapshot) {
                    Ok(()) => {
                        activity.send_replace(Instant::now());
                    }
                    Err(error) => eprintln!("overlay: {error}"),
                }
                continue;
            }
            InputEvent::Sample(sample) => sample,
        };
        if let Some(command) = sample.overlay {
            let outcome = match command {
                OverlayCommand::Stroke => overlay.stroke(sample),
                OverlayCommand::Clear => overlay.clear(),
                OverlayCommand::Hide => overlay.hide(),
            };
            match outcome {
                Ok(()) => {
                    activity.send_replace(Instant::now());
                }
                Err(error) => eprintln!("overlay: {error}"),
            }
            continue;
        }
        let release = sample.phase == PenPhase::Up
            && matches!(
                sample.click,
                None | Some(
                    ClickButton::Drag
                        | ClickButton::Smart
                        | ClickButton::Hover
                        | ClickButton::Eraser
                )
            );
        match stroke.try_inject(sample, display, |pen| {
            if release {
                retry_release(|| inject(pen))
            } else {
                inject(pen)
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
        result = result.and(retry_release(|| inject(pen)));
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
async fn atomic_replacement_is_queued_as_one_item() {
    let display = DisplayRect::new(0, 0, 100, 100).unwrap();
    let (tx, mut rx) = mpsc::channel(1);
    let snapshot: OverlaySnapshot = serde_json::from_value(serde_json::json!({
        "overlay": "replace",
        "strokes": [{
            "style": {"color":255,"width":0.01,"opacity":1,"tool":"pen","stroke_id":9},
            "points": (0..500).flat_map(|i| [(i * 130) as u16, 32768, 32768]).collect::<Vec<_>>()
        }]
    }))
    .unwrap();
    assert!(snapshot.is_valid());
    let (queued, event) = tokio::join!(
        biased;
        queue_snapshot_counted(&tx, snapshot, display),
        rx.recv()
    );
    assert!(queued);
    let Some(InputEvent::Replace(received)) = event else {
        panic!("expected replacement event")
    };
    assert_eq!(received.strokes[0].points.len(), 1500);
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
    tx.try_send(InputEvent::Sample(
        serde_json::from_str(
            r#"{"phase":"down","x":0.5,"y":0.5,"pressure":0.5,"tilt_x":0,"tilt_y":0}"#,
        )
        .unwrap(),
    ))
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
#[test]
fn overlay_commands_route_to_the_overlay_without_pen_injection() {
    use crate::protocol::{OverlayCommand, PenPhase};

    #[derive(Debug, PartialEq)]
    enum Event {
        Stroke(PenPhase, f64, Option<OverlayCommand>),
        Clear,
        Hide,
    }

    struct PanicPen;
    impl PenSink for PanicPen {
        fn inject(&mut self, _: PixelPen) -> Result<()> {
            panic!("overlay sample leaked into OS pen injection");
        }
    }

    struct SpyOverlay(Arc<Mutex<Vec<Event>>>);
    impl OverlaySink for SpyOverlay {
        fn stroke(&mut self, sample: PenSample) -> Result<()> {
            self.0
                .lock()
                .unwrap()
                .push(Event::Stroke(sample.phase, sample.x, sample.overlay));
            Ok(())
        }
        fn clear(&mut self) -> Result<()> {
            self.0.lock().unwrap().push(Event::Clear);
            Ok(())
        }
        fn hide(&mut self) -> Result<()> {
            self.0.lock().unwrap().push(Event::Hide);
            Ok(())
        }
    }

    struct Backend(Arc<Mutex<Vec<Event>>>);
    impl SessionBackend for Backend {
        fn open_capture(&self, _: DisplayRect) -> Result<Box<dyn FrameSource>> {
            unreachable!()
        }
        fn open_pen(&self) -> Result<Box<dyn PenSink>> {
            Ok(Box::new(PanicPen))
        }
        fn open_overlay(&self, _: DisplayRect) -> Result<Box<dyn OverlaySink>> {
            Ok(Box::new(SpyOverlay(self.0.clone())))
        }
    }

    let events = Arc::new(Mutex::new(Vec::new()));
    let backend: Arc<dyn SessionBackend> = Arc::new(Backend(events.clone()));
    let (tx, rx) = mpsc::channel(8);
    for input in [
        r#"{"phase":"down","x":0.25,"y":0.75,"pressure":0.5,"tilt_x":0,"tilt_y":0,"overlay":"stroke","style":{"color":255,"width":0.01,"opacity":1,"tool":"pen"}}"#,
        r#"{"phase":"up","x":0,"y":0,"pressure":0,"tilt_x":0,"tilt_y":0,"overlay":"clear"}"#,
        r#"{"phase":"up","x":0,"y":0,"pressure":0,"tilt_x":0,"tilt_y":0,"overlay":"hide"}"#,
    ] {
        tx.try_send(InputEvent::Sample(serde_json::from_str(input).unwrap()))
            .unwrap();
    }
    drop(tx);
    let (activity, wake) = watch::channel(Instant::now());
    let keep_open = activity.clone();
    inject_with_activity(
        backend,
        DisplayRect::new(0, 0, 100, 100).unwrap(),
        rx,
        activity,
    )
    .unwrap();
    assert_eq!(
        *events.lock().unwrap(),
        vec![
            Event::Stroke(PenPhase::Down, 0.25, Some(OverlayCommand::Stroke)),
            Event::Clear,
            Event::Hide,
        ]
    );
    assert!(wake.has_changed().unwrap());
    drop(keep_open);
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

#[cfg(test)]
#[tokio::test]
async fn parallel_encoder_pool_encodes_valid_jpegs_across_workers() {
    let (tx, mut rx) = watch::channel(None);
    let pool = ParallelEncoderPool::new(ENCODE_WORKERS, tx);
    for seq in 1..=8u64 {
        let mut pixels = pool.take_buffer();
        pixels.resize(32 * 32 * 4, (seq * 20) as u8);
        pool.submit(
            seq,
            RawFrame {
                pixels,
                source: None,
                width: 32,
                height: 32,
                quality: 75,
                chroma_444: false,
            },
        );
    }
    timeout(Duration::from_secs(2), rx.changed())
        .await
        .expect("encoder pool produced a frame")
        .unwrap();
    let jpeg = rx.borrow().clone().expect("jpeg bytes");
    assert!(jpeg.starts_with(&[0xFF, 0xD8]));
    assert!(jpeg.ends_with(&[0xFF, 0xD9]));
    drop(pool);
}

#[test]
fn wifi_budget_reacts_to_large_write_without_affecting_usb() {
    let mut wifi = VideoBudget::new(Duration::from_millis(33));
    wifi.record_wifi(Duration::from_millis(25));
    assert_eq!(wifi.reduction(), 0);
    wifi.record_wifi(Duration::from_millis(26));
    assert_eq!(wifi.reduction(), 5);
    for _ in 0..10 {
        wifi.record_wifi(Duration::from_millis(26));
    }
    assert_eq!(wifi.reduction(), 20);
    for _ in 0..20 {
        wifi.record_wifi(Duration::from_millis(3));
    }
    assert_eq!(wifi.reduction(), 20, "hold recovery after a large write");
    for _ in 0..180 {
        wifi.record_wifi(Duration::from_millis(3));
    }
    assert_eq!(wifi.reduction(), 15);
    let mut usb = VideoBudget::new(Duration::from_millis(16));
    for _ in 0..2 {
        usb.record(Duration::from_millis(26));
    }
    assert_eq!(usb.reduction(), 0);
    usb.record(Duration::from_millis(26));
    assert_eq!(usb.reduction(), 5);
}

#[test]
fn congestion_stretches_capture_interval() {
    assert_eq!(
        congested_interval(Duration::from_millis(20), 0),
        Duration::from_millis(20)
    );
    assert_eq!(
        congested_interval(Duration::from_millis(20), 10),
        Duration::from_millis(30)
    );
    assert_eq!(
        congested_interval(Duration::from_millis(20), 20),
        Duration::from_millis(40)
    );
}

#[test]
fn budget_reduction_is_shared() {
    let mut budget = VideoBudget::new(Duration::from_millis(10));
    let reduction = budget.reduction.clone();
    for _ in 0..3 {
        budget.record(Duration::from_millis(20));
    }
    assert_eq!(reduction.load(Ordering::Relaxed), 5);
}

#[cfg(test)]
#[test]
fn ipad_viewport_and_manual_quality_are_independent() {
    let view = Viewport::parse("view1:1536:2048:0").unwrap();
    assert_eq!(
        view.edge(DisplayRect::new(-3840, 0, 0, 2160).unwrap()),
        1536
    );
    assert_eq!(view.edge(DisplayRect::new(0, 0, 1080, 1920).unwrap()), 1920);
    let split = Viewport::parse("view1:1600:720:1").unwrap();
    assert_eq!(
        split.edge(DisplayRect::new(0, 0, 3840, 2160).unwrap()),
        1280
    );
    for invalid in [
        "view1:0:720:1",
        "view1:640:65000:1",
        "view1:800:800:2",
        "view1:800:800:1:0",
    ] {
        assert!(Viewport::parse(invalid).is_none());
    }
    let mut budget = VideoBudget::new(Duration::from_millis(16));
    budget.record_wifi(Duration::from_millis(120));
    assert_ne!(budget.reduction(), 0);
    budget.set_adaptive(view.adaptive);
    for _ in 0..1000 {
        budget.record_wifi(Duration::from_secs(1));
        budget.record(Duration::from_secs(1));
    }
    assert_eq!(budget.reduction(), 0);
    budget.set_adaptive(split.adaptive);
    budget.record_wifi(Duration::from_millis(120));
    assert_eq!(budget.reduction(), 5);
}

#[cfg(test)]
#[test]
fn rtt_feedback_is_bounded_and_respects_manual_quality() {
    let (tx, rx) = watch::channel(None);
    assert!(rtt_command("video:rtt:42", &tx));
    assert_eq!(*rx.borrow(), Some(42));
    assert!(!rtt_command("video:rtt:10001", &tx));
    assert!(!rtt_command("video:rtt:-1", &tx));
    assert!(!rtt_command("video:rtt:", &tx));
    assert_eq!(*rx.borrow(), Some(42));

    let mut budget = VideoBudget::new(Duration::from_millis(16));
    let t0 = Instant::now();
    budget.record_rtt_at(69, t0);
    assert_eq!(budget.reduction(), 0);
    // Single moderate spike is ignored; a consecutive one adjusts.
    budget.record_rtt_at(70, t0 + Duration::from_millis(16));
    assert_eq!(budget.reduction(), 0);
    budget.record_rtt_at(75, t0 + Duration::from_millis(32));
    assert_eq!(budget.reduction(), 5);
    // Same-window ACKs inside cooldown do not compound.
    budget.record_rtt_at(140, t0 + Duration::from_millis(80));
    assert_eq!(budget.reduction(), 5);
    // After cooldown, a severe spike steps +10 and holds across fast frames.
    budget.record_rtt_at(130, t0 + Duration::from_millis(300));
    assert_eq!(budget.reduction(), 15);
    for _ in 0..100 {
        budget.record(Duration::from_millis(2));
    }
    assert_eq!(
        budget.reduction(),
        15,
        "RTT reduction holds across fast frames"
    );
    budget.record_rtt_at(180, t0 + Duration::from_millis(600));
    assert_eq!(budget.reduction(), 20);
    budget.set_adaptive(false);
    budget.record_rtt_at(220, t0 + Duration::from_millis(900));
    assert_eq!(budget.reduction(), 0);
}

#[cfg(test)]
#[test]
fn live_viewport_updates_are_bounded() {
    let portrait = viewport_command("video:view:1536:2048").unwrap();
    assert_eq!(
        portrait.edge(DisplayRect::new(0, 0, 3840, 2160).unwrap()),
        1536
    );
    assert!(viewport_command("video:view:127:2048").is_none());
    assert!(viewport_command("video:view:1536:2048:1").is_none());
    assert!(viewport_command("video:view:65000:2048").is_none());
}

#[cfg(test)]
#[test]
fn ack_tracker_reports_delivery_once_and_discards_old_samples() {
    let tracker = AckTracker::default();
    let start = Instant::now();
    tracker.sent(7, start);
    tracker.sent(8, start + Duration::from_millis(4));
    assert_eq!(tracker.ack(7, start + Duration::from_millis(32)), Some(32));
    assert_eq!(tracker.ack(7, start + Duration::from_millis(40)), None);
    assert_eq!(tracker.ack(8, start + Duration::from_millis(44)), Some(40));
    for seq in 0..300 {
        tracker.sent(seq, start);
    }
    assert!(tracker.sent.lock().unwrap().len() <= 256);
    tracker.clear();
    assert!(tracker.sent.lock().unwrap().is_empty());
}
