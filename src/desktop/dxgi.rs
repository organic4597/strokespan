//! GPU-accelerated Windows screen capture via DXGI Desktop Duplication.
//!
//! Captures the DWM desktop texture in ~1-3ms (vs ~30-40ms for GDI GetDC/StretchBlt
//! on QHD displays), enabling true 60 FPS streaming when paired with the 4-thread
//! parallel JPEG encoder pool. Falls back cleanly to GDI on access-lost or headless.

use anyhow::{Context, Result, bail};
use windows::Win32::Foundation::HMODULE;
use windows::Win32::Graphics::Direct3D::{D3D_DRIVER_TYPE_UNKNOWN, D3D_FEATURE_LEVEL_11_0};
use windows::Win32::Graphics::Direct3D11::{
    D3D11_CPU_ACCESS_READ, D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_MAP_READ,
    D3D11_MAPPED_SUBRESOURCE, D3D11_SDK_VERSION, D3D11_TEXTURE2D_DESC, D3D11_USAGE_STAGING,
    D3D11CreateDevice, ID3D11Device, ID3D11DeviceContext, ID3D11Texture2D,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC};
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory1, DXGI_ERROR_ACCESS_LOST, DXGI_ERROR_NOT_FOUND, DXGI_ERROR_WAIT_TIMEOUT,
    DXGI_OUTDUPL_FRAME_INFO, IDXGIAdapter1, IDXGIFactory1, IDXGIOutput1, IDXGIOutputDuplication,
    IDXGIResource,
};
use windows::core::Interface;

use crate::protocol::DisplayRect;

pub enum DxgiFrame {
    Changed,
    Unchanged,
}

pub struct DxgiCapture {
    _device: ID3D11Device,
    context: ID3D11DeviceContext,
    duplication: IDXGIOutputDuplication,
    staging: ID3D11Texture2D,
    src_width: usize,
    src_height: usize,
    has_first_frame: bool,
}

impl DxgiCapture {
    pub fn new(rect: DisplayRect) -> Result<Self> {
        let (target_left, target_top) = rect.origin();
        let (target_w, target_h) = rect.size();
        let target_right = target_left + target_w;
        let target_bottom = target_top + target_h;

        let factory: IDXGIFactory1 =
            unsafe { CreateDXGIFactory1() }.context("create DXGI factory")?;

        let mut adapter_idx = 0u32;
        loop {
            let adapter: IDXGIAdapter1 = match unsafe { factory.EnumAdapters1(adapter_idx) } {
                Ok(a) => a,
                Err(e) if e.code() == DXGI_ERROR_NOT_FOUND => break,
                Err(e) => return Err(e).context("enumerate DXGI adapters"),
            };
            adapter_idx += 1;

            let mut output_idx = 0u32;
            loop {
                let output = match unsafe { adapter.EnumOutputs(output_idx) } {
                    Ok(o) => o,
                    Err(e) if e.code() == DXGI_ERROR_NOT_FOUND => break,
                    Err(e) => return Err(e).context("enumerate DXGI outputs"),
                };
                output_idx += 1;

                let desc = unsafe { output.GetDesc() }.context("read DXGI output desc")?;
                let c = desc.DesktopCoordinates;
                if c.left == target_left
                    && c.top == target_top
                    && c.right == target_right
                    && c.bottom == target_bottom
                {
                    let feature_levels = [D3D_FEATURE_LEVEL_11_0];
                    let mut device: Option<ID3D11Device> = None;
                    let mut context: Option<ID3D11DeviceContext> = None;
                    unsafe {
                        D3D11CreateDevice(
                            &adapter,
                            D3D_DRIVER_TYPE_UNKNOWN,
                            HMODULE::default(),
                            D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                            Some(&feature_levels),
                            D3D11_SDK_VERSION,
                            Some(&mut device),
                            None,
                            Some(&mut context),
                        )
                    }
                    .context("create D3D11 device for DXGI duplication")?;

                    let device = device.context("missing D3D11 device")?;
                    let context = context.context("missing D3D11 context")?;
                    let output1: IDXGIOutput1 = output.cast().context("query IDXGIOutput1")?;
                    let duplication = unsafe { output1.DuplicateOutput(&device) }
                        .context("start DXGI desktop duplication")?;

                    let dupl_desc = unsafe { duplication.GetDesc() };
                    let src_width = dupl_desc.ModeDesc.Width as usize;
                    let src_height = dupl_desc.ModeDesc.Height as usize;
                    if src_width == 0 || src_height == 0 {
                        bail!("DXGI output reported zero dimensions");
                    }

                    let tex_desc = D3D11_TEXTURE2D_DESC {
                        Width: src_width as u32,
                        Height: src_height as u32,
                        MipLevels: 1,
                        ArraySize: 1,
                        Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                        SampleDesc: DXGI_SAMPLE_DESC {
                            Count: 1,
                            Quality: 0,
                        },
                        Usage: D3D11_USAGE_STAGING,
                        BindFlags: 0,
                        CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
                        MiscFlags: 0,
                    };
                    let mut staging: Option<ID3D11Texture2D> = None;
                    unsafe { device.CreateTexture2D(&tex_desc, None, Some(&mut staging)) }
                        .context("create DXGI staging texture")?;
                    let staging = staging.context("missing DXGI staging texture")?;

                    return Ok(Self {
                        _device: device,
                        context,
                        duplication,
                        staging,
                        src_width,
                        src_height,
                        has_first_frame: false,
                    });
                }
            }
        }
        bail!("matching DXGI output not found for display rect")
    }

    /// Acquires the next changed desktop frame into `dst` (tightly packed top-down BGRA).
    pub fn capture_into(
        &mut self,
        dst: &mut Vec<u8>,
        dst_w: u16,
        dst_h: u16,
        high_quality_scale: bool,
    ) -> Result<DxgiFrame> {
        let mut frame_info = DXGI_OUTDUPL_FRAME_INFO::default();
        let mut resource: Option<IDXGIResource> = None;
        let timeout_ms = if self.has_first_frame { 0 } else { 50 };

        match unsafe {
            self.duplication
                .AcquireNextFrame(timeout_ms, &mut frame_info, &mut resource)
        } {
            Ok(()) => {}
            Err(e) if e.code() == DXGI_ERROR_WAIT_TIMEOUT => return Ok(DxgiFrame::Unchanged),
            Err(e) if e.code() == DXGI_ERROR_ACCESS_LOST => {
                bail!("DXGI desktop duplication access lost")
            }
            Err(e) => return Err(e).context("DXGI AcquireNextFrame"),
        }

        // Ensure ReleaseFrame is always called even on early return.
        struct FrameGuard<'a>(&'a IDXGIOutputDuplication);
        impl Drop for FrameGuard<'_> {
            fn drop(&mut self) {
                let _ = unsafe { self.0.ReleaseFrame() };
            }
        }
        let _guard = FrameGuard(&self.duplication);

        // Skip pointer-only updates when we already delivered at least one desktop image.
        if self.has_first_frame && frame_info.LastPresentTime == 0 {
            return Ok(DxgiFrame::Unchanged);
        }

        let resource = resource.context("DXGI frame missing resource")?;
        let texture: ID3D11Texture2D =
            resource.cast().context("cast DXGI resource to Texture2D")?;

        unsafe {
            self.context.CopyResource(&self.staging, &texture);
        }

        let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
        unsafe {
            self.context
                .Map(&self.staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped))
        }
        .context("map DXGI staging texture")?;

        struct MapGuard<'a>(&'a ID3D11DeviceContext, &'a ID3D11Texture2D);
        impl Drop for MapGuard<'_> {
            fn drop(&mut self) {
                unsafe { self.0.Unmap(self.1, 0) };
            }
        }
        let _map_guard = MapGuard(&self.context, &self.staging);

        let dst_w = usize::from(dst_w);
        let dst_h = usize::from(dst_h);
        let pitch = mapped.RowPitch as usize;
        let src_bytes = unsafe {
            std::slice::from_raw_parts(mapped.pData.cast::<u8>(), pitch * self.src_height)
        };

        dst.resize(dst_w * dst_h * 4, 0);

        if dst_w == self.src_width && dst_h == self.src_height {
            let row_bytes = dst_w * 4;
            for y in 0..dst_h {
                let src_row = &src_bytes[y * pitch..y * pitch + row_bytes];
                let dst_row = &mut dst[y * row_bytes..(y + 1) * row_bytes];
                dst_row.copy_from_slice(src_row);
            }
        } else if high_quality_scale {
            // Fast 2x2 bilinear downscale for High/Ultra presets.
            let x_ratio = ((self.src_width - 1) as u64) << 16;
            let y_ratio = ((self.src_height - 1) as u64) << 16;
            let x_step = x_ratio / dst_w.max(1) as u64;
            let y_step = y_ratio / dst_h.max(1) as u64;
            for dy in 0..dst_h {
                let sy_fp = dy as u64 * y_step;
                let sy0 = (sy_fp >> 16) as usize;
                let sy1 = (sy0 + 1).min(self.src_height - 1);
                let fy = (sy_fp & 0xFFFF) as u32;
                let iy = 65536 - fy;
                let row0 = sy0 * pitch;
                let row1 = sy1 * pitch;
                let dst_row = &mut dst[dy * dst_w * 4..(dy + 1) * dst_w * 4];
                for dx in 0..dst_w {
                    let sx_fp = dx as u64 * x_step;
                    let sx0 = (sx_fp >> 16) as usize;
                    let sx1 = (sx0 + 1).min(self.src_width - 1);
                    let fx = (sx_fp & 0xFFFF) as u32;
                    let ix = 65536 - fx;
                    let w00 = ((ix as u64 * iy as u64) >> 16) as u32;
                    let w10 = ((fx as u64 * iy as u64) >> 16) as u32;
                    let w01 = ((ix as u64 * fy as u64) >> 16) as u32;
                    let w11 = ((fx as u64 * fy as u64) >> 16) as u32;
                    let p00 = row0 + sx0 * 4;
                    let p10 = row0 + sx1 * 4;
                    let p01 = row1 + sx0 * 4;
                    let p11 = row1 + sx1 * 4;
                    let out = dx * 4;
                    for c in 0..3 {
                        let v = (u32::from(src_bytes[p00 + c]) * w00
                            + u32::from(src_bytes[p10 + c]) * w10
                            + u32::from(src_bytes[p01 + c]) * w01
                            + u32::from(src_bytes[p11 + c]) * w11)
                            >> 16;
                        dst_row[out + c] = v as u8;
                    }
                    dst_row[out + 3] = 255;
                }
            }
        } else {
            // Ultra-fast nearest-neighbor downscale for Fast/Balanced 60 FPS presets.
            let x_lut: Vec<usize> = (0..dst_w)
                .map(|dx| (dx * self.src_width / dst_w) * 4)
                .collect();
            for dy in 0..dst_h {
                let sy = dy * self.src_height / dst_h;
                let src_row = &src_bytes[sy * pitch..sy * pitch + self.src_width * 4];
                let dst_row = &mut dst[dy * dst_w * 4..(dy + 1) * dst_w * 4];
                for (dx, &sx) in x_lut.iter().enumerate() {
                    let out = dx * 4;
                    dst_row[out..out + 4].copy_from_slice(&src_row[sx..sx + 4]);
                }
            }
        }

        self.has_first_frame = true;
        Ok(DxgiFrame::Changed)
    }
}
