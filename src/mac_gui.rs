//! C ABI used by the SwiftUI app. Only control data crosses this boundary.
//! USB credentials, screen frames and input samples stay in the Rust process.
use std::ffi::{CString, c_char};
use std::net::{Ipv4Addr, SocketAddrV4};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use anyhow::{Result, ensure};
use serde_json::{Value, json};
use tokio::sync::oneshot;

mod account;

use crate::desktop::macos::{self, Capture, PenDevice};
use crate::protocol::{DisplayRect, PenPhase, PenSample, PixelPen};
use crate::session::{FrameSource, OverlaySink, PenSink, SessionBackend};
use crate::usb::{self, UsbProbe};
use crate::usb_auth::UsbAuthFailure;
use crate::usb_runtime::RunningUsbSession;
use crate::{identity, profile, usb_pairing_store, video};

#[repr(C)]
#[derive(Clone, Copy)]
struct Options {
    device: u64,
    display: u32,
    code: i32,
    fps: u32,
    edge: u16,
    quality: u8,
    input: bool,
    hardware: bool,
    account: bool,
}

impl Options {
    fn valid(self) -> bool {
        (-1..=999999).contains(&self.code)
            && (profile::MIN_FPS..=profile::MAX_FPS).contains(&self.fps)
            && (profile::MIN_MAX_DIM..=profile::MAX_MAX_DIM).contains(&u32::from(self.edge))
            && (profile::MIN_JPEG_QUALITY..=profile::MAX_JPEG_QUALITY).contains(&self.quality)
    }

    fn check(self) -> Result<DisplayRect, &'static str> {
        if !macos::screen_allowed() {
            return Err("screen");
        }
        if self.input && !macos::input_allowed() {
            return Err("input");
        }
        macos::display_rect(self.display).map_err(|_| "display")
    }
}

impl FrameSource for Capture {
    fn next_jpeg(&mut self) -> Result<Option<Vec<u8>>> {
        self.jpeg_if_changed()
    }
    fn reduce_quality(&mut self, by: u8) {
        Capture::reduce_quality(self, by)
    }
}

struct Input(Option<PenDevice>);
impl PenSink for Input {
    fn inject(&mut self, pen: PixelPen) -> Result<()> {
        if let Some(device) = &self.0 {
            device.inject(pen)?;
        }
        Ok(())
    }
}

type OverlayBegin = unsafe extern "C" fn(u32);
type OverlayStroke = unsafe extern "C" fn(f64, f64, i32, f64, u32, f64, f64);
type OverlayVoid = unsafe extern "C" fn();

#[derive(Clone, Copy)]
struct OverlayCallbacks {
    begin: Option<OverlayBegin>,
    stroke: Option<OverlayStroke>,
    clear: Option<OverlayVoid>,
    hide: Option<OverlayVoid>,
    end: Option<OverlayVoid>,
}

static OVERLAY_CALLBACKS: Mutex<OverlayCallbacks> = Mutex::new(OverlayCallbacks {
    begin: None,
    stroke: None,
    clear: None,
    hide: None,
    end: None,
});

fn overlay_callbacks() -> OverlayCallbacks {
    *OVERLAY_CALLBACKS.lock().unwrap_or_else(|e| e.into_inner())
}

#[unsafe(no_mangle)]
unsafe extern "C" fn ss_configure_overlay(
    begin: OverlayBegin,
    stroke: OverlayStroke,
    clear: OverlayVoid,
    hide: OverlayVoid,
    end: OverlayVoid,
) {
    *OVERLAY_CALLBACKS.lock().unwrap_or_else(|e| e.into_inner()) = OverlayCallbacks {
        begin: Some(begin),
        stroke: Some(stroke),
        clear: Some(clear),
        hide: Some(hide),
        end: Some(end),
    };
}

struct MacOverlay;

impl OverlaySink for MacOverlay {
    fn stroke(&mut self, sample: PenSample) -> Result<()> {
        let phase = match sample.phase {
            PenPhase::Down => 0,
            PenPhase::Move => 1,
            PenPhase::Up => 2,
        };
        let (color, width, opacity) = match sample.style {
            Some(style) => (
                style.color & 0x00ff_ffff,
                style.width,
                style.opacity.clamp(0.0, 1.0),
            ),
            None => (0x00_78_ff, 0.0, 1.0),
        };
        if let Some(stroke) = overlay_callbacks().stroke {
            // SAFETY: The Swift app installs callbacks before starting a host.
            unsafe {
                stroke(
                    sample.x,
                    sample.y,
                    phase,
                    sample.pressure,
                    color,
                    width,
                    opacity,
                )
            };
        }
        Ok(())
    }

    fn clear(&mut self) -> Result<()> {
        if let Some(clear) = overlay_callbacks().clear {
            unsafe { clear() };
        }
        Ok(())
    }

    fn hide(&mut self) -> Result<()> {
        if let Some(hide) = overlay_callbacks().hide {
            unsafe { hide() };
        }
        Ok(())
    }
}

impl Drop for MacOverlay {
    fn drop(&mut self) {
        if let Some(end) = overlay_callbacks().end {
            unsafe { end() };
        }
    }
}

impl SessionBackend for Options {
    fn with_edge_limit(&self, edge: u16) -> Option<Arc<dyn SessionBackend>> {
        let mut capped = *self;
        capped.edge = self.edge.min(edge);
        Some(Arc::new(capped))
    }
    fn open_video(
        &self,
        rect: DisplayRect,
        codec: video::Codec,
        interval: Duration,
    ) -> Result<Box<dyn video::Encoder>> {
        ensure!(self.hardware, "JPEG selected");
        ensure!(self.check() == Ok(rect), "display changed");
        video::open_selected(self.display, rect, self.edge, codec, interval)
    }

    fn open_capture(&self, rect: DisplayRect) -> Result<Box<dyn FrameSource>> {
        ensure!(self.check() == Ok(rect), "display changed");
        Ok(Box::new(Capture::for_display(
            self.display,
            self.edge,
            self.quality,
        )))
    }

    fn open_pen(&self) -> Result<Box<dyn PenSink>> {
        Ok(Box::new(Input(
            self.input.then(PenDevice::new).transpose()?,
        )))
    }

    fn open_overlay(&self, rect: DisplayRect) -> Result<Box<dyn OverlaySink>> {
        ensure!(self.check() == Ok(rect), "display changed");
        if let Some(begin) = overlay_callbacks().begin {
            unsafe { begin(self.display) };
        }
        Ok(Box::new(MacOverlay))
    }

    fn video_started(&self, format: &'static str) {
        let mut state = lock();
        if state.cancel.is_some() {
            state.format = Some(format);
        }
    }
}

#[derive(Default)]
struct State {
    link: Option<String>,
    approval: Option<String>,
    account_phase: Option<&'static str>,
    active: bool,
    cancel: Option<oneshot::Sender<()>>,
    format: Option<&'static str>,
    error: Option<&'static str>,
}
static STATE: Mutex<State> = Mutex::new(State {
    link: None,
    approval: None,
    account_phase: None,
    active: false,
    cancel: None,
    format: None,
    error: None,
});

fn lock() -> MutexGuard<'static, State> {
    STATE.lock().unwrap_or_else(|e| e.into_inner())
}

fn string(value: Value) -> *mut c_char {
    CString::new(value.to_string())
        .expect("JSON escapes NUL")
        .into_raw()
}

#[unsafe(no_mangle)]
unsafe extern "C" fn ss_free_string(value: *mut c_char) {
    if !value.is_null() {
        // SAFETY: Bridge.h requires returning each Rust-owned string exactly once.
        drop(unsafe { CString::from_raw(value) });
    }
}

fn runtime() -> std::io::Result<tokio::runtime::Runtime> {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
}

fn scan() -> Value {
    let Ok(rt) = runtime() else {
        return json!({"error":"runtime"});
    };
    match rt.block_on(usb::probe_devices()) {
        Ok(UsbProbe::Ready(devices)) => {
            let items: Vec<_> = devices
                .into_iter()
                .filter(|d| !d.serial.is_empty())
                .map(|d| {
                    let suffix = d
                        .serial
                        .chars()
                        .skip(d.serial.chars().count().saturating_sub(4))
                        .collect::<String>();
                    json!({"id": d.device_id, "suffix": suffix})
                })
                .collect();
            json!({"devices": items})
        }
        Ok(UsbProbe::ServiceUnavailable) => json!({"error":"service"}),
        Err(_) => json!({"error":"probe"}),
    }
}

#[unsafe(no_mangle)]
extern "C" fn ss_usb_probe() -> *mut c_char {
    string(std::panic::catch_unwind(scan).unwrap_or_else(|_| json!({"error":"runtime"})))
}

#[unsafe(no_mangle)]
extern "C" fn ss_host_status() -> *mut c_char {
    let state = lock();
    string(
        json!({"approval":state.approval,"accountPhase":state.account_phase,"lanReady":state.link.is_some(),"active": state.active, "format": state.format, "error": state.error}),
    )
}

#[unsafe(no_mangle)]
extern "C" fn ss_host_stop() {
    if let Some(cancel) = lock().cancel.take() {
        let _ = cancel.send(());
    }
}

#[unsafe(no_mangle)]
extern "C" fn ss_host_start(options: Options, address: u32, port: u16) -> bool {
    let lan = (port != 0).then(|| SocketAddrV4::new(Ipv4Addr::from(address), port));
    let mut state = lock();
    if state.active || !options.valid() {
        return false;
    }
    let (tx, rx) = oneshot::channel();
    *state = State {
        active: true,
        cancel: Some(tx),
        ..State::default()
    };
    let worker = std::thread::Builder::new()
        .name("strokespan-host".into())
        .spawn(move || {
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                runtime()
                    .map_err(|_| "runtime")?
                    .block_on(run(options, lan, rx))
            }))
            .unwrap_or(Err("runtime"));
            let mut state = lock();
            let error = if state.cancel.is_some() {
                result.err()
            } else {
                None
            };
            *state = State {
                error,
                ..State::default()
            };
        });
    if worker.is_err() {
        *state = State::default();
        return false;
    }
    true
}

fn auth_error(error: anyhow::Error) -> &'static str {
    match error.downcast_ref::<UsbAuthFailure>() {
        Some(UsbAuthFailure::InvalidCode) => "invalid",
        Some(UsbAuthFailure::CodeExpired) => "expired",
        Some(UsbAuthFailure::Locked) => "locked",
        Some(UsbAuthFailure::UnknownPairing) => "unknown",
        Some(UsbAuthFailure::HostStorageFailed(_)) => "storage",
        Some(UsbAuthFailure::PeerStorageFailed) => "peerStorage",
        Some(UsbAuthFailure::Protocol(_)) => "protocol",
        None => "listen",
    }
}

async fn connect(options: Options, rect: DisplayRect) -> Result<RunningUsbSession, &'static str> {
    let UsbProbe::Ready(devices) = usb::probe_devices().await.map_err(|_| "probe")? else {
        return Err("service");
    };
    let device = devices
        .into_iter()
        .find(|d| d.device_id == options.device && !d.serial.is_empty())
        .ok_or("device")?;
    let dir = identity::default_dir().map_err(|_| "storage")?;
    let saved = usb_pairing_store::load(&dir).map_err(|_| "storage")?;
    let interval = Duration::from_secs(1) / options.fps;
    // Never retain the code on the media backend.
    let backend = Arc::new(Options {
        code: -1,
        ..options
    });
    if options.code == -1 {
        let cred = saved
            .iter()
            .find(|p| p.device_hint == device.serial)
            .ok_or("unknown")?;
        RunningUsbSession::start_resume_v2(
            device.device_id,
            device.serial,
            cred,
            backend,
            rect,
            interval,
        )
        .await
        .map_err(auth_error)
    } else {
        let code = format!("{:06}", options.code);
        RunningUsbSession::start_pair_v2(
            device.device_id,
            device.serial,
            code,
            &dir,
            backend,
            rect,
            interval,
        )
        .await
        .map(|(session, _)| session)
        .map_err(auth_error)
    }
}

#[unsafe(no_mangle)]
extern "C" fn ss_lan_link() -> *mut c_char {
    let state = lock();
    match &state.link {
        Some(link) if state.cancel.is_some() => string(json!(link)),
        _ => std::ptr::null_mut(),
    }
}

async fn run_lan(
    options: Options,
    rect: DisplayRect,
    address: SocketAddrV4,
    mut cancel: oneshot::Receiver<()>,
) -> Result<(), &'static str> {
    use crate::session::{BoundSessionServer, SessionServerOptions};
    let settings = SessionServerOptions::new(address, rect, Duration::from_secs(1) / options.fps);
    let server = BoundSessionServer::bind(settings, Arc::new(options)).map_err(|_| "bind")?;
    let mut connected = server.connected_rx();
    let control = server.control.clone();
    let handle = server.handle();
    lock().link = Some(server.pairing_link());
    let mut task = tokio::spawn(server.serve());
    let mut guard = tokio::time::interval(Duration::from_millis(500));
    let reason = loop {
        tokio::select! {
            _ = &mut cancel => break Ok(()),
            _ = &mut task => {
                control.stop().await;
                return Err("bind");
            }
            result = connected.changed() => {
                if result.is_err() { break Err("bind") }
                if !*connected.borrow_and_update() { lock().format = None; }
            }
            _ = guard.tick() => match options.check() {
                Err(error) => break Err(error),
                Ok(current) if current != rect => break Err("display"),
                _ => {}
            }
        }
    };
    lock().link = None;
    handle.graceful_shutdown(Some(Duration::from_secs(2)));
    control.stop().await;
    let _ = task.await;
    reason
}

async fn run(
    options: Options,
    lan: Option<SocketAddrV4>,
    mut cancel: oneshot::Receiver<()>,
) -> Result<(), &'static str> {
    let rect = options.check()?;
    if let Some(address) = lan {
        if options.account {
            return account::run(options, rect, address, cancel).await;
        }
        return run_lan(options, rect, address, cancel).await;
    }
    let session = tokio::select! {
        biased;
        _ = &mut cancel => return Ok(()),
        result = connect(options, rect) => result?,
    };
    let (stop, stopped) = oneshot::channel();
    let running = session.wait_or_stop(stopped);
    tokio::pin!(running);
    let mut guard = tokio::time::interval(Duration::from_millis(500));
    let reason = loop {
        tokio::select! {
            _ = &mut cancel => break Ok(()),
            result = &mut running => {
                return result.map_err(|_| if lock().format.is_none() { "capture" } else { "disconnected" });
            }
            _ = guard.tick() => match options.check() {
                Err(error) => break Err(error),
                Ok(current) if current != rect => break Err("display"),
                _ => {}
            }
        }
    };
    let _ = stop.send(());
    let _ = running.await;
    reason
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gui_settings_reject_out_of_range_values() {
        let opt = Options {
            device: 1,
            display: 1,
            code: -1,
            fps: 60,
            edge: 1600,
            quality: 78,
            input: false,
            hardware: true,
            account: false,
        };
        assert!(opt.valid());
        assert!(Options { code: 0, ..opt }.valid());
        for invalid in [
            Options { code: -2, ..opt },
            Options { fps: 0, ..opt },
            Options { quality: 96, ..opt },
            Options { edge: 4096, ..opt },
        ] {
            assert!(!invalid.valid());
        }
    }
}
