//! Low-latency PC-to-iPad audio mirroring packets (`AUD1`) and Windows WASAPI loopback capture.

use axum::body::Bytes;
use tokio::sync::mpsc;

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
pub fn spawn_loopback_capture(tx: mpsc::Sender<Bytes>) -> Option<AudioCaptureGuard> {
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

#[cfg(windows)]
fn run_wasapi_loopback(tx: mpsc::Sender<Bytes>, stop_rx: std::sync::mpsc::Receiver<()>) {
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
                                let pkt = encode_pcm16_packet(sample_rate, channels, &acc);
                                let _ = tx.try_send(pkt);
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
                                let pkt = encode_pcm16_packet(sample_rate, channels, &acc);
                                let _ = tx.try_send(pkt);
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
                            let pkt = encode_pcm16_packet(sample_rate, channels, &acc);
                            let _ = tx.try_send(pkt);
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
pub fn spawn_loopback_capture(_tx: mpsc::Sender<Bytes>) -> Option<AudioCaptureGuard> {
    None
}

pub(crate) const MIC_SIZE: usize = 1932;
fn mic_pcm(packet: &[u8]) -> Option<&[u8]> {
    if packet.len() != MIC_SIZE {
        return None;
    }
    packet.strip_prefix(b"MIC1\x80\xbb\0\0\x01\0\x01\0")
}
pub(crate) struct Microphone(Option<std::fs::File>);
impl Microphone {
    pub(crate) async fn open(offered: bool) -> Self {
        if !offered {
            return Self(None);
        }
        Self(
            tokio::task::spawn_blocking(|| crate::broker::open(true))
                .await
                .ok()
                .flatten(),
        )
    }
    pub(crate) fn ready(&self) -> bool {
        self.0.is_some()
    }
    pub(crate) fn accept(&mut self, data: &[u8]) -> bool {
        use std::io::Write;
        let Some(pcm) = mic_pcm(data) else {
            return false;
        };
        self.0
            .as_mut()
            .is_some_and(|pipe| pipe.write(pcm).ok() == Some(pcm.len()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
