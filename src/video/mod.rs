pub mod udp_transport;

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

#[inline]
fn find_start_code(data: &[u8]) -> Option<usize> {
    let mut i = 0;
    while i + 2 < data.len() {
        match data[i + 2] {
            1 if data[i] == 0 && data[i + 1] == 0 => return Some(i),
            0 => i += 1,
            _ => i += 3,
        }
    }
    None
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
        let end = find_start_code(data).unwrap_or(data.len());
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
    let factor = 100 - u32::from(reduction.min(20)) * 3;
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

    /// Native encoders can packetize directly from a borrowed access unit.
    fn next_packet(
        &mut self,
        force: bool,
        codec: Codec,
        seq: u32,
        start: Instant,
    ) -> Result<Option<Bytes>> {
        self.next(force)?
            .map(|bytes| packet(codec, seq, start.elapsed().as_micros() as u64, &bytes))
            .transpose()
    }

    /// Adapt encoder bitrate to sustained transport pressure.
    fn set_congestion(&mut self, _reduction: u8) -> Result<()> {
        Ok(())
    }
}

use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicU8, AtomicU32, Ordering},
};
use std::time::{Duration, Instant};
use tokio::sync::mpsc;

#[derive(Clone, Default)]
pub(crate) struct Control {
    fallback: Arc<AtomicBool>,
    request: Arc<AtomicBool>,
    restart: Arc<AtomicBool>,
    seq: Arc<AtomicU32>,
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

    pub(crate) fn restart(&self) {
        self.restart.store(true, Ordering::Release);
    }

    pub(crate) fn take_restart(&self) -> bool {
        self.restart.swap(false, Ordering::AcqRel)
    }

    pub(crate) fn stream(
        &self,
        encoder: &mut dyn Encoder,
        codec: Codec,
        tx: &mpsc::Sender<Bytes>,
        reduction: Arc<AtomicU8>,
        interval: Duration,
    ) -> Result<()> {
        let start = Instant::now();
        let mut seq = self.seq.load(Ordering::Acquire);
        let mut announce = true;
        let mut waiting = true;
        let mut requested = start;
        let mut last_reduction = u8::MAX;
        let mut bitrate_failed = false;
        let mut previous_start = None::<Instant>;
        let mut polling_since = None;
        let mut last_forced = None::<Instant>;
        while !tx.is_closed()
            && !self.fallback.load(Ordering::Acquire)
            && !self.restart.load(Ordering::Acquire)
        {
            // This is the only producer. Waiting before capture preserves the reference chain.
            if tx.capacity() == 0 {
                std::thread::sleep(Duration::from_millis(2));
                continue;
            }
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
                bitrate_failed = encoder.set_congestion(level).is_err();
                if bitrate_failed {
                    eprintln!(
                        "video: bitrate change rejected; limiting capture rate (level={level})"
                    );
                }
                last_reduction = level;
            }
            // Include capture, asynchronous encode and queue waits in the frame interval.
            if let Some(previous) = previous_start.take()
                && level > 0
                && !waiting
            {
                let delay = if bitrate_failed { 40 } else { 20 + level / 2 };
                if let Some(remaining) =
                    (interval * u32::from(delay) / 20).checked_sub(previous.elapsed())
                {
                    std::thread::sleep(remaining);
                    continue;
                }
            }
            // Keep polling asynchronous encoders while a requested IDR is in flight.
            let force =
                waiting && last_forced.is_none_or(|t| t.elapsed() >= Duration::from_millis(100));
            if force {
                last_forced = Some(Instant::now());
            }
            polling_since.get_or_insert_with(Instant::now);
            let Some(frame) = encoder.next_packet(force, codec, seq, start)? else {
                continue;
            };
            let frame_start = polling_since.take();
            let mask = if codec == Codec::H264 { 7 } else { 15 };
            if waiting && frame[4] & mask != mask {
                continue;
            }
            if announce {
                let tag = match codec {
                    Codec::H264 => b"VSELh264",
                    Codec::Hevc => b"VSELhevc",
                };
                tx.try_send(Bytes::from_static(tag))?;
                announce = false;
            }
            seq = seq.wrapping_add(1);
            self.seq.store(seq, Ordering::Release);
            match tx.try_send(frame) {
                Ok(()) => {
                    waiting = false;
                    previous_start = frame_start;
                }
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
    let (w, h) = (scale(width), scale(height));
    let mbps = match w.max(h) {
        ..=1280 => 6,
        1281..=1600 => 12,
        1601..=1920 => 20,
        _ => 35,
    };
    (w, h, mbps * 1_000_000)
}

#[cfg(any(windows, target_os = "macos"))]
mod native;
#[cfg(any(windows, target_os = "macos"))]
pub use native::open;

#[cfg(target_os = "macos")]
pub(crate) use native::open_selected;

#[cfg(test)]
#[test]
fn stalled_writer_does_not_reencode_or_flush_old_audio() {
    struct Screen(usize);
    impl Encoder for Screen {
        fn next(&mut self, force: bool) -> Result<Option<Vec<u8>>> {
            self.0 += 1;
            ensure!(self.0 == 1, "encoded while blocked");
            assert!(force);
            Ok(Some(vec![
                0, 0, 1, 0x67, 2, 0, 0, 1, 0x68, 3, 0, 0, 1, 0x65, 0x80,
            ]))
        }
    }
    let (tx, mut rx) = mpsc::channel::<Bytes>(2);
    let (audio, mut packets) = crate::audio::wifi_audio();
    let writer = std::thread::spawn(move || {
        let start = std::time::Instant::now();
        while rx.len() < 2 {
            assert!(start.elapsed() < Duration::from_secs(3));
            std::thread::yield_now();
        }
        for n in 0..16 {
            audio.send(Bytes::from(vec![n])).unwrap();
        }
        std::thread::sleep(Duration::from_millis(60));
        rx.close();
        assert_eq!(rx.blocking_recv().unwrap(), Bytes::from_static(b"VSELh264"));
        assert!(rx.blocking_recv().unwrap().starts_with(b"VID1"));
        let mut skipped = 0;
        let packet = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap()
            .block_on(crate::audio::next_audio(&mut packets, &mut skipped))
            .unwrap();
        assert_eq!(skipped, 12);
        packet[0]
    });
    let mut screen = Screen(0);
    let result = Control::default().stream(
        &mut screen,
        Codec::H264,
        &tx,
        Arc::new(AtomicU8::new(0)),
        Duration::from_millis(16),
    );
    drop(tx);
    let oldest = writer.join().unwrap();
    result.unwrap();
    assert_eq!(oldest, 12);
}

#[test]
fn congestion_paces_frames_once_and_idr_recovery_skips_deltas() {
    struct AsyncScreen(Control, usize);
    impl Encoder for AsyncScreen {
        fn next(&mut self, _: bool) -> Result<Option<Vec<u8>>> {
            self.1 += 1;
            match self.1 {
                1 | 12 => {
                    std::thread::sleep(Duration::from_millis(90));
                    Ok(Some(vec![
                        0, 0, 1, 0x67, 2, 0, 0, 1, 0x68, 3, 0, 0, 1, 0x65, 0x80,
                    ]))
                }
                2..=9 => Ok(None),
                10 => {
                    self.0.handle("video:idr");
                    Ok(None)
                }
                11 => Ok(Some(vec![0, 0, 1, 0x41, 0x80])),
                13 => {
                    self.0.handle("video:jpeg");
                    Ok(None)
                }
                _ => unreachable!(),
            }
        }
    }
    let control = Control::default();
    let (tx, mut rx) = mpsc::channel(5);
    let start = std::time::Instant::now();
    control
        .stream(
            &mut AsyncScreen(control.clone(), 0),
            Codec::H264,
            &tx,
            Arc::new(AtomicU8::new(20)),
            Duration::from_millis(50),
        )
        .unwrap();
    // Includes two 90 ms encodes and one 100 ms congestion pause with CI headroom.
    assert!(start.elapsed() < Duration::from_millis(750));
    assert_eq!(rx.try_recv().unwrap(), Bytes::from_static(b"VSELh264"));
    for seq in 0..2u32 {
        let frame = rx.try_recv().unwrap();
        assert_eq!(frame[4], 7);
        assert_eq!(&frame[5..9], &seq.to_le_bytes());
    }
    assert!(rx.is_empty());
}

#[cfg(test)]
#[test]
fn find_start_code_matches_naive_scan() {
    let cases: &[&[u8]] = &[
        &[],
        &[0],
        &[0, 0],
        &[0, 0, 0],
        &[0, 0, 1],
        &[0, 0, 0, 1],
        &[0, 0, 0, 0, 1],
        &[1, 0, 0, 1],
        &[0, 1, 0, 0, 1],
        &[2, 2, 1, 0, 0, 1],
        &[0, 0, 2, 0, 0, 1],
        &[0, 1, 0, 0, 0, 0],
        &[5, 6, 7, 8, 9],
    ];
    for case in cases {
        let naive = case.windows(3).position(|b| b == [0, 0, 1]);
        assert_eq!(find_start_code(case), naive, "mismatch for {case:?}");
    }
}
