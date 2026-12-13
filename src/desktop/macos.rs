//! macOS backend: Quartz display capture and `CGEvent` input injection.
//!
//! Two system permissions are required and can only be granted by the user in
//! System Settings: Screen Recording (or the capture is an empty image) and
//! Accessibility (or posted events are dropped). Both are checked on startup so
//! a misconfigured run fails with a sentence instead of a black screen.

use std::ffi::c_void;
use std::ptr::{NonNull, null_mut};

use anyhow::{Context, Result, ensure};
use jpeg_encoder::{ColorType, Encoder};

use super::Monitor;
use crate::protocol::{ClickButton, DisplayRect, PenPhase, PixelPen};

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct CGPoint {
    x: f64,
    y: f64,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct CGSize {
    width: f64,
    height: f64,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct CGRect {
    origin: CGPoint,
    size: CGSize,
}

const BITMAP_RGBA: u32 = 1 | (4 << 12); // premultiplied last, 32-bit big-endian words
const INTERPOLATION_HIGH: u32 = 3;
const HID_EVENT_TAP: u32 = 0;
const MOUSE_EVENT_PRESSURE: u32 = 2;
const LEFT_BUTTON: u32 = 0;
const RIGHT_BUTTON: u32 = 1;
const LEFT_DOWN: u32 = 1;
const LEFT_UP: u32 = 2;
const RIGHT_DOWN: u32 = 3;
const RIGHT_UP: u32 = 4;
const MOUSE_MOVED: u32 = 5;
const LEFT_DRAGGED: u32 = 6;

type CGDirectDisplayID = u32;
type CGImageRef = *mut c_void;
type CGEventRef = *mut c_void;
type CGContextRef = *mut c_void;
type CGColorSpaceRef = *mut c_void;

#[link(name = "ApplicationServices", kind = "framework")]
unsafe extern "C" {
    fn AXIsProcessTrusted() -> u8;
}

#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    fn CGGetActiveDisplayList(
        max_displays: u32,
        displays: *mut CGDirectDisplayID,
        count: *mut u32,
    ) -> i32;
    fn CGDisplayBounds(display: CGDirectDisplayID) -> CGRect;
    fn CGDisplayIsMain(display: CGDirectDisplayID) -> i32;
    fn CGDisplayCreateImage(display: CGDirectDisplayID) -> CGImageRef;
    fn CGImageGetWidth(image: CGImageRef) -> usize;
    fn CGImageGetHeight(image: CGImageRef) -> usize;
    fn CGColorSpaceCreateDeviceRGB() -> CGColorSpaceRef;
    fn CGColorSpaceRelease(space: CGColorSpaceRef);
    fn CGBitmapContextCreate(
        data: *mut c_void,
        width: usize,
        height: usize,
        bits_per_component: usize,
        bytes_per_row: usize,
        space: CGColorSpaceRef,
        bitmap_info: u32,
    ) -> CGContextRef;
    fn CGContextSetInterpolationQuality(context: CGContextRef, quality: u32);
    fn CGContextDrawImage(context: CGContextRef, rect: CGRect, image: CGImageRef);
    fn CGContextRelease(context: CGContextRef);
    fn CGEventCreateScrollWheelEvent(
        source: *mut c_void,
        units: u32,
        wheel_count: u32,
        wheel1: i32,
    ) -> *mut c_void;
    fn CGEventCreateMouseEvent(
        source: *mut c_void,
        mouse_type: u32,
        position: CGPoint,
        button: u32,
    ) -> CGEventRef;
    fn CGEventSetDoubleValueField(event: CGEventRef, field: u32, value: f64);
    fn CGEventPost(tap: u32, event: CGEventRef);
    fn CGPreflightPostEventAccess() -> u8;
    fn CGPreflightScreenCaptureAccess() -> u8;
}

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFRelease(value: *mut c_void);
}

pub(crate) fn screen_allowed() -> bool {
    unsafe { CGPreflightScreenCaptureAccess() != 0 }
}

pub(crate) fn input_allowed() -> bool {
    unsafe { AXIsProcessTrusted() != 0 || CGPreflightPostEventAccess() != 0 }
}

pub(crate) fn display_rect(id: u32) -> Result<DisplayRect> {
    active_displays()?
        .into_iter()
        .find(|d| d.0 == id)
        .map(|d| d.1)
        .context("selected display is no longer active")
}

pub fn initialize() -> Result<()> {
    if !input_allowed() {
        eprintln!(
            "warning: this app cannot post input yet. Allow it under \
             System Settings > Privacy & Security > Accessibility."
        );
    }
    if !screen_allowed() {
        eprintln!(
            "warning: this app cannot read the screen yet. Allow it under \
             System Settings > Privacy & Security > Screen Recording."
        );
    }
    Ok(())
}

/// Every active display, with its virtual desktop rectangle.
fn active_displays() -> Result<Vec<(CGDirectDisplayID, DisplayRect, bool)>> {
    let mut count = 0u32;
    let status = unsafe { CGGetActiveDisplayList(0, null_mut(), &mut count) };
    ensure!(status == 0, "enumerate displays (CGError {status})");
    ensure!(count > 0, "this Mac reports no active display");

    let mut ids = vec![0u32; count as usize];
    let status = unsafe { CGGetActiveDisplayList(count, ids.as_mut_ptr(), &mut count) };
    ensure!(status == 0, "enumerate displays (CGError {status})");

    let mut displays = Vec::with_capacity(count as usize);
    for id in ids.into_iter().take(count as usize) {
        let bounds = unsafe { CGDisplayBounds(id) };
        let rect = DisplayRect::new(
            bounds.origin.x.round() as i32,
            bounds.origin.y.round() as i32,
            (bounds.origin.x + bounds.size.width).round() as i32,
            (bounds.origin.y + bounds.size.height).round() as i32,
        )
        .with_context(|| format!("display {id} reports an empty rectangle"))?;
        let primary = unsafe { CGDisplayIsMain(id) } != 0;
        displays.push((id, rect, primary));
    }
    Ok(displays)
}

pub fn monitors() -> Result<Vec<Monitor>> {
    let mut monitors: Vec<Monitor> = active_displays()?
        .into_iter()
        .map(|(_, rect, primary)| Monitor { rect, primary })
        .collect();
    monitors.sort_by_key(|monitor| (!monitor.primary, monitor.rect.origin()));
    Ok(monitors)
}

pub struct Capture {
    display: CGDirectDisplayID,
    max_edge: u16,
    quality: u8,
    reduction: u8,
    frame: Vec<u8>,
    previous: Vec<u8>,
    has_previous: bool,
}

impl Capture {
    pub fn reduce_quality(&mut self, by: u8) {
        self.reduction = by;
    }
    pub fn new(rect: DisplayRect, max_edge: u16, quality: u8) -> Result<Self> {
        let display = active_displays()?
            .into_iter()
            .find(|(_, candidate, _)| *candidate == rect)
            .map(|(id, _, _)| id)
            .context("display not found; it may have been disconnected")?;
        Ok(Self::for_display(display, max_edge, quality))
    }

    pub(crate) fn for_display(display: u32, max_edge: u16, quality: u8) -> Self {
        Self {
            display,
            max_edge,
            quality,
            reduction: 0,
            frame: Vec::new(),
            previous: Vec::new(),
            has_previous: false,
        }
    }

    /// Present so the host can build a capture without platform branches.
    /// Quartz capture always includes everything the display shows.
    pub fn with_layered(self, _layered: bool) -> Self {
        self
    }

    pub fn with_quality_options(self, _halftone: bool, _chroma_444: bool) -> Self {
        self
    }

    /// Captures the display and encodes it only when the pixels changed.
    pub fn jpeg_if_changed(&mut self) -> Result<Option<Vec<u8>>> {
        let image = NonNull::new(unsafe { CGDisplayCreateImage(self.display) })
            .context("capture display; check Screen Recording permission")?;
        let (source_width, source_height) = unsafe {
            (
                CGImageGetWidth(image.as_ptr()),
                CGImageGetHeight(image.as_ptr()),
            )
        };
        ensure!(
            source_width > 0 && source_height > 0,
            "display returned an empty image"
        );

        let ratio = (f64::from(self.max_edge) / source_width.max(source_height) as f64).min(1.0);
        let width = (source_width as f64 * ratio).round().max(1.0) as usize;
        let height = (source_height as f64 * ratio).round().max(1.0) as usize;

        // Drawing into a known RGBA context both scales the image and removes
        // any dependence on the pixel layout the system chose to hand back.
        self.frame.resize(width * height * 4, 0);
        let space = unsafe { CGColorSpaceCreateDeviceRGB() };
        ensure!(!space.is_null(), "create a colour space");
        let context = unsafe {
            CGBitmapContextCreate(
                self.frame.as_mut_ptr().cast(),
                width,
                height,
                8,
                width * 4,
                space,
                BITMAP_RGBA,
            )
        };
        if context.is_null() {
            unsafe { CGColorSpaceRelease(space) };
            anyhow::bail!("create a bitmap context for the captured display");
        }
        unsafe {
            CGContextSetInterpolationQuality(context, INTERPOLATION_HIGH);
            CGContextDrawImage(
                context,
                CGRect {
                    origin: CGPoint::default(),
                    size: CGSize {
                        width: width as f64,
                        height: height as f64,
                    },
                },
                image.as_ptr(),
            );
            CGContextRelease(context);
            CGColorSpaceRelease(space);
            CFRelease(image.as_ptr());
        }

        if self.has_previous && self.previous == self.frame {
            return Ok(None);
        }
        let mut jpeg = Vec::new();
        Encoder::new(
            &mut jpeg,
            self.quality.saturating_sub(self.reduction).max(40),
        )
        .encode(&self.frame, width as u16, height as u16, ColorType::Rgba)
        .context("encode captured display as JPEG")?;
        std::mem::swap(&mut self.previous, &mut self.frame);
        self.has_previous = true;
        Ok(Some(jpeg))
    }
}

/// Posts a mouse event at virtual desktop coordinates.
///
/// `pressure` is only meaningful for contact events; macOS accepts it as a
/// fraction of full pressure.
fn post(kind: u32, button: u32, point: (i32, i32), pressure: Option<f64>) -> Result<()> {
    let position = CGPoint {
        x: f64::from(point.0),
        y: f64::from(point.1),
    };
    let event =
        NonNull::new(unsafe { CGEventCreateMouseEvent(null_mut(), kind, position, button) })
            .context("create a mouse event")?;
    if let Some(pressure) = pressure {
        unsafe {
            CGEventSetDoubleValueField(
                event.as_ptr(),
                MOUSE_EVENT_PRESSURE,
                pressure.clamp(0.0, 1.0),
            );
        }
    }
    unsafe {
        CGEventPost(HID_EVENT_TAP, event.as_ptr());
        CFRelease(event.as_ptr());
    }
    Ok(())
}

pub struct PenDevice;

impl PenDevice {
    pub fn new() -> Result<Self> {
        Ok(Self)
    }

    pub fn inject(&self, pen: PixelPen) -> Result<()> {
        let point = (pen.x, pen.y);
        if let Some(button) = pen.click {
            match button {
                ClickButton::Left => {
                    post(MOUSE_MOVED, LEFT_BUTTON, point, None)?;
                    post(LEFT_DOWN, LEFT_BUTTON, point, None)?;
                    return post(LEFT_UP, LEFT_BUTTON, point, None);
                }
                ClickButton::Right => {
                    post(MOUSE_MOVED, LEFT_BUTTON, point, None)?;
                    post(RIGHT_DOWN, RIGHT_BUTTON, point, None)?;
                    return post(RIGHT_UP, RIGHT_BUTTON, point, None);
                }
                ClickButton::Drag => match pen.phase {
                    PenPhase::Down => {
                        post(MOUSE_MOVED, LEFT_BUTTON, point, None)?;
                        return post(LEFT_DOWN, LEFT_BUTTON, point, None);
                    }
                    PenPhase::Move => return post(LEFT_DRAGGED, LEFT_BUTTON, point, None),
                    PenPhase::Up => return post(LEFT_UP, LEFT_BUTTON, point, None),
                },
                ClickButton::Hover | ClickButton::Eraser => return Ok(()),
                ClickButton::Smart => {
                    // Fall through to standard CGEvent pressure-capable mouse/pen injection.
                }
                ClickButton::Scroll => {
                    post(MOUSE_MOVED, LEFT_BUTTON, point, None)?;
                    // kCGScrollEventUnitPixel = 0
                    let event = unsafe {
                        CGEventCreateScrollWheelEvent(null_mut(), 0, 1, pen.scroll_y / 3)
                    };
                    ensure!(!event.is_null(), "create macOS scroll wheel event");
                    unsafe {
                        CGEventPost(0, event);
                        CFRelease(event);
                    }
                    return Ok(());
                }
            }
        }

        let pressure = f64::from(pen.pressure) / 1024.0;
        match pen.phase {
            PenPhase::Down => post(LEFT_DOWN, LEFT_BUTTON, point, Some(pressure)),
            PenPhase::Move => post(LEFT_DRAGGED, LEFT_BUTTON, point, Some(pressure)),
            PenPhase::Up => post(LEFT_UP, LEFT_BUTTON, point, Some(0.0)),
        }
    }
}
