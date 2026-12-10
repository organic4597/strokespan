use std::net::SocketAddrV4;
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, ensure};
use clap::{Parser, value_parser};
use pencil_display::desktop::{self, Capture, PenDevice};
use pencil_display::protocol::{DisplayRect, PixelPen};
use pencil_display::session::{
    BoundSessionServer, FrameSource, PenSink, SessionBackend, SessionServerOptions,
};

#[derive(Parser)]
#[command(about = "Stream a Windows display to your iPad and receive Apple Pencil input.")]
struct Options {
    /// Network address. For iPad use the PC's IPv4 address on the same LAN.
    #[arg(long, default_value = "127.0.0.1:45902")]
    listen: SocketAddrV4,
    /// Print available Windows monitors and exit.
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
}

struct DesktopBackend {
    max_edge: u16,
    quality: u8,
    layered: bool,
}

impl SessionBackend for DesktopBackend {
    fn open_capture(&self, display: DisplayRect) -> Result<Box<dyn FrameSource>> {
        let capture =
            Capture::new(display, self.max_edge, self.quality)?.with_layered(self.layered);
        Ok(Box::new(DesktopCapture {
            capture,
            display,
            next_topology_check: Instant::now(),
        }))
    }

    fn open_pen(&self) -> Result<Box<dyn PenSink>> {
        Ok(Box::new(DesktopPen(PenDevice::new()?)))
    }
}

struct DesktopCapture {
    capture: Capture,
    display: DisplayRect,
    next_topology_check: Instant,
}

impl FrameSource for DesktopCapture {
    fn next_jpeg(&mut self) -> Result<Option<Vec<u8>>> {
        let now = Instant::now();
        if now >= self.next_topology_check {
            ensure!(
                desktop::monitors()?.iter().any(|m| m.rect == self.display),
                "display layout changed; restart with the correct monitor"
            );
            self.next_topology_check = now + Duration::from_secs(1);
        }
        self.capture.jpeg_if_changed()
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
    });
    let server = BoundSessionServer::bind(
        SessionServerOptions::new(
            options.listen,
            monitor.rect,
            Duration::from_secs(1) / u32::from(options.fps),
        ),
        backend,
    )?;
    println!("Copy this pairing link to the iPad app:");
    println!("{}", server.pairing_link());
    server.serve().await
}
