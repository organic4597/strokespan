use std::cell::Cell;
use std::ffi::c_void;
use std::io;
use std::mem::size_of;
use std::ptr::{null, null_mut};
use std::time::{Duration, Instant};

use crate::protocol::{ClickButton, DisplayRect, PenPhase, PixelPen};
use anyhow::{Context, Result, ensure};

use super::Monitor;
use super::dxgi::{DxgiCapture, DxgiFrame};
use jpeg_encoder::{ColorType, Encoder, SamplingFactor};
use windows_sys::Win32::Foundation::{CloseHandle, LPARAM, POINT, RECT};
use windows_sys::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BitBlt, CAPTUREBLT, COLORONCOLOR, CreateCompatibleDC,
    CreateDIBSection, DIB_RGB_COLORS, DeleteDC, DeleteObject, EnumDisplayMonitors, GdiFlush, GetDC,
    GetMonitorInfoW, HALFTONE, HBITMAP, HDC, HGDIOBJ, HMONITOR, MONITORINFO, ReleaseDC, SRCCOPY,
    SelectObject, SetBrushOrgEx, SetStretchBltMode, StretchBlt,
};
use windows_sys::Win32::System::Threading::{
    OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
};
use windows_sys::Win32::UI::Controls::{
    CreateSyntheticPointerDevice, DestroySyntheticPointerDevice, HSYNTHETICPOINTERDEVICE,
    POINTER_FEEDBACK_NONE, POINTER_TYPE_INFO, POINTER_TYPE_INFO_0,
};
use windows_sys::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    INPUT, INPUT_0, INPUT_MOUSE, MOUSEEVENTF_ABSOLUTE, MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP,
    MOUSEEVENTF_MOVE, MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP, MOUSEEVENTF_VIRTUALDESK,
    MOUSEEVENTF_WHEEL, MOUSEINPUT, SendInput,
};
use windows_sys::Win32::UI::Input::Pointer::{
    InjectSyntheticPointerInput, POINTER_CHANGE_FIRSTBUTTON_DOWN, POINTER_CHANGE_FIRSTBUTTON_UP,
    POINTER_FLAG_DOWN, POINTER_FLAG_FIRSTBUTTON, POINTER_FLAG_INCONTACT, POINTER_FLAG_INRANGE,
    POINTER_FLAG_UP, POINTER_FLAG_UPDATE, POINTER_INFO, POINTER_PEN_INFO,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    GetForegroundWindow, GetSystemMetrics, GetWindowThreadProcessId, MONITORINFOF_PRIMARY,
    PEN_MASK_PRESSURE, PEN_MASK_TILT_X, PEN_MASK_TILT_Y, PT_PEN, SM_CXVIRTUALSCREEN,
    SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN,
};

pub fn initialize() -> Result<()> {
    check(unsafe { SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) })
        .context("set per-monitor DPI awareness")
}

pub fn monitors() -> Result<Vec<Monitor>> {
    unsafe extern "system" fn collect(
        monitor: HMONITOR,
        _: HDC,
        _: *mut RECT,
        context: LPARAM,
    ) -> i32 {
        // EnumDisplayMonitors calls this synchronously with the Vec from monitors().
        let list = unsafe { &mut *(context as *mut Vec<Monitor>) };
        let mut info = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if unsafe { GetMonitorInfoW(monitor, &mut info) } == 0 {
            return 0;
        }
        let rect = info.rcMonitor;
        if let Some(rect) = DisplayRect::new(rect.left, rect.top, rect.right, rect.bottom) {
            list.push(Monitor {
                rect,
                primary: info.dwFlags & MONITORINFOF_PRIMARY != 0,
            });
        }
        1
    }

    let mut list: Vec<Monitor> = Vec::new();
    check(unsafe {
        EnumDisplayMonitors(
            null_mut(),
            null(),
            Some(collect),
            &mut list as *mut Vec<Monitor> as LPARAM,
        )
    })
    .context("enumerate desktop monitors")?;
    list.sort_by_key(|monitor| (!monitor.primary, monitor.rect.origin()));
    Ok(list)
}

pub struct Capture {
    desktop: ScreenDc,
    surface: CaptureSurface,
    rect: DisplayRect,
    width: u16,
    height: u16,
    quality: u8,
    reduction: u8,
    /// `CAPTUREBLT` makes DWM redraw layered windows and the cursor on every
    /// capture, which shows up as a cursor blinking at the capture rate. It is
    /// opt-in for that reason; the iPad draws its own pointer anyway.
    layered: bool,
    halftone: bool,
    chroma_444: bool,
    dxgi: Option<DxgiCapture>,
    next_dxgi_retry: Instant,
    frame: Vec<u8>,
    previous: Vec<u8>,
    has_previous: bool,
    capture_time: Duration,
    encode_time: Duration,
}

impl Capture {
    pub fn reduce_quality(&mut self, by: u8) {
        self.reduction = by;
    }
    pub fn new(rect: DisplayRect, max_edge: u16, quality: u8) -> Result<Self> {
        let (width, height) = rect.size();
        let ratio = (f64::from(max_edge) / f64::from(width.max(height))).min(1.0);
        let width = (f64::from(width) * ratio).round().max(1.0) as u16;
        let height = (f64::from(height) * ratio).round().max(1.0) as u16;
        let desktop = ScreenDc(non_null(unsafe { GetDC(null_mut()) }).context("open desktop DC")?);
        let surface = CaptureSurface::new(desktop.0, width, height)?;
        let byte_len = usize::from(width) * usize::from(height) * 4;
        Ok(Self {
            desktop,
            surface,
            rect,
            width,
            height,
            quality,
            reduction: 0,
            layered: false,
            halftone: true,
            chroma_444: quality >= 85,
            dxgi: DxgiCapture::new(rect).ok(),
            next_dxgi_retry: Instant::now() + Duration::from_secs(2),
            frame: vec![0; byte_len],
            previous: vec![0; byte_len],
            has_previous: false,
            capture_time: Duration::ZERO,
            encode_time: Duration::ZERO,
        })
    }

    /// Includes layered windows and the system cursor in the stream.
    ///
    /// Use when an app paints on a layered window; expect the cursor to blink
    /// at the capture rate while it is enabled.
    pub fn with_layered(mut self, layered: bool) -> Self {
        self.layered = layered;
        self
    }

    pub fn with_quality_options(mut self, halftone: bool, chroma_444: bool) -> Self {
        self.halftone = halftone;
        self.chroma_444 = chroma_444;
        let _ = unsafe {
            if halftone {
                let ok = SetStretchBltMode(self.surface.dc.0, HALFTONE) != 0;
                if ok {
                    SetBrushOrgEx(self.surface.dc.0, 0, 0, null_mut());
                }
                ok
            } else {
                SetStretchBltMode(self.surface.dc.0, COLORONCOLOR) != 0
            }
        };
        self
    }

    /// Captures raw top-down BGRA pixels into `reuse` when the display changed,
    /// allowing `session::ParallelEncoderPool` to JPEG-encode across 4 worker threads.
    pub fn raw_if_changed(
        &mut self,
        reuse: &mut Vec<u8>,
    ) -> Result<Option<crate::session::RawFrame>> {
        let start = Instant::now();
        if !self.layered {
            if self.dxgi.is_none() && start >= self.next_dxgi_retry {
                self.dxgi = DxgiCapture::new(self.rect).ok();
                self.next_dxgi_retry = start + Duration::from_secs(2);
            }
            if let Some(dxgi) = self.dxgi.as_mut() {
                match dxgi.capture_into(reuse) {
                    Ok(DxgiFrame::Unchanged) => {
                        self.capture_time += start.elapsed();
                        return Ok(None);
                    }
                    Ok(DxgiFrame::Changed(w, h)) => {
                        self.has_previous = false;
                        self.capture_time += start.elapsed();
                        return Ok(Some(crate::session::RawFrame {
                            source: Some((w, h, self.halftone)),
                            pixels: std::mem::take(reuse),
                            width: self.width,
                            height: self.height,
                            quality: self.quality.saturating_sub(self.reduction).max(40),
                            chroma_444: self.chroma_444 && self.reduction == 0,
                        }));
                    }
                    Err(err) => {
                        eprintln!("DXGI capture lost ({err}); falling back to GDI");
                        self.dxgi = None;
                        self.next_dxgi_retry = start + Duration::from_secs(2);
                    }
                }
            }
        }
        let (left, top) = self.rect.origin();
        let (width, height) = self.rect.size();
        let rop = SRCCOPY | if self.layered { CAPTUREBLT } else { 0 };
        if i32::from(self.width) == width && i32::from(self.height) == height {
            check(unsafe {
                BitBlt(
                    self.surface.dc.0,
                    0,
                    0,
                    width,
                    height,
                    self.desktop.0,
                    left,
                    top,
                    rop,
                )
            })
            .context("capture desktop")?;
        } else {
            check(unsafe {
                StretchBlt(
                    self.surface.dc.0,
                    0,
                    0,
                    i32::from(self.width),
                    i32::from(self.height),
                    self.desktop.0,
                    left,
                    top,
                    width,
                    height,
                    rop,
                )
            })
            .context("capture desktop")?;
        }
        check(unsafe { GdiFlush() }).context("flush captured pixels")?;

        let byte_len = usize::from(self.width) * usize::from(self.height) * 4;
        let pixels =
            unsafe { std::slice::from_raw_parts(self.surface.bits.cast::<u8>(), byte_len) };
        if self.has_previous && self.previous == pixels {
            self.capture_time += start.elapsed();
            return Ok(None);
        }
        self.previous.copy_from_slice(pixels);
        self.has_previous = true;
        reuse.resize(byte_len, 0);
        reuse.copy_from_slice(pixels);
        self.capture_time += start.elapsed();
        Ok(Some(crate::session::RawFrame {
            source: None,
            pixels: std::mem::take(reuse),
            width: self.width,
            height: self.height,
            quality: self.quality.saturating_sub(self.reduction).max(40),
            chroma_444: self.chroma_444 && self.reduction == 0,
        }))
    }

    /// Captures the display and encodes it only when the pixels changed.
    pub fn jpeg_if_changed(&mut self) -> Result<Option<Vec<u8>>> {
        let start = Instant::now();
        let (left, top) = self.rect.origin();
        let (width, height) = self.rect.size();
        let rop = SRCCOPY | if self.layered { CAPTUREBLT } else { 0 };
        if i32::from(self.width) == width && i32::from(self.height) == height {
            check(unsafe {
                BitBlt(
                    self.surface.dc.0,
                    0,
                    0,
                    width,
                    height,
                    self.desktop.0,
                    left,
                    top,
                    rop,
                )
            })
            .context("capture desktop")?;
        } else {
            check(unsafe {
                StretchBlt(
                    self.surface.dc.0,
                    0,
                    0,
                    i32::from(self.width),
                    i32::from(self.height),
                    self.desktop.0,
                    left,
                    top,
                    width,
                    height,
                    rop,
                )
            })
            .context("capture desktop")?;
        }
        check(unsafe { GdiFlush() }).context("flush captured pixels")?;

        let byte_len = usize::from(self.width) * usize::from(self.height) * 4;
        // The selected top-down DIB owns exactly width * height BGRA pixels.
        let pixels =
            unsafe { std::slice::from_raw_parts(self.surface.bits.cast::<u8>(), byte_len) };
        if self.has_previous && self.previous == pixels {
            self.capture_time += start.elapsed();
            return Ok(None);
        }
        self.frame.copy_from_slice(pixels);
        self.capture_time += start.elapsed();
        let encode = Instant::now();
        let mut jpeg = Vec::with_capacity(192 * 1024);
        let mut encoder = Encoder::new(
            &mut jpeg,
            self.quality.saturating_sub(self.reduction).max(40),
        );
        encoder.set_sampling_factor(if self.chroma_444 && self.reduction == 0 {
            SamplingFactor::F_1_1
        } else {
            SamplingFactor::F_2_2
        });
        encoder
            .encode(&self.frame, self.width, self.height, ColorType::Bgra)
            .context("encode captured desktop as JPEG")?;
        self.encode_time += encode.elapsed();
        std::mem::swap(&mut self.previous, &mut self.frame);
        self.has_previous = true;
        Ok(Some(jpeg))
    }
}

impl Drop for Capture {
    fn drop(&mut self) {
        eprintln!(
            "desktop closed capture_us={} encode_us={}",
            self.capture_time.as_micros(),
            self.encode_time.as_micros()
        );
    }
}

struct ScreenDc(HDC);

impl Drop for ScreenDc {
    fn drop(&mut self) {
        unsafe { ReleaseDC(null_mut(), self.0) };
    }
}

struct MemoryDc(HDC);

impl Drop for MemoryDc {
    fn drop(&mut self) {
        unsafe { DeleteDC(self.0) };
    }
}

struct Bitmap(HBITMAP);

impl Drop for Bitmap {
    fn drop(&mut self) {
        unsafe { DeleteObject(self.0) };
    }
}

struct CaptureSurface {
    dc: MemoryDc,
    _bitmap: Bitmap,
    previous_bitmap: HGDIOBJ,
    bits: *mut c_void,
}

impl CaptureSurface {
    fn new(desktop: HDC, width: u16, height: u16) -> Result<Self> {
        let dc = MemoryDc(non_null(unsafe { CreateCompatibleDC(desktop) })?);
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: i32::from(width),
                biHeight: -i32::from(height),
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits = null_mut();
        let bitmap = Bitmap(non_null(unsafe {
            CreateDIBSection(dc.0, &info, DIB_RGB_COLORS, &mut bits, null_mut(), 0)
        })?);
        let bits = non_null(bits)?;
        check(unsafe { SetStretchBltMode(dc.0, HALFTONE) })?;
        check(unsafe { SetBrushOrgEx(dc.0, 0, 0, null_mut()) })?;
        let previous_bitmap = non_null(unsafe { SelectObject(dc.0, bitmap.0) })?;
        Ok(Self {
            dc,
            _bitmap: bitmap,
            previous_bitmap,
            bits,
        })
    }
}

impl Drop for CaptureSurface {
    fn drop(&mut self) {
        unsafe { SelectObject(self.dc.0, self.previous_bitmap) };
    }
}

pub struct PenDevice {
    handle: HSYNTHETICPOINTERDEVICE,
    smart_as_pen: Cell<bool>,
}

impl PenDevice {
    pub fn new() -> Result<Self> {
        Ok(Self {
            handle: non_null(unsafe {
                CreateSyntheticPointerDevice(PT_PEN, 1, POINTER_FEEDBACK_NONE)
            })
            .context("create Windows pen device")?,
            smart_as_pen: Cell::new(false),
        })
    }

    pub fn inject(&self, pen: PixelPen) -> Result<()> {
        match pen.click {
            Some(ClickButton::Smart) => {
                let as_pen = if pen.phase == PenPhase::Down {
                    is_foreground_drawing_app()
                } else {
                    self.smart_as_pen.get()
                };
                if as_pen {
                    self.inject_pen(pen)?;
                } else {
                    click(pen.x, pen.y, ClickButton::Drag, pen.phase, 0)?;
                }
                self.smart_as_pen.set(as_pen && pen.phase != PenPhase::Up);
                Ok(())
            }
            Some(button) => click(pen.x, pen.y, button, pen.phase, pen.scroll_y),
            None => self.inject_pen(pen),
        }
    }

    fn inject_pen(&self, pen: PixelPen) -> Result<()> {
        let contact = POINTER_FLAG_INRANGE | POINTER_FLAG_INCONTACT | POINTER_FLAG_FIRSTBUTTON;
        let (flags, button) = match pen.phase {
            PenPhase::Down => (POINTER_FLAG_DOWN | contact, POINTER_CHANGE_FIRSTBUTTON_DOWN),
            PenPhase::Move => (POINTER_FLAG_UPDATE | contact, 0),
            PenPhase::Up => (POINTER_FLAG_UP, POINTER_CHANGE_FIRSTBUTTON_UP),
        };
        let (left, top) = unsafe {
            (
                GetSystemMetrics(SM_XVIRTUALSCREEN),
                GetSystemMetrics(SM_YVIRTUALSCREEN),
            )
        };
        let x = pen
            .x
            .checked_sub(left)
            .context("invalid virtual desktop X")?;
        let y = pen
            .y
            .checked_sub(top)
            .context("invalid virtual desktop Y")?;
        ensure!(
            x >= 0 && y >= 0,
            "monitor has been removed from the desktop"
        );
        let input = POINTER_TYPE_INFO {
            r#type: PT_PEN,
            Anonymous: POINTER_TYPE_INFO_0 {
                penInfo: POINTER_PEN_INFO {
                    pointerInfo: POINTER_INFO {
                        pointerType: PT_PEN,
                        pointerId: 1,
                        pointerFlags: flags,
                        ptPixelLocation: POINT { x, y },
                        ButtonChangeType: button,
                        ..Default::default()
                    },
                    penMask: PEN_MASK_PRESSURE | PEN_MASK_TILT_X | PEN_MASK_TILT_Y,
                    pressure: pen.pressure,
                    tiltX: pen.tilt_x,
                    tiltY: pen.tilt_y,
                    ..Default::default()
                },
            },
        };
        check(unsafe { InjectSyntheticPointerInput(self.handle, &input, 1) })
            .context("send pen input to Windows")
    }
}

impl Drop for PenDevice {
    fn drop(&mut self) {
        unsafe { DestroySyntheticPointerDevice(self.handle) };
    }
}

/// Presses and releases a mouse button at a pixel position of the virtual
/// desktop.
///
/// Absolute mouse coordinates are normalized to 0..=65535 across the whole
/// virtual desktop, so monitors with negative origins need
/// `MOUSEEVENTF_VIRTUALDESK` and the virtual-screen metrics.
fn is_foreground_drawing_app() -> bool {
    let hwnd = unsafe { GetForegroundWindow() };
    if hwnd.is_null() {
        return false;
    }
    let mut pid: u32 = 0;
    unsafe { GetWindowThreadProcessId(hwnd, &mut pid) };
    if pid == 0 {
        return false;
    }
    let process = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if process.is_null() {
        return false;
    }
    let mut buf = [0u16; 512];
    let mut len = buf.len() as u32;
    let ok = unsafe { QueryFullProcessImageNameW(process, 0, buf.as_mut_ptr(), &mut len) };
    unsafe { CloseHandle(process) };
    if ok == 0 || len == 0 {
        return false;
    }
    let full = String::from_utf16_lossy(&buf[..len as usize]);
    let exe = full
        .rsplit(['\\', '/'])
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    matches!(
        exe.as_str(),
        "photoshop.exe"
            | "krita.exe"
            | "clipstudiopaint.exe"
            | "sai.exe"
            | "sai2.exe"
            | "mspaint.exe"
            | "onenote.exe"
            | "onenoteim.exe"
            | "blender.exe"
            | "illustrator.exe"
            | "medibangpaintpro.exe"
            | "firealpaca.exe"
            | "rebelle.exe"
            | "affinityphoto.exe"
            | "affinityphoto2.exe"
            | "affinitydesigner.exe"
            | "affinitydesigner2.exe"
            | "drawboardpdf.exe"
            | "whiteboard.exe"
            | "sketchbook.exe"
            | "corelpainter.exe"
            | "gimp-2.10.exe"
            | "gimp-3.0.exe"
            | "inkscape.exe"
            | "opencanvas.exe"
            | "storyboardpro.exe"
            | "zbrush.exe"
    )
}

fn click(x: i32, y: i32, button: ClickButton, phase: PenPhase, scroll_y: i32) -> Result<()> {
    let (origin_x, origin_y) = unsafe {
        (
            GetSystemMetrics(SM_XVIRTUALSCREEN),
            GetSystemMetrics(SM_YVIRTUALSCREEN),
        )
    };
    let (width, height) = unsafe {
        (
            GetSystemMetrics(SM_CXVIRTUALSCREEN),
            GetSystemMetrics(SM_CYVIRTUALSCREEN),
        )
    };
    ensure!(
        width > 1 && height > 1,
        "virtual desktop has no usable size"
    );
    let relative_x = i64::from(x) - i64::from(origin_x);
    let relative_y = i64::from(y) - i64::from(origin_y);
    ensure!(
        relative_x >= 0 && relative_y >= 0,
        "monitor has been removed from the desktop"
    );
    let absolute_x = (relative_x * 65535 / i64::from(width - 1)) as i32;
    let absolute_y = (relative_y * 65535 / i64::from(height - 1)) as i32;

    let position = MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK;
    let sequence: &[u32] = match (button, phase) {
        (ClickButton::Left, _) => &[
            position,
            position | MOUSEEVENTF_LEFTDOWN,
            position | MOUSEEVENTF_LEFTUP,
        ],
        (ClickButton::Right, _) => &[
            position,
            position | MOUSEEVENTF_RIGHTDOWN,
            position | MOUSEEVENTF_RIGHTUP,
        ],
        (ClickButton::Drag | ClickButton::Smart, PenPhase::Down) => {
            &[position, position | MOUSEEVENTF_LEFTDOWN]
        }
        (ClickButton::Drag | ClickButton::Smart, PenPhase::Move) => &[position],
        (ClickButton::Drag | ClickButton::Smart, PenPhase::Up) => {
            &[position, position | MOUSEEVENTF_LEFTUP]
        }
        (ClickButton::Hover | ClickButton::Eraser, _) => return Ok(()),
        (ClickButton::Scroll, _) => &[position, MOUSEEVENTF_WHEEL],
    };
    send_sequence(sequence, |flags| {
        let is_wheel = flags & MOUSEEVENTF_WHEEL != 0;
        let wheel_data = if is_wheel { scroll_y as u32 } else { 0 };
        let input = INPUT {
            r#type: INPUT_MOUSE,
            Anonymous: INPUT_0 {
                mi: MOUSEINPUT {
                    dx: if is_wheel { 0 } else { absolute_x },
                    dy: if is_wheel { 0 } else { absolute_y },
                    mouseData: wheel_data,
                    dwFlags: flags,
                    time: 0,
                    dwExtraInfo: 0,
                },
            },
        };
        let sent = unsafe { SendInput(1, &input, size_of::<INPUT>() as i32) };
        ensure!(
            sent == 1,
            "inject mouse click: {}",
            io::Error::last_os_error()
        );
        Ok(())
    })
}

fn send_sequence(sequence: &[u32], mut send: impl FnMut(u32) -> Result<()>) -> Result<()> {
    for &flags in sequence {
        if let Err(error) = send(flags) {
            // Never replay the Down half of a partially delivered click.
            let up = flags & (MOUSEEVENTF_LEFTUP | MOUSEEVENTF_RIGHTUP);
            if up != 0 {
                return crate::session::retry_release(|| send(up));
            }
            return Err(error);
        }
    }
    Ok(())
}

fn check(value: i32) -> io::Result<()> {
    if value == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

fn non_null(pointer: *mut c_void) -> io::Result<*mut c_void> {
    if pointer.is_null() {
        return Err(io::Error::last_os_error());
    }
    Ok(pointer)
}

#[cfg(test)]
#[test]
fn failed_mouse_up_retries_only_the_button_release() {
    let mut sent = Vec::new();
    send_sequence(
        &[
            MOUSEEVENTF_MOVE,
            MOUSEEVENTF_LEFTDOWN,
            MOUSEEVENTF_LEFTUP | MOUSEEVENTF_MOVE,
        ],
        |flags| {
            sent.push(flags);
            anyhow::ensure!(sent.len() != 3, "interrupted");
            Ok(())
        },
    )
    .unwrap();
    assert_eq!(
        sent,
        [
            MOUSEEVENTF_MOVE,
            MOUSEEVENTF_LEFTDOWN,
            MOUSEEVENTF_LEFTUP | MOUSEEVENTF_MOVE,
            MOUSEEVENTF_LEFTUP
        ]
    );
}
