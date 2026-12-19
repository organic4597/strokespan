//! Low-latency PC-to-iPad audio mirroring packets (`AUD1`) and Windows WASAPI loopback capture.

mod wire;
use axum::body::Bytes;
use tokio::sync::broadcast;
pub(crate) use wire::WireEncoder;

// A lagging receiver resumes at the newest four 20 ms packets.
pub(crate) fn wifi_audio() -> (broadcast::Sender<Bytes>, broadcast::Receiver<Bytes>) {
    broadcast::channel(4)
}

pub(crate) async fn next_audio(
    rx: &mut broadcast::Receiver<Bytes>,
    skipped: &mut u64,
) -> Option<Bytes> {
    loop {
        match rx.recv().await {
            Ok(packet) => return Some(packet),
            Err(broadcast::error::RecvError::Lagged(n)) => *skipped += n,
            Err(broadcast::error::RecvError::Closed) => return None,
        }
    }
}

/// 4-byte magic prefix distinguishing audio PCM packets from JPEG frames (`0xFF 0xD8`).
pub const AUDIO_MAGIC: &[u8; 4] = b"AUD1";
pub const AUDIO_HEADER_LEN: usize = 12;

/// Encodes interleaved signed 16-bit little-endian PCM samples into an `AUD1` binary packet.
/// Header layout (12 bytes):
/// - `[0..4]`: `"AUD1"`
/// - `[4..8]`: `sample_rate` (u32 LE)
/// - `[8..10]`: `channels` (u16 LE)
/// - `[10..12]`: `format` (`1` = PCM16 LE)
pub fn encode_pcm16_packet(sample_rate: u32, channels: u16, samples: &[i16]) -> Bytes {
    let mut out = Vec::with_capacity(AUDIO_HEADER_LEN + samples.len() * 2);
    out.extend_from_slice(AUDIO_MAGIC);
    out.extend_from_slice(&sample_rate.to_le_bytes());
    out.extend_from_slice(&channels.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    for &sample in samples {
        out.extend_from_slice(&sample.to_le_bytes());
    }
    Bytes::from(out)
}

/// Parses an `AUD1` packet header, returning `(sample_rate, channels, pcm_payload)`.
pub fn decode_pcm16_header(packet: &[u8]) -> Option<(u32, u16, &[u8])> {
    if packet.len() < AUDIO_HEADER_LEN || &packet[0..4] != AUDIO_MAGIC {
        return None;
    }
    let sample_rate = u32::from_le_bytes(packet[4..8].try_into().ok()?);
    let channels = u16::from_le_bytes(packet[8..10].try_into().ok()?);
    let format = u16::from_le_bytes(packet[10..12].try_into().ok()?);
    if format != 1 || sample_rate == 0 || channels == 0 {
        return None;
    }
    Some((sample_rate, channels, &packet[AUDIO_HEADER_LEN..]))
}

/// `Send + Sync` guard that cleanly stops the dedicated audio capture thread on drop.
pub struct AudioCaptureGuard {
    #[cfg(windows)]
    stop_tx: Option<std::sync::mpsc::Sender<()>>,
}

#[cfg(windows)]
impl Drop for AudioCaptureGuard {
    fn drop(&mut self) {
        if let Some(tx) = self.stop_tx.take() {
            let _ = tx.send(());
        }
    }
}

/// Spawns Windows WASAPI loopback capture on a dedicated OS thread (`cpal::Stream` is `!Send`).
/// Returns `None` gracefully if no audio device is available (e.g. headless CI).
#[cfg(windows)]
pub fn spawn_loopback_capture(tx: broadcast::Sender<Bytes>) -> Option<AudioCaptureGuard> {
    let (stop_tx, stop_rx) = std::sync::mpsc::channel::<()>();
    std::thread::Builder::new()
        .name("strokespan-audio-loopback".into())
        .spawn(move || {
            run_wasapi_loopback(tx, stop_rx);
        })
        .ok()?;
    Some(AudioCaptureGuard {
        stop_tx: Some(stop_tx),
    })
}

#[cfg(any(windows, test))]
fn loopback_packet(rate: u32, channels: u16, samples: &mut [i16]) -> Bytes {
    if channels <= 2 {
        return encode_pcm16_packet(rate, channels, samples);
    }
    // WASAPI surround: keep front stereo and mix the other channels into both sides.
    let stride = usize::from(channels);
    let frames = samples.len() / stride;
    for i in 0..frames {
        let frame = &samples[i * stride..(i + 1) * stride];
        let mix = frame[2..].iter().map(|&v| i32::from(v)).sum::<i32>() / (stride - 2) as i32;
        let pair = [frame[0], frame[1]].map(|v| ((i32::from(v) + mix) / 2) as i16);
        samples[i * 2..i * 2 + 2].copy_from_slice(&pair);
    }
    encode_pcm16_packet(rate, 2, &samples[..frames * 2])
}

#[test]
fn surround_loopback_preserves_center_and_stereo() {
    let packet = loopback_packet(48000, 6, &mut [100, -100, 800, 0, 0, 0, 200, 0, 0, 0, 0, 0]);
    assert_eq!(packet, encode_pcm16_packet(48000, 2, &[150, 50, 100, 0]));
}

#[cfg(windows)]
fn run_wasapi_loopback(tx: broadcast::Sender<Bytes>, stop_rx: std::sync::mpsc::Receiver<()>) {
    use cpal::SampleFormat;
    use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};

    let host = cpal::default_host();
    let Some(device) = host.default_output_device() else {
        return;
    };
    let Ok(supported) = device.default_output_config() else {
        return;
    };
    let sample_rate = supported.sample_rate().0;
    let channels = supported.channels();
    let sample_format = supported.sample_format();
    let config: cpal::StreamConfig = supported.into();

    // Target ~20ms chunks per packet for low latency.
    let chunk_samples =
        ((sample_rate as usize / 50) * usize::from(channels)).max(usize::from(channels) * 64);

    let err_fn = |err| {
        eprintln!("Audio loopback capture error: {err}");
    };

    let stream = match sample_format {
        SampleFormat::F32 => {
            let mut acc: Vec<i16> = Vec::with_capacity(chunk_samples);
            let mut silent_chunks: u32 = 0;
            device.build_input_stream(
                &config,
                move |data: &[f32], _| {
                    for &s in data {
                        let clamped = s.clamp(-1.0, 1.0);
                        acc.push((clamped * 32767.0) as i16);
                        if acc.len() >= chunk_samples {
                            let silent = acc.iter().all(|&v| v.saturating_abs() < 4);
                            if silent {
                                silent_chunks = silent_chunks.saturating_add(1);
                            } else {
                                silent_chunks = 0;
                            }
                            if silent_chunks <= 25 {
                                let pkt = loopback_packet(sample_rate, channels, &mut acc);
                                let _ = tx.send(pkt);
                            }
                            acc.clear();
                        }
                    }
                },
                err_fn,
                None,
            )
        }
        SampleFormat::I16 => {
            let mut acc: Vec<i16> = Vec::with_capacity(chunk_samples);
            let mut silent_chunks: u32 = 0;
            device.build_input_stream(
                &config,
                move |data: &[i16], _| {
                    for &s in data {
                        acc.push(s);
                        if acc.len() >= chunk_samples {
                            let silent = acc.iter().all(|&v| v.saturating_abs() < 4);
                            if silent {
                                silent_chunks = silent_chunks.saturating_add(1);
                            } else {
                                silent_chunks = 0;
                            }
                            if silent_chunks <= 25 {
                                let pkt = loopback_packet(sample_rate, channels, &mut acc);
                                let _ = tx.send(pkt);
                            }
                            acc.clear();
                        }
                    }
                },
                err_fn,
                None,
            )
        }
        SampleFormat::U16 => {
            let mut acc: Vec<i16> = Vec::with_capacity(chunk_samples);
            device.build_input_stream(
                &config,
                move |data: &[u16], _| {
                    for &s in data {
                        acc.push((i32::from(s) - 32768) as i16);
                        if acc.len() >= chunk_samples {
                            let pkt = loopback_packet(sample_rate, channels, &mut acc);
                            let _ = tx.send(pkt);
                            acc.clear();
                        }
                    }
                },
                err_fn,
                None,
            )
        }
        _ => return,
    };

    let Ok(stream) = stream else { return };
    if stream.play().is_err() {
        return;
    }
    let _ = stop_rx.recv();
    drop(stream);
}

#[cfg(not(windows))]
pub fn spawn_loopback_capture(_tx: broadcast::Sender<Bytes>) -> Option<AudioCaptureGuard> {
    None
}

pub(crate) const MIC_SIZE: usize = 1932;
pub const MIC_SAMPLE_RATE: u32 = 48_000;
#[cfg(any(windows, test))]
const MIC_RING_CAPACITY: usize = 14_400; // 300ms @ 48kHz mono (absorbs 100ms iOS tap bursts)
#[cfg(any(windows, test))]
const MIC_PREBUFFER_SAMPLES: usize = 2_880; // 60ms (3 chunks)
#[cfg(any(windows, test))]
const MIC_SILENCE_TIMEOUT: std::time::Duration = std::time::Duration::from_millis(350);

fn mic_pcm(packet: &[u8]) -> Option<&[u8]> {
    if packet.len() != MIC_SIZE {
        return None;
    }
    packet.strip_prefix(b"MIC1\x80\xbb\0\0\x01\0\x01\0")
}

/// Output audio device candidate for routing iPad `MIC1` audio into a virtual audio cable.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MicOutputDevice {
    pub name: String,
    pub is_virtual_cable: bool,
    pub is_default_output: bool,
}

/// Result of selecting an output sink for iPad microphone audio.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MicSelection {
    Selected(String),
    NotFound,
    /// Blocked because the target device is currently the Windows default output device,
    /// which would create an echo loop with WASAPI loopback capture.
    BlockedDefaultOutput(String),
}

/// Returns true only for known virtual audio cable input sinks (never normal speakers/headsets).
pub fn is_virtual_cable_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.contains("cable input")
        || lower.contains("vb-audio virtual cable")
        || lower.contains("voicemeeter input")
        || lower.contains("voicemeeter aux input")
        || lower.contains("voicemeeter vaio")
        || lower.contains("virtual audio cable")
}

/// Selects a safe virtual-cable output device for iPad microphone routing.
pub fn select_mic_output_name(
    devices: &[MicOutputDevice],
    preferred: Option<&str>,
) -> MicSelection {
    let preferred = preferred.map(str::trim).filter(|s| !s.is_empty());
    let candidate = if let Some(want) = preferred {
        devices.iter().find(|d| d.name.eq_ignore_ascii_case(want))
    } else {
        devices
            .iter()
            .find(|d| d.is_virtual_cable && d.name.to_ascii_lowercase().contains("cable input"))
            .or_else(|| devices.iter().find(|d| d.is_virtual_cable))
    };
    let Some(dev) = candidate else {
        return MicSelection::NotFound;
    };
    if dev.is_default_output {
        return MicSelection::BlockedDefaultOutput(dev.name.clone());
    }
    MicSelection::Selected(dev.name.clone())
}

/// Lists available Windows audio output devices along with virtual-cable & default-output flags.
#[cfg(windows)]
pub fn list_mic_output_devices() -> Vec<MicOutputDevice> {
    use cpal::traits::{DeviceTrait, HostTrait};

    let host = cpal::default_host();
    let default_name = host
        .default_output_device()
        .and_then(|d| d.name().ok())
        .unwrap_or_default();
    let Ok(outputs) = host.output_devices() else {
        return Vec::new();
    };
    let mut list: Vec<MicOutputDevice> = outputs
        .filter_map(|dev| dev.name().ok())
        .map(|name| MicOutputDevice {
            is_virtual_cable: is_virtual_cable_name(&name),
            is_default_output: !default_name.is_empty() && name.eq_ignore_ascii_case(&default_name),
            name,
        })
        .collect();
    list.sort_by(|a, b| {
        b.is_virtual_cable.cmp(&a.is_virtual_cable).then_with(|| {
            a.name
                .to_ascii_lowercase()
                .cmp(&b.name.to_ascii_lowercase())
        })
    });
    list
}

#[cfg(not(windows))]
pub fn list_mic_output_devices() -> Vec<MicOutputDevice> {
    Vec::new()
}

/// Bounded jitter buffer and optional linear resampler for 48kHz mono PCM16 iPad mic chunks.
#[cfg(any(windows, test))]
struct MicRing {
    buf: std::collections::VecDeque<i16>,
    playing: bool,
    last_push: Option<std::time::Instant>,
    last_sample: i16,
    phase: f64,
}

#[cfg(any(windows, test))]
impl MicRing {
    fn new() -> Self {
        Self {
            buf: std::collections::VecDeque::with_capacity(MIC_RING_CAPACITY),
            playing: false,
            last_push: None,
            last_sample: 0,
            phase: 0.0,
        }
    }

    fn reset(&mut self) {
        self.buf.clear();
        self.playing = false;
        self.last_push = None;
        self.last_sample = 0;
        self.phase = 0.0;
    }

    fn push_pcm16_le(&mut self, pcm: &[u8], now: std::time::Instant) {
        let incoming = pcm.len() / 2;
        if incoming == 0 {
            return;
        }
        let total = self.buf.len() + incoming;
        if total > MIC_RING_CAPACITY {
            let drop_count = (total - MIC_RING_CAPACITY).min(self.buf.len());
            self.buf.drain(..drop_count);
        }
        for &pair in pcm.as_chunks::<2>().0 {
            if self.buf.len() < MIC_RING_CAPACITY {
                self.buf.push_back(i16::from_le_bytes(pair));
            }
        }
        self.last_push = Some(now);
        if !self.playing && self.buf.len() >= MIC_PREBUFFER_SAMPLES {
            self.playing = true;
        }
    }

    fn pop_mono_at_rate(&mut self, out_rate: u32, now: std::time::Instant) -> i16 {
        if self
            .last_push
            .is_none_or(|t| now.saturating_duration_since(t) >= MIC_SILENCE_TIMEOUT)
        {
            self.reset();
            return 0;
        }
        if !self.playing {
            return 0;
        }
        if out_rate == MIC_SAMPLE_RATE {
            return match self.buf.pop_front() {
                Some(sample) => {
                    self.last_sample = sample;
                    sample
                }
                None => {
                    self.playing = false;
                    self.last_sample = 0;
                    0
                }
            };
        }
        let step = f64::from(MIC_SAMPLE_RATE) / f64::from(out_rate.max(1));
        while self.phase >= 1.0 {
            match self.buf.pop_front() {
                Some(sample) => {
                    self.last_sample = sample;
                    self.phase -= 1.0;
                }
                None => {
                    self.playing = false;
                    self.phase = 0.0;
                    self.last_sample = 0;
                    return 0;
                }
            }
        }
        let next = self.buf.front().copied().unwrap_or(self.last_sample);
        let frac = self.phase;
        self.phase += step;
        let interp =
            f64::from(self.last_sample) + (f64::from(next) - f64::from(self.last_sample)) * frac;
        interp
            .round()
            .clamp(f64::from(i16::MIN), f64::from(i16::MAX)) as i16
    }

    fn fill_interleaved_f32(
        &mut self,
        out: &mut [f32],
        channels: usize,
        out_rate: u32,
        now: std::time::Instant,
    ) {
        if channels == 0 {
            return;
        }
        for frame in out.chunks_exact_mut(channels) {
            let s = f32::from(self.pop_mono_at_rate(out_rate, now)) / 32768.0;
            frame[0] = s;
            if channels >= 2 {
                frame[1] = s;
            }
            for ch in frame.iter_mut().skip(2) {
                *ch = 0.0;
            }
        }
    }

    #[cfg(any(windows, test))]
    fn fill_interleaved_i16(
        &mut self,
        out: &mut [i16],
        channels: usize,
        out_rate: u32,
        now: std::time::Instant,
    ) {
        if channels == 0 {
            return;
        }
        for frame in out.chunks_exact_mut(channels) {
            let s = self.pop_mono_at_rate(out_rate, now);
            frame[0] = s;
            if channels >= 2 {
                frame[1] = s;
            }
            for ch in frame.iter_mut().skip(2) {
                *ch = 0;
            }
        }
    }

    #[cfg(any(windows, test))]
    fn fill_interleaved_u16(
        &mut self,
        out: &mut [u16],
        channels: usize,
        out_rate: u32,
        now: std::time::Instant,
    ) {
        if channels == 0 {
            return;
        }
        for frame in out.chunks_exact_mut(channels) {
            let s = (i32::from(self.pop_mono_at_rate(out_rate, now)) + 32768) as u16;
            frame[0] = s;
            if channels >= 2 {
                frame[1] = s;
            }
            for ch in frame.iter_mut().skip(2) {
                *ch = 32768;
            }
        }
    }
}

#[cfg(windows)]
struct MicOutputStream {
    ring: std::sync::Arc<std::sync::Mutex<MicRing>>,
    stop_tx: Option<std::sync::mpsc::Sender<()>>,
    thread: Option<std::thread::JoinHandle<()>>,
}

#[cfg(windows)]
impl Drop for MicOutputStream {
    fn drop(&mut self) {
        if let Ok(mut ring) = self.ring.lock() {
            ring.reset();
        }
        if let Some(tx) = self.stop_tx.take() {
            let _ = tx.send(());
        }
        if let Some(handle) = self.thread.take() {
            let _ = handle.join();
        }
    }
}

#[cfg(windows)]
fn spawn_mic_output(preferred: Option<&str>) -> Option<MicOutputStream> {
    use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
    use cpal::{SampleFormat, SampleRate};
    use std::sync::{Arc, Mutex, mpsc as std_mpsc};

    let devices = list_mic_output_devices();
    let target_name = match select_mic_output_name(&devices, preferred) {
        MicSelection::Selected(name) => name,
        MicSelection::BlockedDefaultOutput(name) => {
            eprintln!(
                "[audio/mic] blocked: \"{name}\" is currently the Windows default output device; switch default speakers back to avoid an echo loop"
            );
            return None;
        }
        MicSelection::NotFound => {
            if let Some(want) = preferred.map(str::trim).filter(|s| !s.is_empty()) {
                eprintln!("[audio/mic] unavailable: configured output device \"{want}\" not found");
            } else {
                eprintln!(
                    "[audio/mic] unavailable: no virtual audio cable output (VB-CABLE) detected"
                );
            }
            return None;
        }
    };

    let ring = Arc::new(Mutex::new(MicRing::new()));
    let ring_thread = Arc::clone(&ring);
    let (stop_tx, stop_rx) = std_mpsc::channel::<()>();
    let (ready_tx, ready_rx) = std_mpsc::sync_channel::<Result<String, String>>(1);

    let thread = std::thread::Builder::new()
        .name("strokespan-mic-out".into())
        .spawn(move || {
            let host = cpal::default_host();
            let device = host.output_devices().ok().and_then(|mut it| {
                it.find(|d| {
                    d.name()
                        .ok()
                        .is_some_and(|n| n.eq_ignore_ascii_case(&target_name))
                })
            });
            let Some(device) = device else {
                let _ = ready_tx.send(Err(format!("device \"{target_name}\" disappeared")));
                return;
            };

            let is_supported_fmt = |fmt: SampleFormat| {
                matches!(
                    fmt,
                    SampleFormat::F32 | SampleFormat::I16 | SampleFormat::U16
                )
            };
            let supported = device
                .default_output_config()
                .ok()
                .filter(|cfg| is_supported_fmt(cfg.sample_format()))
                .or_else(|| {
                    device
                        .supported_output_configs()
                        .ok()
                        .and_then(|mut ranges| {
                            let target = SampleRate(MIC_SAMPLE_RATE);
                            ranges
                                .find(|r| {
                                    is_supported_fmt(r.sample_format())
                                        && r.min_sample_rate() <= target
                                        && r.max_sample_rate() >= target
                                })
                                .map(|r| r.with_sample_rate(target))
                        })
                });
            let Some(supported) = supported else {
                let _ = ready_tx.send(Err(format!("no output config for \"{target_name}\"")));
                return;
            };

            let out_rate = supported.sample_rate().0;
            let channels = usize::from(supported.channels());
            let format = supported.sample_format();
            let config: cpal::StreamConfig = supported.into();
            let err_fn = |err| eprintln!("[audio/mic] output stream error: {err}");

            let stream = match format {
                SampleFormat::F32 => {
                    let ring = Arc::clone(&ring_thread);
                    device.build_output_stream(
                        &config,
                        move |data: &mut [f32], _| {
                            let now = std::time::Instant::now();
                            if let Ok(mut guard) = ring.lock() {
                                guard.fill_interleaved_f32(data, channels, out_rate, now);
                            } else {
                                data.fill(0.0);
                            }
                        },
                        err_fn,
                        None,
                    )
                }
                SampleFormat::I16 => {
                    let ring = Arc::clone(&ring_thread);
                    device.build_output_stream(
                        &config,
                        move |data: &mut [i16], _| {
                            let now = std::time::Instant::now();
                            if let Ok(mut guard) = ring.lock() {
                                guard.fill_interleaved_i16(data, channels, out_rate, now);
                            } else {
                                data.fill(0);
                            }
                        },
                        err_fn,
                        None,
                    )
                }
                SampleFormat::U16 => {
                    let ring = Arc::clone(&ring_thread);
                    device.build_output_stream(
                        &config,
                        move |data: &mut [u16], _| {
                            let now = std::time::Instant::now();
                            if let Ok(mut guard) = ring.lock() {
                                guard.fill_interleaved_u16(data, channels, out_rate, now);
                            } else {
                                data.fill(32768);
                            }
                        },
                        err_fn,
                        None,
                    )
                }
                other => {
                    let _ = ready_tx.send(Err(format!("unsupported sample format {other:?}")));
                    return;
                }
            };

            let stream = match stream {
                Ok(s) => s,
                Err(err) => {
                    let _ = ready_tx.send(Err(err.to_string()));
                    return;
                }
            };
            if let Err(err) = stream.play() {
                let _ = ready_tx.send(Err(err.to_string()));
                return;
            }
            let _ = ready_tx.send(Ok(format!(
                "\"{target_name}\" ({out_rate}Hz {channels}ch {format:?})"
            )));
            let _ = stop_rx.recv();
            let _ = stream.pause();
            std::thread::sleep(std::time::Duration::from_millis(10));
            drop(stream);
        })
        .ok()?;

    match ready_rx.recv_timeout(std::time::Duration::from_secs(3)) {
        Ok(Ok(info)) => {
            eprintln!("[audio/mic] ready: {info}");
            Some(MicOutputStream {
                ring,
                stop_tx: Some(stop_tx),
                thread: Some(thread),
            })
        }
        Ok(Err(err)) => {
            eprintln!("[audio/mic] open failed: {err}");
            let _ = stop_tx.send(());
            let _ = thread.join();
            None
        }
        Err(_) => {
            eprintln!("[audio/mic] open timed out");
            let _ = stop_tx.send(());
            None
        }
    }
}

pub(crate) struct Microphone {
    #[cfg(windows)]
    inner: Option<MicOutputStream>,
}

impl Microphone {
    pub(crate) async fn open(
        offered: bool,
        enabled: bool,
        preferred_device: Option<String>,
    ) -> Self {
        if !offered || !enabled {
            return Self::disabled();
        }
        #[cfg(windows)]
        {
            let inner =
                tokio::task::spawn_blocking(move || spawn_mic_output(preferred_device.as_deref()))
                    .await
                    .ok()
                    .flatten();
            Self { inner }
        }
        #[cfg(not(windows))]
        {
            let _ = preferred_device;
            Self::disabled()
        }
    }

    fn disabled() -> Self {
        Self {
            #[cfg(windows)]
            inner: None,
        }
    }

    pub(crate) fn ready(&self) -> bool {
        #[cfg(windows)]
        {
            self.inner.is_some()
        }
        #[cfg(not(windows))]
        {
            false
        }
    }

    pub(crate) fn accept(&mut self, data: &[u8]) -> bool {
        let Some(pcm) = mic_pcm(data) else {
            return false;
        };
        #[cfg(windows)]
        {
            let Some(stream) = self.inner.as_ref() else {
                return false;
            };
            if let Ok(mut ring) = stream.ring.lock() {
                ring.push_pcm16_le(pcm, std::time::Instant::now());
                return true;
            }
            false
        }
        #[cfg(not(windows))]
        {
            let _ = pcm;
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    #[test]
    fn pcm16_packet_roundtrip_and_rejects_jpeg() {
        let samples = [0i16, 1234, -1234, i16::MAX, i16::MIN];
        let pkt = encode_pcm16_packet(48_000, 2, &samples);
        let (rate, ch, payload) = decode_pcm16_header(&pkt).expect("valid AUD1 header");
        assert_eq!(rate, 48_000);
        assert_eq!(ch, 2);
        assert_eq!(payload.len(), samples.len() * 2);
        assert!(decode_pcm16_header(&[0xFF, 0xD8, 0xFF, 0xE0, 0, 1, 2, 3, 4, 5, 6, 7]).is_none());
    }

    #[test]
    fn virtual_cable_selection_ignores_speakers_and_blocks_default_output() {
        assert!(is_virtual_cable_name(
            "CABLE Input (VB-Audio Virtual Cable)"
        ));
        assert!(is_virtual_cable_name(
            "VoiceMeeter Input (VB-Audio VoiceMeeter VAIO)"
        ));
        assert!(!is_virtual_cable_name(
            "Speakers (Realtek High Definition Audio)"
        ));
        assert!(!is_virtual_cable_name("Headphones (USB Audio)"));

        let speakers_only = vec![MicOutputDevice {
            name: "Speakers (Realtek)".into(),
            is_virtual_cable: false,
            is_default_output: true,
        }];
        assert_eq!(
            select_mic_output_name(&speakers_only, None),
            MicSelection::NotFound
        );

        let with_vbcable = vec![
            MicOutputDevice {
                name: "Speakers (Realtek)".into(),
                is_virtual_cable: false,
                is_default_output: true,
            },
            MicOutputDevice {
                name: "CABLE Input (VB-Audio Virtual Cable)".into(),
                is_virtual_cable: true,
                is_default_output: false,
            },
        ];
        assert_eq!(
            select_mic_output_name(&with_vbcable, None),
            MicSelection::Selected("CABLE Input (VB-Audio Virtual Cable)".into())
        );

        let vbcable_as_default = vec![MicOutputDevice {
            name: "CABLE Input (VB-Audio Virtual Cable)".into(),
            is_virtual_cable: true,
            is_default_output: true,
        }];
        assert_eq!(
            select_mic_output_name(&vbcable_as_default, None),
            MicSelection::BlockedDefaultOutput("CABLE Input (VB-Audio Virtual Cable)".into())
        );
    }

    #[test]
    fn mic_ring_prebuffers_silences_on_timeout_and_resamples() {
        let t0 = Instant::now();
        let mut ring = MicRing::new();
        let one_chunk: Vec<u8> = (0..960).flat_map(|_| 16384i16.to_le_bytes()).collect();

        // First two 20ms chunks (40ms) are still below 60ms prebuffer -> silence.
        ring.push_pcm16_le(&one_chunk, t0);
        ring.push_pcm16_le(&one_chunk, t0 + Duration::from_millis(20));
        let mut out = vec![0.0f32; 8];
        ring.fill_interleaved_f32(&mut out, 2, 48_000, t0 + Duration::from_millis(20));
        assert!(out.iter().all(|&v| v == 0.0));

        // Third 20ms chunk reaches 60ms -> stereo L/R receives 0.5.
        ring.push_pcm16_le(&one_chunk, t0 + Duration::from_millis(40));
        ring.fill_interleaved_f32(&mut out, 2, 48_000, t0 + Duration::from_millis(40));
        assert!(out.iter().all(|&v| (v - 0.5).abs() < 0.001));

        // 44.1kHz resampling produces non-zero smooth samples (i16 & u16).
        let mut resampled = vec![0i16; 8];
        ring.fill_interleaved_i16(&mut resampled, 2, 44_100, t0 + Duration::from_millis(45));
        assert!(resampled.iter().all(|&v| (v - 16384).abs() <= 2));
        let mut resampled_u16 = vec![0u16; 8];
        ring.fill_interleaved_u16(
            &mut resampled_u16,
            2,
            44_100,
            t0 + Duration::from_millis(46),
        );
        assert!(resampled_u16.iter().all(|&v| v.abs_diff(49152) <= 2));

        // After >= 350ms with no new packets -> silence and buffer reset.
        let mut after_timeout = vec![1.0f32; 8];
        ring.fill_interleaved_f32(
            &mut after_timeout,
            2,
            48_000,
            t0 + Duration::from_millis(400),
        );
        assert!(after_timeout.iter().all(|&v| v == 0.0));
        assert!(ring.buf.is_empty());
    }

    #[test]
    fn mic_ring_handles_100ms_ios_tap_bursts_without_underrun() {
        let t0 = Instant::now();
        let mut ring = MicRing::new();
        let chunk: Vec<u8> = (0..960).flat_map(|_| 8192i16.to_le_bytes()).collect();
        // Simulate 3 bursts of 5x20ms (100ms) arriving every 100ms while draining 480 samples (10ms) every 10ms.
        for burst in 0..3 {
            let burst_time = t0 + Duration::from_millis(burst * 100);
            for _ in 0..5 {
                ring.push_pcm16_le(&chunk, burst_time);
            }
            for step in 0..10 {
                let mut out = vec![0.0f32; 480 * 2];
                ring.fill_interleaved_f32(
                    &mut out,
                    2,
                    48_000,
                    burst_time + Duration::from_millis(step * 10),
                );
                assert!(
                    out.iter().all(|&v| (v - 0.25).abs() < 0.001),
                    "underrun at burst={burst} step={step}"
                );
            }
        }
    }

    #[test]
    fn mic_ring_bounds_overflow_latency() {
        let t0 = Instant::now();
        let mut ring = MicRing::new();
        let chunk: Vec<u8> = (0..960).flat_map(|i| (i as i16).to_le_bytes()).collect();
        for n in 0..10 {
            ring.push_pcm16_le(&chunk, t0 + Duration::from_millis(n * 20));
        }
        assert!(ring.buf.len() <= MIC_RING_CAPACITY);
    }
}

#[test]
fn mic_packet_is_exactly_one_20ms_mono_chunk() {
    let mut packet = b"MIC1\x80\xbb\0\0\x01\0\x01\0".to_vec();
    packet.resize(1932, 0);
    assert_eq!(mic_pcm(&packet).unwrap().len(), 1920);
    assert!(mic_pcm(&packet[..1931]).is_none());
    packet[8] = 2;
    assert!(mic_pcm(&packet).is_none());
    packet[8] = 1;
    packet[0] = b'A';
    assert!(mic_pcm(&packet).is_none());
}
