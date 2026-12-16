use anyhow::{Result, ensure};
use axum::body::Bytes;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Codec {
    H264,
    Hevc,
}

pub fn candidates(peer: &[Codec], local: &[Codec]) -> Vec<Codec> {
    [Codec::Hevc, Codec::H264]
        .into_iter()
        .filter(|c| peer.contains(c) && local.contains(c))
        .collect()
}

pub fn select(peer: &[Codec], local: &[Codec]) -> Option<Codec> {
    candidates(peer, local).first().copied()
}

pub fn packet(codec: Codec, seq: u32, pts_us: u64, annex: &[u8]) -> Result<Bytes> {
    ensure!(
        annex.len() <= 8 * 1024 * 1024 - 17,
        "oversized video sample"
    );
    let mut flags = 0u8;
    let mut count = 0;
    let mut rest = annex;
    while !rest.is_empty() {
        count += 1;
        ensure!(count <= 256, "too many NALs");
        let Some(data) = rest
            .strip_prefix(&[0, 0, 0, 1])
            .or_else(|| rest.strip_prefix(&[0, 0, 1]))
        else {
            anyhow::bail!("expected Annex B");
        };
        let end = data
            .windows(3)
            .position(|b| b == [0, 0, 1])
            .unwrap_or(data.len());
        let end = if end < data.len() && end > 0 && data[end - 1] == 0 {
            end - 1
        } else {
            end
        };
        ensure!(end >= 2 && data[0] & 128 == 0, "invalid NAL");
        flags |= match codec {
            Codec::H264 => match data[0] & 31 {
                5 => 1,
                7 => 2,
                8 => 4,
                _ => 0,
            },
            Codec::Hevc => {
                ensure!(end >= 3 && data[1] & 7 != 0, "invalid HEVC header");
                match (data[0] >> 1) & 63 {
                    19 | 20 => 1,
                    33 => 2,
                    34 => 4,
                    32 => 8,
                    _ => 0,
                }
            }
        };
        rest = &data[end..];
    }
    ensure!(count > 0, "empty sample");
    let mut buf = Vec::with_capacity(17 + annex.len());
    buf.extend_from_slice(b"VID1");
    buf.push(flags);
    buf.extend_from_slice(&seq.to_le_bytes());
    buf.extend_from_slice(&pts_us.to_le_bytes());
    buf.extend_from_slice(annex);
    Ok(buf.into())
}

pub fn congested_bitrate(base: u32, reduction: u8) -> u32 {
    let factor = 100 - u32::from(reduction.min(20)) * 2;
    (u64::from(base) * u64::from(factor) / 100) as u32
}

pub fn offers(value: &str) -> Vec<Codec> {
    value
        .split(',')
        .filter_map(|s| match s.trim() {
            "h264" => Some(Codec::H264),
            "hevc" => Some(Codec::Hevc),
            _ => None,
        })
        .take(2)
        .collect()
}

pub trait Encoder {
    /// Return one Annex B access unit, or None on a bounded capture timeout.
    fn next(&mut self, force_idr: bool) -> Result<Option<Vec<u8>>>;

    /// Adapt encoder bitrate to sustained transport pressure.
    fn set_congestion(&mut self, _reduction: u8) -> Result<()> {
        Ok(())
    }
}

use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicU8, Ordering},
};
use std::time::Duration;
use tokio::sync::mpsc;

#[derive(Clone, Default)]
pub(crate) struct Control {
    fallback: Arc<AtomicBool>,
    request: Arc<AtomicBool>,
}
impl Control {
    pub(crate) fn handle(&self, text: &str) -> bool {
        match text {
            "video:jpeg" => {
                eprintln!("video control: peer requested JPEG fallback");
                self.fallback.store(true, Ordering::Release);
            }
            "video:idr" => {
                eprintln!("video control: peer requested IDR keyframe");
                self.request.store(true, Ordering::Release);
            }
            _ => return false,
        }
        true
    }

    pub(crate) fn stream(
        &self,
        encoder: &mut dyn Encoder,
        codec: Codec,
        tx: &mpsc::Sender<Bytes>,
        reduction: Arc<AtomicU8>,
        interval: Duration,
    ) -> Result<()> {
        use std::time::Instant;
        let start = Instant::now();
        let mut seq = 0u32;
        let mut waiting = true;
        let mut requested = start;
        let mut last_reduction = u8::MAX;
        while !tx.is_closed() && !self.fallback.load(Ordering::Acquire) {
            if self.request.swap(false, Ordering::AcqRel) && !waiting {
                waiting = true;
                requested = Instant::now();
            }
            ensure!(
                !waiting || requested.elapsed() < Duration::from_secs(3),
                "keyframe timeout"
            );
            let level = reduction.load(Ordering::Relaxed);
            if level != last_reduction {
                let _ = encoder.set_congestion(level);
                last_reduction = level;
            }
            if level > 0 && !waiting {
                std::thread::sleep(interval * u32::from(level) / 20);
            }
            let Some(bytes) = encoder.next(waiting)? else {
                continue;
            };
            let frame = packet(codec, seq, start.elapsed().as_micros() as u64, &bytes)?;
            let mask = if codec == Codec::H264 { 7 } else { 15 };
            if waiting && frame[4] & mask != mask {
                continue;
            }
            if seq == 0 && requested == start {
                let tag = match codec {
                    Codec::H264 => b"VSELh264",
                    Codec::Hevc => b"VSELhevc",
                };
                tx.try_send(Bytes::from_static(tag))?;
            }
            seq = seq.wrapping_add(1);
            match tx.try_send(frame) {
                Ok(()) => waiting = false,
                Err(mpsc::error::TrySendError::Closed(_)) => break,
                Err(mpsc::error::TrySendError::Full(_)) => {
                    if !waiting {
                        requested = Instant::now();
                    }
                    waiting = true;
                }
            }
        }
        Ok(())
    }
}

pub fn settings(width: u32, height: u32, edge: u16) -> (u32, u32, u32) {
    let longest = width.max(height).max(1);
    let target = u32::from(edge).min(longest);
    let scale = |n: u32| ((u64::from(n) * u64::from(target) / u64::from(longest)) as u32) & !1;
    let mbps = match edge {
        ..=1280 => 6,
        1281..=1600 => 12,
        1601..=1920 => 20,
        _ => 35,
    };
    (scale(width), scale(height), mbps * 1_000_000)
}

#[cfg(any(windows, target_os = "macos"))]
mod native;
#[cfg(any(windows, target_os = "macos"))]
pub use native::open;

#[cfg(target_os = "macos")]
pub(crate) use native::open_selected;
