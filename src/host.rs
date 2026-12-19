use std::net::SocketAddrV4;
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, ensure};
use clap::{Parser, value_parser};
use pencil_display::desktop::{self, Capture, PenDevice};
use pencil_display::heartbeat::{self, Beat};
use pencil_display::protocol::{DisplayRect, PixelPen};
use pencil_display::session::{
    BoundSessionServer, FrameSource, OverlaySink, PenSink, SessionBackend, SessionServerOptions,
};

#[derive(Parser)]
#[command(about = "Stream a desktop display to your iPad and receive Apple Pencil input.")]
struct Options {
    /// Network address. For iPad use the PC's IPv4 address on the same LAN.
    #[arg(long, default_value = "127.0.0.1:45902")]
    listen: SocketAddrV4,
    /// Print available monitors and exit.
    #[arg(long)]
    list_monitors: bool,
    /// Screen number shown by --list-monitors.
    #[arg(long, default_value_t = 1, value_parser = value_parser!(u16).range(1..))]
    monitor: u16,
    #[arg(long, default_value_t = 24, value_parser = value_parser!(u16).range(1..=60))]
    fps: u16,
    #[arg(long, default_value_t = 1600, value_parser = value_parser!(u16).range(640..=2560))]
    max_edge: u16,
    #[arg(long, default_value_t = 78, value_parser = value_parser!(u8).range(40..=95))]
    quality: u8,
    /// Include layered windows and the system cursor in the stream.
    ///
    /// On Windows this makes DWM recomposite the cursor on every frame, which
    /// is visible as a fast blink. Use it only for apps that paint on layered
    /// windows.
    #[arg(long)]
    capture_layered: bool,
    /// HTTPS login center. Used only to authorize a direct local connection.
    #[arg(long)]
    center: Option<String>,
    #[arg(long, requires = "center")]
    email: Option<String>,
    #[arg(long, default_value = "Desktop")]
    name: String,
    /// Where the encrypted host identity is stored.
    #[arg(long)]
    identity_dir: Option<std::path::PathBuf>,
    /// Sign in again and re-register this PC (same device ID when known).
    #[arg(long, requires = "center", conflicts_with = "usb")]
    reregister: bool,
    /// Direct cable connection through Apple's local USB service; no LAN listener.
    #[arg(long, conflicts_with_all=["center","email"])]
    usb: bool,
    #[arg(long, requires = "usb")]
    usb_device: Option<String>,
    /// Disable routing iPad microphone audio to a virtual audio cable (VB-CABLE).
    #[arg(long)]
    no_mic: bool,
    /// Explicit Windows output device name for iPad microphone audio (default: auto-detect VB-CABLE).
    #[arg(long)]
    mic_device: Option<String>,
}

#[derive(Clone)]
pub(crate) struct DesktopBackend {
    pub(crate) max_edge: u16,
    pub(crate) quality: u8,
    pub(crate) layered: bool,
    pub(crate) audio_mirror: bool,
    pub(crate) mic_input_enabled: bool,
    pub(crate) mic_output_device: Option<String>,
    pub(crate) halftone: bool,
    pub(crate) chroma_444: bool,
}

impl SessionBackend for DesktopBackend {
    fn with_edge_limit(&self, edge: u16) -> Option<Arc<dyn SessionBackend>> {
        let mut capped = self.clone();
        capped.max_edge = self.max_edge.min(edge);
        Some(Arc::new(capped))
    }
    fn open_video(
        &self,
        display: DisplayRect,
        codec: pencil_display::video::Codec,
        interval: Duration,
    ) -> Result<Box<dyn pencil_display::video::Encoder>> {
        ensure!(!self.layered, "layered windows require GDI");
        pencil_display::video::open(display, self.max_edge, codec, interval)
    }
    fn open_capture(&self, display: DisplayRect) -> Result<Box<dyn FrameSource>> {
        let capture = Capture::new(display, self.max_edge, self.quality)?
            .with_layered(self.layered)
            .with_quality_options(self.halftone, self.chroma_444);
        Ok(Box::new(DesktopCapture {
            capture,
            display,
            next_topology_check: Instant::now(),
        }))
    }

    fn open_pen(&self) -> Result<Box<dyn PenSink>> {
        Ok(Box::new(DesktopPen(PenDevice::new()?)))
    }

    fn open_overlay(&self, display: DisplayRect) -> Result<Box<dyn OverlaySink>> {
        #[cfg(windows)]
        {
            Ok(Box::new(desktop::Overlay::new(display)?))
        }
        #[cfg(not(windows))]
        {
            let _ = display;
            Ok(Box::new(pencil_display::session::NoopOverlay))
        }
    }

    fn audio_enabled(&self) -> bool {
        self.audio_mirror
    }

    fn mic_enabled(&self) -> bool {
        self.mic_input_enabled
    }

    fn mic_output_device(&self) -> Option<String> {
        self.mic_output_device.clone()
    }
}

struct DesktopCapture {
    capture: Capture,
    display: DisplayRect,
    next_topology_check: Instant,
}

impl DesktopCapture {
    fn check_topology(&mut self) -> Result<()> {
        let now = Instant::now();
        if now >= self.next_topology_check {
            ensure!(
                desktop::monitors()?.iter().any(|m| m.rect == self.display),
                "display layout changed; restart with the correct monitor"
            );
            self.next_topology_check = now + Duration::from_secs(1);
        }
        Ok(())
    }
}

impl FrameSource for DesktopCapture {
    fn reduce_quality(&mut self, by: u8) {
        self.capture.reduce_quality(by);
    }
    fn next_jpeg(&mut self) -> Result<Option<Vec<u8>>> {
        self.check_topology()?;
        self.capture.jpeg_if_changed()
    }
    fn supports_parallel_encode(&self) -> bool {
        cfg!(windows)
    }
    fn next_raw(
        &mut self,
        reuse: &mut Vec<u8>,
    ) -> Result<Option<pencil_display::session::RawFrame>> {
        self.check_topology()?;
        #[cfg(windows)]
        {
            self.capture.raw_if_changed(reuse)
        }
        #[cfg(not(windows))]
        {
            let _ = reuse;
            Ok(None)
        }
    }
}

struct DesktopPen(PenDevice);

impl PenSink for DesktopPen {
    fn inject(&mut self, pen: PixelPen) -> Result<()> {
        self.0.inject(pen)
    }
}

pub async fn run() -> Result<()> {
    let options = Options::parse();
    desktop::initialize()?;
    let monitors = desktop::monitors()?;
    if options.list_monitors {
        for (index, monitor) in monitors.iter().enumerate() {
            let (left, top) = monitor.rect.origin();
            let (width, height) = monitor.rect.size();
            let primary = if monitor.primary { " (primary)" } else { "" };
            println!(
                "{}: {width}×{height} at ({left}, {top}){primary}",
                index + 1
            );
        }
        return Ok(());
    }

    let monitor = monitors
        .get(usize::from(options.monitor) - 1)
        .context("monitor not available; see --list-monitors")?;
    let backend = Arc::new(DesktopBackend {
        max_edge: options.max_edge,
        quality: options.quality,
        layered: options.capture_layered,
        audio_mirror: true,
        mic_input_enabled: !options.no_mic,
        mic_output_device: options.mic_device.clone(),
        halftone: true,
        chroma_444: options.quality >= 85,
    });
    if options.usb {
        return crate::usb_host::run(
            backend,
            monitor.rect,
            Duration::from_secs(1) / u32::from(options.fps),
            options.usb_device.as_deref(),
        )
        .await;
    }
    let origin = options
        .center
        .as_ref()
        .map(|center| -> Result<String> {
            let url = reqwest::Url::parse(center)?;
            ensure!(
                url.scheme() == "https"
                    && url.username().is_empty()
                    && url.password().is_none()
                    && url.query().is_none()
                    && url.fragment().is_none()
                    && url.path() == "/",
                "center must be an HTTPS origin"
            );
            Ok(center.trim_end_matches('/').to_string())
        })
        .transpose()?;
    let identity_dir = match &options.identity_dir {
        Some(dir) => dir.clone(),
        None if origin.is_none() => std::path::PathBuf::new(),
        None => pencil_display::identity::default_dir()?,
    };
    let tickets = if origin.is_some() {
        std::fs::create_dir_all(&identity_dir)?;
        Some(pencil_display::authorization::TicketStore::open(
            &identity_dir.join("used_tickets"),
        )?)
    } else {
        None
    };
    let listen_ip = options.listen.ip().to_string();
    let (saved, tls) =
        pencil_display::session::prepare_host_tls(origin.as_deref(), &identity_dir, &listen_ip)?;
    let mut server = BoundSessionServer::bind_with_tls(
        SessionServerOptions::new(
            options.listen,
            monitor.rect,
            Duration::from_secs(1) / u32::from(options.fps),
        ),
        backend,
        tls,
    )?;
    if let Some(origin) = origin {
        let existing = saved;
        let client = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(15))
            .build()?;
        let legacy = if let Some(identity) = existing.as_ref().filter(|_| !options.reregister) {
            match heartbeat::beat(
                &client,
                &heartbeat::Reporter {
                    origin: origin.clone(),
                    host_id: identity.host_id.clone(),
                    token: identity.host_token.clone(),
                    endpoints: vec![format!("wss://{}/session", server.address())],
                    fingerprint: Some(server.fingerprint().to_string()),
                    name: None,
                },
            )
            .await
            {
                Beat::Unauthorized => {
                    heartbeat::revoke_before_serve(&server).await;
                    anyhow::bail!(heartbeat::REAUTH_MESSAGE);
                }
                Beat::Unsupported => true,
                _ => false,
            }
        } else {
            false
        };
        let identity = match existing {
            Some(identity) if !options.reregister && !legacy => identity,
            existing => {
                let email = options
                    .email
                    .as_deref()
                    .context("--email is required for initial or legacy registration")?;
                let password = rpassword::prompt_password("StrokeSpan account password: ")?;
                let endpoint = format!("wss://{}/session", server.address());
                let outcome = pencil_display::registration::register(
                    &client,
                    &pencil_display::registration::Request {
                        origin: &origin,
                        email,
                        password: &password,
                        name: &options.name,
                        endpoint: &endpoint,
                        fingerprint: server.fingerprint(),
                    },
                    existing.as_ref().map(|identity| identity.host_id.as_str()),
                )
                .await?;
                let Some(host_token) = outcome.host_token else {
                    // A v0.1.x center has no persistent identity; fall back to
                    // per-launch registration like the old host did.
                    let verifier = pencil_display::authorization::DirectVerifier::new(
                        &outcome.public_key,
                        &outcome.host_id,
                        server.fingerprint(),
                    )?;
                    server.use_center(verifier);
                    println!(
                        "Sign into the same account on iPad. Pairing code: {} (5 minutes)",
                        outcome.code
                    );
                    return server.serve().await;
                };
                let identity = pencil_display::identity::Identity {
                    host_id: outcome.host_id,
                    host_token,
                    origin: origin.clone(),
                    center_key: outcome.public_key,
                    fingerprint: server.fingerprint().to_string(),
                    cert_der: server.cert_der().to_vec(),
                    key_der: server.key_der().to_vec(),
                    cert_ip: listen_ip.clone(),
                };
                identity.save(&identity_dir)?;
                if !outcome.code.is_empty() {
                    println!(
                        "Sign into the same account on iPad. Pairing code: {} (5 minutes)",
                        outcome.code
                    );
                }
                identity
            }
        };
        let verifier = pencil_display::authorization::DirectVerifier::new(
            &identity.center_key,
            &identity.host_id,
            server.fingerprint(),
        )?
        .with_store(tickets.context("center mode requires a ticket store")?);
        server.use_center(verifier);
        println!("Registered host loaded. After first approval, tap its card on the iPad.");
        let reporter = heartbeat::Reporter {
            origin,
            host_id: identity.host_id,
            token: identity.host_token,
            endpoints: vec![format!("wss://{}/session", server.address())],
            fingerprint: Some(server.fingerprint().to_string()),
            name: None,
        };
        return heartbeat::serve(server, &client, reporter).await;
    } else {
        println!("Copy this pairing link to the iPad app:");
        println!("{}", server.pairing_link());
    }
    server.serve().await
}
