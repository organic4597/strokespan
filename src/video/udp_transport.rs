//! Encrypted, unreliable low-latency UDP video transport (SVU1 / UOK1).
//!
//! Uses ChaCha20-Poly1305 (`ring::aead`) with keys exchanged over the existing
//! TLS WebSocket control channel. Zero external dependencies.

use std::net::{Ipv4Addr, SocketAddr, UdpSocket};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use anyhow::{Result, ensure};
use ring::aead::{Aad, CHACHA20_POLY1305, LessSafeKey, Nonce, UnboundKey};
use ring::rand::{SecureRandom, SystemRandom};

pub const UDP_CANDIDATE_PORTS: [u16; 3] = [45903, 45904, 45905];
pub const UOK1_MAGIC: &[u8; 4] = b"UOK1";
pub const UOK1_LEN: usize = 47;
pub const UACT_MAGIC: &[u8; 4] = b"UACT";
pub const SVU1_MAGIC: &[u8; 4] = b"SVU1";
pub const UPRB_MAGIC: &[u8; 4] = b"UPRB";
pub const OUTER_LEN: usize = 12;
pub const INNER_LEN: usize = 24;
pub const TAG_LEN: usize = 16;
pub const MAX_DATAGRAM: usize = 1200;
pub const MAX_CHUNK: usize = MAX_DATAGRAM - OUTER_LEN - INNER_LEN - TAG_LEN; // 1148 bytes
pub const MAX_FRAGMENTS: usize = 512;
pub const PKT_SEQ_ROTATE_LIMIT: u32 = u32::MAX - 1024;
pub const NONCE_CLIENT_MASK: u32 = 0xFFFF_FFFF;
pub const PROBE_TIMEOUT: Duration = Duration::from_millis(3000);

/// Returns true when developer diagnostics should be active.
/// Enabled by default on beta builds or when `STROKESPAN_DEV=1`.
pub fn dev_mode_enabled() -> bool {
    if std::env::var_os("STROKESPAN_DEV").is_some_and(|v| v == "1") {
        return true;
    }
    env!("CARGO_PKG_VERSION").contains("beta")
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UdpOffer {
    pub port: u16,
    pub max_fec_parity: u8,
    pub epoch: u32,
    pub key: [u8; 32],
    pub nonce_salt: u32,
}

impl UdpOffer {
    pub fn generate(port: u16, epoch: u32) -> Result<Self> {
        let rng = SystemRandom::new();
        let mut key = [0u8; 32];
        let mut salt = [0u8; 4];
        rng.fill(&mut key)
            .map_err(|_| anyhow::anyhow!("udp key generation failed"))?;
        rng.fill(&mut salt)
            .map_err(|_| anyhow::anyhow!("udp nonce salt generation failed"))?;
        Ok(Self {
            port,
            max_fec_parity: 0, // v0.7.3-beta: reserved for v0.7.4-beta dynamic XOR FEC
            epoch,
            key,
            nonce_salt: u32::from_le_bytes(salt),
        })
    }

    pub fn encode(&self) -> [u8; UOK1_LEN] {
        let mut out = [0u8; UOK1_LEN];
        out[0..4].copy_from_slice(UOK1_MAGIC);
        out[4..6].copy_from_slice(&self.port.to_le_bytes());
        out[6] = self.max_fec_parity;
        out[7..11].copy_from_slice(&self.epoch.to_le_bytes());
        out[11..43].copy_from_slice(&self.key);
        out[43..47].copy_from_slice(&self.nonce_salt.to_le_bytes());
        out
    }

    pub fn decode(bytes: &[u8]) -> Option<Self> {
        if bytes.len() != UOK1_LEN || &bytes[0..4] != UOK1_MAGIC {
            return None;
        }
        let mut key = [0u8; 32];
        key.copy_from_slice(&bytes[11..43]);
        Some(Self {
            port: u16::from_le_bytes([bytes[4], bytes[5]]),
            max_fec_parity: bytes[6],
            epoch: u32::from_le_bytes([bytes[7], bytes[8], bytes[9], bytes[10]]),
            key,
            nonce_salt: u32::from_le_bytes([bytes[43], bytes[44], bytes[45], bytes[46]]),
        })
    }
}

impl Drop for UdpOffer {
    fn drop(&mut self) {
        self.key.fill(0);
    }
}

/// 64-packet sliding replay window that allows bounded reordering and rejects duplicates.
#[derive(Debug, Default)]
pub struct ReplayWindow {
    initialized: bool,
    highest: u32,
    mask: u64,
}

impl ReplayWindow {
    pub fn check_and_record(&mut self, seq: u32) -> bool {
        if !self.initialized {
            self.initialized = true;
            self.highest = seq;
            self.mask = 1;
            return true;
        }
        let diff = seq.wrapping_sub(self.highest) as i32;
        if diff > 0 {
            let shift = diff as u32;
            self.mask = if shift >= 64 {
                1
            } else {
                (self.mask << shift) | 1
            };
            self.highest = seq;
            true
        } else {
            let back = (-diff) as u32;
            if back >= 64 {
                return false;
            }
            let bit = 1u64 << back;
            if (self.mask & bit) != 0 {
                return false;
            }
            self.mask |= bit;
            true
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FragmentHeader {
    pub epoch: u32,
    pub pkt_seq: u32,
    pub frame_seq: u32,
    pub pts_us: u64,
    pub frag_idx: u16,
    pub frag_count: u16,
    pub flags: u8,
    pub codec: u8,
}

pub struct UdpCipher {
    key: LessSafeKey,
    nonce_salt: u32,
}

impl UdpCipher {
    pub fn new(raw_key: &[u8; 32], nonce_salt: u32) -> Result<Self> {
        let unbound = UnboundKey::new(&CHACHA20_POLY1305, raw_key)
            .map_err(|_| anyhow::anyhow!("invalid ChaCha20-Poly1305 key"))?;
        Ok(Self {
            key: LessSafeKey::new(unbound),
            nonce_salt,
        })
    }

    #[inline]
    fn nonce(salt: u32, epoch: u32, pkt_seq: u32) -> Nonce {
        let mut bytes = [0u8; 12];
        bytes[0..4].copy_from_slice(&salt.to_le_bytes());
        bytes[4..8].copy_from_slice(&epoch.to_le_bytes());
        bytes[8..12].copy_from_slice(&pkt_seq.to_le_bytes());
        Nonce::assume_unique_for_key(bytes)
    }

    #[inline]
    fn outer_header(magic: &[u8; 4], epoch: u32, pkt_seq: u32) -> [u8; OUTER_LEN] {
        let mut outer = [0u8; OUTER_LEN];
        outer[0..4].copy_from_slice(magic);
        outer[4..8].copy_from_slice(&epoch.to_le_bytes());
        outer[8..12].copy_from_slice(&pkt_seq.to_le_bytes());
        outer
    }

    /// Seals one SVU1 video fragment (PC -> iPad direction).
    pub fn seal_video(&self, hdr: &FragmentHeader, chunk: &[u8]) -> Result<Vec<u8>> {
        ensure!(chunk.len() <= MAX_CHUNK, "video chunk exceeds MTU budget");
        ensure!(
            hdr.frag_count >= 1 && usize::from(hdr.frag_count) <= MAX_FRAGMENTS,
            "invalid frag_count"
        );
        let outer = Self::outer_header(SVU1_MAGIC, hdr.epoch, hdr.pkt_seq);
        let mut in_out = Vec::with_capacity(OUTER_LEN + INNER_LEN + chunk.len() + TAG_LEN);
        in_out.extend_from_slice(&outer);
        in_out.extend_from_slice(&hdr.frame_seq.to_le_bytes());
        in_out.extend_from_slice(&hdr.pts_us.to_le_bytes());
        in_out.extend_from_slice(&hdr.frag_idx.to_le_bytes());
        in_out.extend_from_slice(&hdr.frag_count.to_le_bytes());
        in_out.push(hdr.flags);
        in_out.push(hdr.codec);
        in_out.extend_from_slice(&(chunk.len() as u16).to_le_bytes());
        in_out.extend_from_slice(&0u32.to_le_bytes());
        in_out.extend_from_slice(chunk);

        let nonce = Self::nonce(self.nonce_salt, hdr.epoch, hdr.pkt_seq);
        let tag = self
            .key
            .seal_in_place_separate_tag(nonce, Aad::from(&outer), &mut in_out[OUTER_LEN..])
            .map_err(|_| anyhow::anyhow!("AEAD seal failed"))?;
        in_out.extend_from_slice(tag.as_ref());
        Ok(in_out)
    }

    /// Opens one SVU1 video fragment (PC -> iPad direction).
    pub fn open_video(&self, packet: &[u8]) -> Result<(FragmentHeader, Vec<u8>)> {
        ensure!(
            packet.len() >= OUTER_LEN + INNER_LEN + TAG_LEN && packet.len() <= MAX_DATAGRAM,
            "invalid SVU1 packet size"
        );
        ensure!(&packet[0..4] == SVU1_MAGIC, "invalid SVU1 magic");
        let epoch = u32::from_le_bytes([packet[4], packet[5], packet[6], packet[7]]);
        let pkt_seq = u32::from_le_bytes([packet[8], packet[9], packet[10], packet[11]]);
        let mut buf = packet[OUTER_LEN..].to_vec();
        let nonce = Self::nonce(self.nonce_salt, epoch, pkt_seq);
        let plain = self
            .key
            .open_in_place(nonce, Aad::from(&packet[..OUTER_LEN]), &mut buf)
            .map_err(|_| anyhow::anyhow!("AEAD authentication failed"))?;
        ensure!(plain.len() >= INNER_LEN, "truncated inner header");
        let frame_seq = u32::from_le_bytes([plain[0], plain[1], plain[2], plain[3]]);
        let pts_us = u64::from_le_bytes([
            plain[4], plain[5], plain[6], plain[7], plain[8], plain[9], plain[10], plain[11],
        ]);
        let frag_idx = u16::from_le_bytes([plain[12], plain[13]]);
        let frag_count = u16::from_le_bytes([plain[14], plain[15]]);
        let flags = plain[16];
        let codec = plain[17];
        let payload_len = usize::from(u16::from_le_bytes([plain[18], plain[19]]));
        ensure!(
            frag_count >= 1 && usize::from(frag_count) <= MAX_FRAGMENTS,
            "invalid frag_count"
        );
        ensure!(
            INNER_LEN + payload_len == plain.len() && payload_len <= MAX_CHUNK,
            "payload length mismatch"
        );
        let hdr = FragmentHeader {
            epoch,
            pkt_seq,
            frame_seq,
            pts_us,
            frag_idx,
            frag_count,
            flags,
            codec,
        };
        Ok((hdr, plain[INNER_LEN..INNER_LEN + payload_len].to_vec()))
    }

    /// Seals an encrypted UPRB probe (iPad -> PC direction, inverted nonce salt).
    pub fn seal_probe(&self, epoch: u32, pkt_seq: u32) -> Result<Vec<u8>> {
        let outer = Self::outer_header(UPRB_MAGIC, epoch, pkt_seq);
        let mut out = Vec::with_capacity(OUTER_LEN + 4 + TAG_LEN);
        out.extend_from_slice(&outer);
        out.extend_from_slice(UPRB_MAGIC);
        let nonce = Self::nonce(self.nonce_salt ^ NONCE_CLIENT_MASK, epoch, pkt_seq);
        let tag = self
            .key
            .seal_in_place_separate_tag(nonce, Aad::from(&outer), &mut out[OUTER_LEN..])
            .map_err(|_| anyhow::anyhow!("probe seal failed"))?;
        out.extend_from_slice(tag.as_ref());
        Ok(out)
    }

    /// Opens an encrypted UPRB probe (iPad -> PC direction, inverted nonce salt).
    pub fn open_probe(&self, packet: &[u8]) -> Result<(u32, u32)> {
        ensure!(
            packet.len() == OUTER_LEN + 4 + TAG_LEN && &packet[0..4] == UPRB_MAGIC,
            "invalid probe packet"
        );
        let epoch = u32::from_le_bytes([packet[4], packet[5], packet[6], packet[7]]);
        let pkt_seq = u32::from_le_bytes([packet[8], packet[9], packet[10], packet[11]]);
        let mut buf = packet[OUTER_LEN..].to_vec();
        let nonce = Self::nonce(self.nonce_salt ^ NONCE_CLIENT_MASK, epoch, pkt_seq);
        let plain = self
            .key
            .open_in_place(nonce, Aad::from(&packet[..OUTER_LEN]), &mut buf)
            .map_err(|_| anyhow::anyhow!("probe authentication failed"))?;
        ensure!(plain == UPRB_MAGIC, "unexpected probe body");
        Ok((epoch, pkt_seq))
    }
}

/// Attempts to bind the first available candidate UDP port on `bind_ip`.
pub fn bind_candidate(bind_ip: Ipv4Addr) -> Option<(UdpSocket, u16)> {
    for port in UDP_CANDIDATE_PORTS {
        let addr = SocketAddr::from((bind_ip, port));
        if let Ok(socket) = UdpSocket::bind(addr) {
            let _ = socket.set_nonblocking(true);
            return Some((socket, port));
        }
    }
    None
}

/// Splits and seals a VID1-format frame (starting after the 17B VID1 header) into MTU-safe SVU1 datagrams.
#[allow(clippy::too_many_arguments)]
pub fn packetize_frame(
    cipher: &UdpCipher,
    epoch: u32,
    next_pkt_seq: &mut u32,
    frame_seq: u32,
    pts_us: u64,
    flags: u8,
    codec: u8,
    payload: &[u8],
) -> Result<Vec<Vec<u8>>> {
    ensure!(!payload.is_empty(), "empty UDP video payload");
    let frag_count = payload.len().div_ceil(MAX_CHUNK);
    ensure!(
        frag_count <= MAX_FRAGMENTS,
        "video frame exceeds max UDP fragments ({frag_count} > {MAX_FRAGMENTS})"
    );
    ensure!(
        next_pkt_seq.saturating_add(frag_count as u32) < PKT_SEQ_ROTATE_LIMIT,
        "UDP packet sequence nearing wrap limit"
    );
    let mut datagrams = Vec::with_capacity(frag_count);
    for (idx, chunk) in payload.chunks(MAX_CHUNK).enumerate() {
        let pkt_seq = *next_pkt_seq;
        *next_pkt_seq = next_pkt_seq.wrapping_add(1);
        let hdr = FragmentHeader {
            epoch,
            pkt_seq,
            frame_seq,
            pts_us,
            frag_idx: idx as u16,
            frag_count: frag_count as u16,
            flags,
            codec,
        };
        datagrams.push(cipher.seal_video(&hdr, chunk)?);
    }
    Ok(datagrams)
}

/// Sends packetized datagrams with gentle micro-burst pacing (groups of 4 packets).
pub fn send_paced(
    socket: &UdpSocket,
    peer: SocketAddr,
    datagrams: &[Vec<u8>],
    interval: Duration,
) -> Result<()> {
    const GROUP: usize = 4;
    let total = datagrams.len();
    let window = interval.mul_f32(0.6).min(Duration::from_millis(8));
    let groups = total.div_ceil(GROUP);
    let gap = if groups > 1 {
        window / (groups as u32)
    } else {
        Duration::ZERO
    };
    let start = Instant::now();
    for (g, batch) in datagrams.chunks(GROUP).enumerate() {
        for pkt in batch {
            socket.send_to(pkt, peer)?;
        }
        if g + 1 < groups && !gap.is_zero() {
            let target = start + gap * ((g + 1) as u32);
            if let Some(wait) = target.checked_duration_since(Instant::now()) {
                std::thread::sleep(wait);
            }
        }
    }
    Ok(())
}

/// Thread-safe counters for PC developer diagnostics mode (zero hot-path I/O).
#[derive(Default)]
pub struct UdpDevStats {
    pub active: AtomicBool,
    pub port: AtomicU32,
    pub epoch: AtomicU32,
    pub tx_frames: AtomicU64,
    pub tx_pkts: AtomicU64,
    pub tx_bytes: AtomicU64,
    pub aead_fail: AtomicU64,
    pub replay_drop: AtomicU64,
    pub loss_permille: AtomicU32,
    pub jitter_ms: AtomicU32,
    pub rx_fps: AtomicU32,
}

impl UdpDevStats {
    pub fn record_stats_cmd(&self, text: &str) -> bool {
        let Some(rest) = text.strip_prefix("video:udp:stats:") else {
            return false;
        };
        let mut parts = rest.split(":");
        let (Some(loss), Some(jitter), Some(fps)) = (
            parts.next().and_then(|s| s.parse::<u32>().ok()),
            parts.next().and_then(|s| s.parse::<u32>().ok()),
            parts.next().and_then(|s| s.parse::<u32>().ok()),
        ) else {
            return false;
        };
        self.loss_permille.store(loss.min(1000), Ordering::Relaxed);
        self.jitter_ms.store(jitter.min(10_000), Ordering::Relaxed);
        self.rx_fps.store(fps.min(240), Ordering::Relaxed);
        true
    }

    pub fn summary(&self) -> String {
        format!(
            "udp_active={} port={} epoch={} tx_frames={} tx_pkts={} tx_bytes={} loss_pm={} jitter_ms={} rx_fps={} aead_fail={} replay_drop={}",
            self.active.load(Ordering::Relaxed),
            self.port.load(Ordering::Relaxed),
            self.epoch.load(Ordering::Relaxed),
            self.tx_frames.load(Ordering::Relaxed),
            self.tx_pkts.load(Ordering::Relaxed),
            self.tx_bytes.load(Ordering::Relaxed),
            self.loss_permille.load(Ordering::Relaxed),
            self.jitter_ms.load(Ordering::Relaxed),
            self.rx_fps.load(Ordering::Relaxed),
            self.aead_fail.load(Ordering::Relaxed),
            self.replay_drop.load(Ordering::Relaxed),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uok1_roundtrip_and_length_47() {
        let offer = UdpOffer::generate(45903, 7).unwrap();
        let enc = offer.encode();
        assert_eq!(enc.len(), 47);
        let dec = UdpOffer::decode(&enc).unwrap();
        assert_eq!(dec, offer);
        assert!(UdpOffer::decode(&enc[..46]).is_none());
        let mut bad = enc;
        bad[0] = b"X"[0];
        assert!(UdpOffer::decode(&bad).is_none());
    }

    #[test]
    fn svu1_seal_open_roundtrip_and_tamper_rejected() {
        let offer = UdpOffer::generate(45904, 3).unwrap();
        let cipher = UdpCipher::new(&offer.key, offer.nonce_salt).unwrap();
        let hdr = FragmentHeader {
            epoch: 3,
            pkt_seq: 42,
            frame_seq: 99,
            pts_us: 123_456,
            frag_idx: 1,
            frag_count: 5,
            flags: 7,
            codec: 1,
        };
        let payload = vec![0xABu8; 900];
        let sealed = cipher.seal_video(&hdr, &payload).unwrap();
        assert!(sealed.len() <= MAX_DATAGRAM);
        let (opened_hdr, opened_payload) = cipher.open_video(&sealed).unwrap();
        assert_eq!(opened_hdr, hdr);
        assert_eq!(opened_payload, payload);

        // Tamper 1 bit in outer AAD header -> must reject
        let mut tampered = sealed.clone();
        tampered[11] ^= 1;
        assert!(cipher.open_video(&tampered).is_err());

        // Tamper 1 bit in ciphertext -> must reject
        let mut tampered2 = sealed;
        tampered2[20] ^= 1;
        assert!(cipher.open_video(&tampered2).is_err());
    }

    #[test]
    fn directional_nonce_separation_rejects_cross_direction() {
        let offer = UdpOffer::generate(45903, 1).unwrap();
        let cipher = UdpCipher::new(&offer.key, offer.nonce_salt).unwrap();
        let probe = cipher.seal_probe(1, 0).unwrap();
        assert_eq!(cipher.open_probe(&probe).unwrap(), (1, 0));
        // Wrong salt cannot authenticate probe
        let other = UdpCipher::new(&offer.key, offer.nonce_salt ^ NONCE_CLIENT_MASK).unwrap();
        assert!(other.open_probe(&probe).is_err());
    }

    #[test]
    fn replay_window_handles_reorder_duplicates_and_stale() {
        let mut win = ReplayWindow::default();
        assert!(win.check_and_record(10));
        assert!(!win.check_and_record(10)); // duplicate
        assert!(win.check_and_record(12));
        assert!(win.check_and_record(11)); // out of order within window
        assert!(!win.check_and_record(11)); // duplicate after reorder
        assert!(win.check_and_record(100));
        assert!(!win.check_and_record(30)); // older than 64 packets
        assert!(win.check_and_record(99));
    }

    #[test]
    fn packetize_respects_mtu_1200_and_max_fragments() {
        let offer = UdpOffer::generate(45905, 1).unwrap();
        let cipher = UdpCipher::new(&offer.key, offer.nonce_salt).unwrap();
        let big = vec![0x5Au8; 50_000];
        let mut seq = 10u32;
        let pkts = packetize_frame(&cipher, 1, &mut seq, 5, 1000, 1, 0, &big).unwrap();
        assert_eq!(pkts.len(), 50_000usize.div_ceil(MAX_CHUNK));
        assert_eq!(seq, 10 + pkts.len() as u32);
        for pkt in &pkts {
            assert!(pkt.len() <= MAX_DATAGRAM);
        }
        // Oversized (>512 fragments) must reject
        let huge = vec![0u8; MAX_CHUNK * (MAX_FRAGMENTS + 1)];
        assert!(packetize_frame(&cipher, 1, &mut seq, 6, 2000, 1, 0, &huge).is_err());
    }

    #[test]
    fn packetize_rejects_pkt_seq_wrap() {
        let offer = UdpOffer::generate(45903, 1).unwrap();
        let cipher = UdpCipher::new(&offer.key, offer.nonce_salt).unwrap();
        let mut seq = PKT_SEQ_ROTATE_LIMIT;
        assert!(packetize_frame(&cipher, 1, &mut seq, 1, 0, 1, 0, &[1, 2, 3]).is_err());
    }

    #[test]
    fn bind_candidate_returns_port_from_list() {
        if let Some((_sock, port)) = bind_candidate(Ipv4Addr::LOCALHOST) {
            assert!(UDP_CANDIDATE_PORTS.contains(&port));
        }
    }

    #[test]
    fn dev_stats_parses_feedback_command() {
        let stats = UdpDevStats::default();
        assert!(stats.record_stats_cmd("video:udp:stats:12:8:60"));
        assert_eq!(stats.loss_permille.load(Ordering::Relaxed), 12);
        assert_eq!(stats.jitter_ms.load(Ordering::Relaxed), 8);
        assert_eq!(stats.rx_fps.load(Ordering::Relaxed), 60);
        assert!(!stats.record_stats_cmd("video:udp:stats:bad"));
    }
}
