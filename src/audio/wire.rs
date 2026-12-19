use super::{AUDIO_HEADER_LEN, decode_pcm16_header};
use axum::body::Bytes;
use opus::{Application, Channels, Encoder};

/// One encoder per negotiated socket. AUD2 keeps the AUD1 header layout,
/// with format 2 and one raw 20 ms Opus packet after the header.
pub(crate) struct WireEncoder {
    active: Option<(Channels, Encoder)>,
}

impl WireEncoder {
    pub(crate) fn new() -> Self {
        Self { active: None }
    }

    pub(crate) fn encode(&mut self, packet: Bytes) -> Bytes {
        if let Some(encoded) = self.try_opus(&packet) {
            return encoded;
        }
        self.active = None;
        packet
    }

    fn try_opus(&mut self, packet: &[u8]) -> Option<Bytes> {
        let (48_000, count, pcm) = decode_pcm16_header(packet)? else {
            return None;
        };
        let channels = match count {
            1 => Channels::Mono,
            2 => Channels::Stereo,
            _ => return None,
        };
        if pcm.len() != 960 * usize::from(count) * 2 {
            return None;
        }
        if self.active.as_ref().is_none_or(|(c, _)| *c != channels) {
            let mut encoder = Encoder::new(48_000, channels, Application::Audio).ok()?;
            encoder.set_bitrate(opus::Bitrate::Bits(128_000)).ok()?;
            self.active = Some((channels, encoder));
        }
        let (_, encoder) = self.active.as_mut()?;
        let mut samples = [0i16; 1920];
        let input = &mut samples[..pcm.len() / 2];
        for (dst, bytes) in input.iter_mut().zip(pcm.as_chunks::<2>().0) {
            *dst = i16::from_le_bytes(*bytes);
        }
        let mut out = vec![0; AUDIO_HEADER_LEN + 1275];
        out[..4].copy_from_slice(b"AUD2");
        out[4..10].copy_from_slice(&packet[4..10]);
        out[10..12].copy_from_slice(&2u16.to_le_bytes());
        let size = encoder.encode(input, &mut out[AUDIO_HEADER_LEN..]).ok()?;
        out.truncate(AUDIO_HEADER_LEN + size);
        Some(out.into())
    }
}

#[cfg(test)]
mod tests {
    use crate::audio::{WireEncoder, encode_pcm16_packet};
    use opus::{Channels, Decoder};

    #[test]
    fn negotiated_audio_roundtrips_and_switches_formats() {
        let mut encoder = WireEncoder::new();
        for (count, channels) in [
            (1, Channels::Mono),
            (2, Channels::Stereo),
            (1, Channels::Mono),
        ] {
            let mut decoder = Decoder::new(48_000, channels).unwrap();
            let samples: Vec<_> = (0..960 * count)
                .map(|i| if i / count % 48 < 24 { 4000 } else { -4000 })
                .collect();
            let pcm = encode_pcm16_packet(48_000, count, &samples);
            for _ in 0..10 {
                let packet = encoder.encode(pcm.clone());
                assert_eq!(&packet[..8], b"AUD2\x80\xbb\0\0");
                assert_eq!(&packet[8..12], &[count as u8, 0, 2, 0]);
                assert!(packet.len() < pcm.len());
                let mut output = vec![0; samples.len()];
                assert_eq!(
                    decoder.decode(&packet[12..], &mut output, false).unwrap(),
                    960
                );
                assert!(output.iter().any(|s| s.unsigned_abs() > 500));
            }
        }
        for pcm in [
            encode_pcm16_packet(44_100, 1, &[0; 882]),
            encode_pcm16_packet(48_000, 3, &[0; 2880]),
            encode_pcm16_packet(48_000, 2, &[0; 1919]),
        ] {
            assert_eq!(encoder.encode(pcm.clone()), pcm);
        }
    }
}
