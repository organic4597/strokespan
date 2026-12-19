use super::{Bytes, Codec, Encoder, packet, settings};
use crate::protocol::DisplayRect;
use anyhow::{Result, ensure};
use std::{
    ffi::c_void,
    ptr::NonNull,
    time::{Duration, Instant},
};

unsafe extern "C" {
    fn ss_open(
        #[cfg(target_os = "macos")] screen: u32,
        x: i32,
        y: i32,
        w: u32,
        h: u32,
        fps: u32,
        bitrate: u32,
        hevc: i32,
    ) -> *mut c_void;
    fn ss_next(ctx: *mut c_void, force: i32, data: *mut *const u8) -> i32;
    #[cfg(windows)]
    fn ss_release_output(ctx: *mut c_void);
    fn ss_set_bitrate(ctx: *mut c_void, bitrate: u32) -> i32;
    fn ss_close(ctx: *mut c_void);
}
struct Native {
    ctx: NonNull<c_void>,
    base_bitrate: u32,
    reduction: u8,
}
impl Drop for Native {
    fn drop(&mut self) {
        unsafe { ss_close(self.ctx.as_ptr()) };
    }
}
#[cfg(windows)]
struct OutputLock<'a>(&'a mut Native);
#[cfg(windows)]
impl Drop for OutputLock<'_> {
    fn drop(&mut self) {
        unsafe { ss_release_output(self.0.ctx.as_ptr()) };
    }
}

impl Native {
    fn with_output<T>(
        &mut self,
        force: bool,
        consume: impl FnOnce(&[u8]) -> Result<T>,
    ) -> Result<Option<T>> {
        let mut ptr = std::ptr::null();
        let size = unsafe { ss_next(self.ctx.as_ptr(), force.into(), &mut ptr) };
        if size == 0 {
            return Ok(None);
        }
        #[cfg(windows)]
        let _lock = OutputLock(self);
        ensure!(
            (1..=8 * 1024 * 1024 - 17).contains(&size) && !ptr.is_null(),
            "native video session failed"
        );
        // MF stays locked through consume; macOS retains NSData until the next poll.
        // The callback cannot return a reference into either native buffer.
        consume(unsafe { std::slice::from_raw_parts(ptr, size as usize) }).map(Some)
    }
}

impl Encoder for Native {
    fn next(&mut self, force: bool) -> Result<Option<Vec<u8>>> {
        self.with_output(force, |bytes| Ok(bytes.to_vec()))
    }

    fn next_packet(
        &mut self,
        force: bool,
        codec: Codec,
        seq: u32,
        start: Instant,
    ) -> Result<Option<Bytes>> {
        self.with_output(force, |bytes| {
            packet(codec, seq, start.elapsed().as_micros() as u64, bytes)
        })
    }

    fn set_congestion(&mut self, reduction: u8) -> Result<()> {
        if reduction == self.reduction {
            return Ok(());
        }
        let bitrate = super::congested_bitrate(self.base_bitrate, reduction);
        ensure!(
            unsafe { ss_set_bitrate(self.ctx.as_ptr(), bitrate) } == 0,
            "encoder rejected bitrate"
        );
        self.reduction = reduction;
        Ok(())
    }
}
fn hw_video_disabled() -> bool {
    matches!(
        std::env::var("STROKESPAN_DISABLE_HW_VIDEO")
            .ok()
            .as_deref()
            .map(str::trim),
        Some("1") | Some("true") | Some("TRUE") | Some("yes") | Some("YES")
    )
}

pub fn open(
    display: DisplayRect,
    edge: u16,
    codec: Codec,
    interval: Duration,
) -> Result<Box<dyn Encoder>> {
    open_selected(0, display, edge, codec, interval)
}

pub(crate) fn open_selected(
    _screen: u32,
    display: DisplayRect,
    edge: u16,
    codec: Codec,
    interval: Duration,
) -> Result<Box<dyn Encoder>> {
    if hw_video_disabled() {
        anyhow::bail!("disabled by STROKESPAN_DISABLE_HW_VIDEO");
    }
    let (x, y) = display.origin();
    let (width, height) = display.size();
    let (w, h, bitrate) = settings(width as u32, height as u32, edge);
    ensure!(w >= 16 && h >= 16, "unsupported video dimensions");
    let fps = interval.as_secs_f64().recip().round().clamp(1., 120.) as u32;
    let ctx = unsafe {
        ss_open(
            #[cfg(target_os = "macos")]
            _screen,
            x,
            y,
            w,
            h,
            fps,
            bitrate,
            (codec == Codec::Hevc).into(),
        )
    };
    Ok(Box::new(Native {
        ctx: NonNull::new(ctx).ok_or_else(|| anyhow::anyhow!("hardware encoder unavailable"))?,
        base_bitrate: bitrate,
        reduction: 0,
    }))
}
