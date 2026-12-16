use std::fs;
use std::io;
use std::net::{IpAddr, Ipv4Addr};
use std::path::Path;

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};

use crate::identity;

pub const DEFAULT_CENTER_ORIGIN: &str = "https://strokespan.pyochang.online";
pub const DEFAULT_LISTEN_PORT: u16 = 45902;
pub const MIN_FPS: u32 = 24;
pub const MAX_FPS: u32 = 60;
pub const MIN_MAX_DIM: u32 = 640;
pub const MAX_MAX_DIM: u32 = 2560;
pub const MIN_JPEG_QUALITY: u8 = 40;
pub const MAX_JPEG_QUALITY: u8 = 95;

const FILE: &str = "profile.json";

/// Non-secret host configuration persisted alongside DPAPI identity.bin.
/// Passwords, host tokens, refresh tokens, and private keys must never be stored here.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum QualityPreset {
    Fast,
    #[default]
    Balanced,
    High,
    Ultra,
}

impl QualityPreset {
    pub const ALL: [Self; 4] = [Self::Fast, Self::Balanced, Self::High, Self::Ultra];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Fast => "빠름",
            Self::Balanced => "보통",
            Self::High => "좋음",
            Self::Ultra => "고화질",
        }
    }

    pub const fn summary(self) -> &'static str {
        match self {
            Self::Fast => "1280px · 품질 65 · 고속 스케일링 · 4:2:0 (최대 FPS 우선)",
            Self::Balanced => "1600px · 품질 78 · 고속 스케일링 · 4:2:0 (60Hz 부드러운 균형)",
            Self::High => "1920px · 품질 86 · 보간(HALFTONE) · 4:4:4 (선명한 텍스트)",
            Self::Ultra => "2560px · 품질 92 · 보간/1:1 원본 · 4:4:4 (QHD 고화질)",
        }
    }

    pub const fn use_halftone(self) -> bool {
        matches!(self, Self::High | Self::Ultra)
    }

    pub const fn use_444(self) -> bool {
        matches!(self, Self::High | Self::Ultra)
    }

    pub fn apply_to(self, profile: &mut Profile) {
        profile.quality_preset = self;
        match self {
            Self::Fast => {
                profile.fps = 60;
                profile.max_dim = 1280;
                profile.jpeg_quality = 65;
            }
            Self::Balanced => {
                profile.fps = 60;
                profile.max_dim = 1600;
                profile.jpeg_quality = 78;
            }
            Self::High => {
                profile.fps = 60;
                profile.max_dim = 1920;
                profile.jpeg_quality = 86;
            }
            Self::Ultra => {
                profile.fps = 60;
                profile.max_dim = 2560;
                profile.jpeg_quality = 92;
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Profile {
    pub center_origin: String,
    pub account: String,
    pub device_name: String,
    pub listen_ip: Option<String>,
    pub listen_port: u16,
    pub monitor_index: usize,
    pub fps: u32,
    pub max_dim: u32,
    pub jpeg_quality: u8,
    pub minimize_to_tray: bool,
    #[serde(default = "default_true")]
    pub audio_mirror: bool,
    #[serde(default = "default_true")]
    pub mic_input_enabled: bool,
    #[serde(default)]
    pub mic_output_device: Option<String>,
    #[serde(default)]
    pub quality_preset: QualityPreset,
}

fn default_true() -> bool {
    true
}

impl Default for Profile {
    fn default() -> Self {
        Self {
            center_origin: DEFAULT_CENTER_ORIGIN.to_string(),
            account: String::new(),
            device_name: String::new(),
            listen_ip: None,
            listen_port: DEFAULT_LISTEN_PORT,
            monitor_index: 0,
            fps: 60,
            max_dim: 1600,
            jpeg_quality: 75,
            minimize_to_tray: true,
            audio_mirror: true,
            mic_input_enabled: true,
            mic_output_device: None,
            quality_preset: QualityPreset::Balanced,
        }
    }
}

/// High-level lifecycle state displayed by the host GUI and driven by the host controller.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HostPhase {
    Stopped,
    Preparing,
    PendingApproval { code: String, expires_at_unix: u64 },
    WaitingForIpad,
    Connected { peer: Option<String> },
    RetryingNetwork { reason: String },
    ReauthRequired { reason: String },
    Error { message: String },
}

impl Profile {
    pub fn load(dir: &Path) -> Result<Option<Self>> {
        let path = dir.join(FILE);
        let raw = match fs::read(&path) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => {
                return Err(error).with_context(|| format!("read {}", path.display()));
            }
        };
        let mut profile: Self = serde_json::from_slice(&raw)
            .with_context(|| format!("profile file is corrupt: {}", path.display()))?;
        profile.validate()?;
        profile.center_origin = normalize_origin(&profile.center_origin)?;
        Ok(Some(profile))
    }

    pub fn save(&self, dir: &Path) -> Result<()> {
        let mut normalized = self.clone();
        normalized.validate()?;
        normalized.center_origin = normalize_origin(&normalized.center_origin)?;
        normalized.mic_output_device = normalized
            .mic_output_device
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        fs::create_dir_all(dir).with_context(|| format!("create {}", dir.display()))?;
        let bytes = serde_json::to_vec_pretty(&normalized)?;
        identity::write_atomic(&dir.join(FILE), &bytes)
    }

    pub fn validate(&self) -> Result<()> {
        let _ = normalize_origin(&self.center_origin)?;
        if self.listen_port == 0 {
            bail!("listen port must be between 1 and 65535");
        }
        if let Some(ip) = &self.listen_ip {
            let trimmed = ip.trim();
            if !trimmed.is_empty() {
                validate_listen_ip(trimmed)?;
            }
        }
        if !(MIN_FPS..=MAX_FPS).contains(&self.fps) {
            bail!("fps must be between {MIN_FPS} and {MAX_FPS}");
        }
        if !(MIN_MAX_DIM..=MAX_MAX_DIM).contains(&self.max_dim) {
            bail!("max_dim must be between {MIN_MAX_DIM} and {MAX_MAX_DIM}");
        }
        if !(MIN_JPEG_QUALITY..=MAX_JPEG_QUALITY).contains(&self.jpeg_quality) {
            bail!("jpeg_quality must be between {MIN_JPEG_QUALITY} and {MAX_JPEG_QUALITY}");
        }
        Ok(())
    }
}

/// Normalizes a center origin to `scheme://host[:port]` without trailing slashes, paths, or credentials.
pub fn normalize_origin(raw: &str) -> Result<String> {
    let trimmed = raw.trim().trim_end_matches('/');
    let url = reqwest::Url::parse(trimmed).with_context(|| format!("invalid center URL: {raw}"))?;
    match url.scheme() {
        "https" | "http" => {}
        other => bail!("unsupported center URL scheme: {other}"),
    }
    if !url.username().is_empty() || url.password().is_some() {
        bail!("center URL must not contain credentials");
    }
    let host = url.host_str().context("center URL is missing a host")?;
    if url.path() != "/" && !url.path().is_empty() {
        bail!("center URL must be an origin without a path");
    }
    if url.query().is_some() || url.fragment().is_some() {
        bail!("center URL must not contain a query or fragment");
    }
    let mut normalized = format!("{}://{}", url.scheme(), host.to_ascii_lowercase());
    if let Some(port) = url.port() {
        normalized.push_str(&format!(":{port}"));
    }
    Ok(normalized)
}

/// Validates a host listen IPv4 address. Rejects unspecified (0.0.0.0), multicast, broadcast, and public IPs.
pub fn validate_listen_ip(raw: &str) -> Result<Ipv4Addr> {
    let parsed: IpAddr = raw
        .trim()
        .parse()
        .with_context(|| format!("invalid IP address: {raw}"))?;
    let IpAddr::V4(v4) = parsed else {
        bail!("listen address must be an IPv4 address");
    };
    if v4.is_unspecified() {
        bail!("0.0.0.0 cannot be advertised as a host address");
    }
    if !is_allowed_private_ipv4(v4) {
        bail!(
            "listen address {v4} must be a private LAN, Tailscale, link-local, or loopback IPv4 address"
        );
    }
    Ok(v4)
}

pub fn is_allowed_private_ipv4(v4: Ipv4Addr) -> bool {
    let [a, b, _, _] = v4.octets();
    v4.is_private()
        || v4.is_loopback()
        || v4.is_link_local()
        // RFC 6598 CGNAT / Tailscale 100.64.0.0/10
        || (a == 100 && (64..=127).contains(&b))
}
