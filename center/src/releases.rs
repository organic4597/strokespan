use std::{
    collections::HashMap,
    io::Read,
    path::{Path, PathBuf},
    sync::Arc,
    time::SystemTime,
};

use axum::{
    Json, Router,
    extract::{Path as UrlPath, State},
    http::{HeaderMap, StatusCode, header},
    response::{Html, IntoResponse, Response},
    routing::get,
};
use ring::digest::{Context, SHA256};
use serde::{Deserialize, Serialize};
use tokio_util::io::ReaderStream;

#[derive(Clone, Default)]
pub struct ReleaseCatalog {
    dir: Option<PathBuf>,
    cache: Arc<tokio::sync::Mutex<Option<CachedManifest>>>,
}

struct CachedManifest {
    files: Vec<Option<FileStamp>>,
    manifest: ReleaseManifest,
}

#[derive(PartialEq)]
struct FileStamp {
    size: u64,
    modified: SystemTime,
    #[cfg(unix)]
    inode: u64,
}

#[derive(Default, Deserialize)]
struct StoredReleaseMeta {
    version: Option<String>,
    published_at: Option<String>,
    notes: Option<String>,
    ipa_version: Option<String>,
    ipa_build: Option<i64>,
    ipa_protocol: Option<i64>,
}

#[derive(Clone, Serialize)]
pub struct ReleaseManifest {
    pub version: String,
    pub published_at: Option<String>,
    pub notes: String,
    pub center_origin: String,
    pub assets: Vec<ReleaseAsset>,
    pub checksums_url: Option<String>,
}

#[derive(Clone, Serialize)]
pub struct ReleaseAsset {
    pub id: &'static str,
    pub filename: &'static str,
    pub title: &'static str,
    pub badge: &'static str,
    pub description: &'static str,
    pub available: bool,
    pub size_bytes: Option<u64>,
    pub size_human: Option<String>,
    pub sha256: Option<String>,
    pub download_url: String,
    pub install_url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub build: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub protocol: Option<i64>,
}

struct KnownArtifact {
    id: &'static str,
    filename: &'static str,
    title: &'static str,
    badge: &'static str,
    description: &'static str,
    content_type: &'static str,
    is_ipad_ipa: bool,
}

const CLIENT_ARTIFACTS: &[KnownArtifact] = &[
    KnownArtifact {
        id: "ipad",
        filename: "StrokeSpan-iPad.ipa",
        title: "iPadOS 클라이언트 (.ipa)",
        badge: "iPadOS 16.0+ · TrollStore",
        description: "Apple Pencil 필압·기울기 전송 및 직접 연결 클라이언트. TrollStore 2.1.1로 설치합니다 (iPadOS 16.5 검증).",
        content_type: "application/octet-stream",
        is_ipad_ipa: true,
    },
    KnownArtifact {
        id: "windows-x64",
        filename: "strokespan-windows-x64.zip",
        title: "Windows 데스크톱 호스트",
        badge: "Windows 10 / 11 · x64",
        description: "단일 실행 파일(pencil-display.exe). 하드웨어 H.264/HEVC(D3D11/MF) + DXGI 병렬 JPEG 자동 폴백, Windows 합성 펜 입력, 오디오 미러링 및 VB-CABLE 마이크 연동을 지원합니다.",
        content_type: "application/zip",
        is_ipad_ipa: false,
    },
    KnownArtifact {
        id: "macos-arm64",
        filename: "strokespan-macos-arm64.dmg",
        title: "macOS 호스트 (Apple Silicon)",
        badge: "macOS · Apple Silicon (M1–M4) · DMG",
        description: "Apple Silicon(arm64) Mac용 StrokeSpan.app 디스크 이미지(.dmg)입니다. 응용 프로그램 폴더로 끌어다 설치하세요.",
        content_type: "application/x-apple-diskimage",
        is_ipad_ipa: false,
    },
];

const CHECKSUM_FILENAME: &str = "SHA256SUMS.txt";

const DESKTOP_ICON_PNG: &[u8] = include_bytes!("../../assets/desktop-icon.png");
const IPAD_ICON_PNG: &[u8] = include_bytes!("../../assets/ipad-icon.png");
const HERO_BANNER_JPG: &[u8] = include_bytes!("../../assets/github-banner.jpg");

pub fn router(catalog: ReleaseCatalog) -> Router {
    Router::new()
        .route("/", get(release_page))
        .route("/releases", get(release_page))
        .route("/api/releases/latest", get(release_manifest_json))
        .route("/downloads/{file}", get(download_artifact))
        .route("/assets/icon.png", get(serve_desktop_icon))
        .route("/assets/ipad-icon.png", get(serve_ipad_icon))
        .route("/assets/hero-banner.jpg", get(serve_hero_banner))
        .with_state(catalog)
}

async fn serve_desktop_icon() -> impl IntoResponse {
    (
        [
            (header::CONTENT_TYPE, "image/png"),
            (header::CACHE_CONTROL, "public, max-age=86400"),
        ],
        DESKTOP_ICON_PNG,
    )
}

async fn serve_ipad_icon() -> impl IntoResponse {
    (
        [
            (header::CONTENT_TYPE, "image/png"),
            (header::CACHE_CONTROL, "public, max-age=86400"),
        ],
        IPAD_ICON_PNG,
    )
}

async fn serve_hero_banner() -> impl IntoResponse {
    (
        [
            (header::CONTENT_TYPE, "image/jpeg"),
            (header::CACHE_CONTROL, "public, max-age=86400"),
        ],
        HERO_BANNER_JPG,
    )
}

impl ReleaseCatalog {
    pub fn new(dir: Option<PathBuf>) -> Self {
        Self {
            dir,
            ..Self::default()
        }
    }

    fn stamps(&self) -> Vec<Option<FileStamp>> {
        CLIENT_ARTIFACTS
            .iter()
            .map(|a| a.filename)
            .chain(["release.json", CHECKSUM_FILENAME])
            .map(|name| {
                let meta = self.dir.as_ref()?.join(name).metadata().ok()?;
                Some(FileStamp {
                    size: meta.len(),
                    modified: meta.modified().ok()?,
                    #[cfg(unix)]
                    inode: std::os::unix::fs::MetadataExt::ino(&meta),
                })
            })
            .collect()
    }

    async fn manifest(self, headers: &HeaderMap) -> Result<ReleaseManifest, StatusCode> {
        let origin = infer_origin(headers);
        // Queue concurrent misses before entering the blocking pool.
        let mut cache = self.cache.clone().lock_owned().await;
        let manifest = tokio::task::spawn_blocking(move || {
            let files = self.stamps();
            if let Some(hit) = cache.as_ref()
                && hit.files == files
            {
                return hit.manifest.clone();
            }
            let manifest = self.read_manifest();
            if files == self.stamps() {
                *cache = Some(CachedManifest {
                    files,
                    manifest: manifest.clone(),
                });
            }
            manifest
        })
        .await
        .map_err(|_| {
            eprintln!("center: release manifest worker failed");
            StatusCode::INTERNAL_SERVER_ERROR
        })?;
        Ok(manifest.with_origin(origin))
    }

    pub fn build_manifest(&self, headers: &HeaderMap) -> ReleaseManifest {
        self.read_manifest().with_origin(infer_origin(headers))
    }

    fn read_manifest(&self) -> ReleaseManifest {
        let meta = self.read_meta();
        let checksum_map = self.read_checksums();

        let assets = CLIENT_ARTIFACTS
            .iter()
            .map(|spec| {
                let file_info = self
                    .dir
                    .as_deref()
                    .and_then(|dir| inspect_file(&dir.join(spec.filename), &checksum_map));
                let available = file_info.is_some();
                let (size_bytes, sha256) = match file_info {
                    Some((size, hash)) => (Some(size), Some(hash)),
                    None => (None, None),
                };
                let download_url = format!("/downloads/{}", spec.filename);
                let ipad = spec.is_ipad_ipa.then_some(&meta);
                ReleaseAsset {
                    id: spec.id,
                    filename: spec.filename,
                    title: spec.title,
                    badge: spec.badge,
                    description: spec.description,
                    available,
                    size_bytes,
                    size_human: size_bytes.map(format_size),
                    sha256,
                    download_url,
                    install_url: None,
                    version: ipad.and_then(|m| m.ipa_version.clone()),
                    build: ipad.and_then(|m| m.ipa_build),
                    protocol: ipad.and_then(|m| m.ipa_protocol),
                }
            })
            .collect();

        let checksums_url = self
            .dir
            .as_deref()
            .filter(|dir| dir.join(CHECKSUM_FILENAME).is_file())
            .map(|_| format!("/downloads/{CHECKSUM_FILENAME}"));

        ReleaseManifest {
            version: meta.version
                .filter(|v| !v.trim().is_empty())
                .unwrap_or_else(|| format!("v{}", env!("CARGO_PKG_VERSION"))),
            published_at: meta.published_at.filter(|v| !v.trim().is_empty()),
            notes: meta.notes.filter(|v| !v.trim().is_empty()).unwrap_or_else(|| {
                "계정 로그인 센터 인증, 로컬 직접 스트리밍 및 USB 유선 연결을 포함한 배포본입니다.".to_owned()
            }),
            center_origin: "https://strokespan.pyochang.online".to_owned(),
            assets,
            checksums_url,
        }
    }

    fn read_meta(&self) -> StoredReleaseMeta {
        let Some(raw) = self.sidecar("release.json") else {
            return StoredReleaseMeta::default();
        };
        serde_json::from_str(&raw).unwrap_or_else(|err| {
            eprintln!(
                "center: release.json {:?} at line {}",
                err.classify(),
                err.line()
            );
            StoredReleaseMeta::default()
        })
    }

    fn sidecar(&self, name: &'static str) -> Option<String> {
        const LIMIT: u64 = 1024 * 1024;
        let path = self.dir.as_ref()?.join(name);
        let mut raw = String::new();
        match std::fs::File::open(path).and_then(|f| f.take(LIMIT + 1).read_to_string(&mut raw)) {
            Ok(n) if n as u64 <= LIMIT => Some(raw),
            Ok(_) => {
                eprintln!("center: {name} exceeds metadata limit");
                None
            }
            Err(err) => {
                log_io(name, &err);
                None
            }
        }
    }

    fn read_checksums(&self) -> HashMap<String, String> {
        let mut map = HashMap::new();
        let Some(raw) = self.sidecar(CHECKSUM_FILENAME) else {
            return map;
        };
        for line in raw.lines() {
            let mut parts = line.split_whitespace();
            if let (Some(sum), Some(name)) = (parts.next(), parts.next()) {
                let clean_name = name.trim_start_matches('*');
                if sum.len() == 64 && sum.bytes().all(|b| b.is_ascii_hexdigit()) {
                    map.insert(clean_name.to_owned(), sum.to_ascii_lowercase());
                }
            }
        }
        map
    }
}

impl ReleaseManifest {
    fn with_origin(mut self, origin: String) -> Self {
        if !origin.is_empty() {
            if let Some(ipad) = self
                .assets
                .iter_mut()
                .find(|a| a.id == "ipad" && a.available)
            {
                ipad.install_url = Some(format!(
                    "apple-magnifier://install?url={origin}{}",
                    ipad.download_url
                ));
            }
            self.center_origin = origin;
        }
        self
    }
}

fn log_io(name: &str, err: &std::io::Error) {
    if err.kind() != std::io::ErrorKind::NotFound {
        eprintln!("center: release {name}: {:?}", err.kind());
    }
}

fn inspect_file(path: &Path, checksums: &HashMap<String, String>) -> Option<(u64, String)> {
    let meta = std::fs::metadata(path).ok()?;
    if !meta.is_file() {
        return None;
    }
    let name = path.file_name()?.to_str()?;
    let hash = match checksums.get(name) {
        Some(existing) => existing.clone(),
        None => {
            let mut file = std::fs::File::open(path)
                .inspect_err(|e| log_io(name, e))
                .ok()?;
            let mut hasher = Context::new(&SHA256);
            let mut buf = [0; 65536];
            loop {
                let n = file.read(&mut buf).inspect_err(|e| log_io(name, e)).ok()?;
                if n == 0 {
                    break;
                }
                hasher.update(&buf[..n]);
            }
            hasher
                .finish()
                .as_ref()
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect()
        }
    };
    Some((meta.len(), hash))
}

fn infer_origin(headers: &HeaderMap) -> String {
    let Some(host) = headers.get(header::HOST).and_then(|v| v.to_str().ok()) else {
        return String::new();
    };
    let host = host.trim();
    if host.is_empty()
        || host.len() > 253
        || !host
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b':'))
    {
        return String::new();
    }
    let proto = headers
        .get("x-forwarded-proto")
        .and_then(|v| v.to_str().ok())
        .filter(|p| matches!(*p, "http" | "https"))
        .unwrap_or(
            if host.starts_with("127.") || host.starts_with("localhost") {
                "http"
            } else {
                "https"
            },
        );
    format!("{proto}://{host}")
}

fn format_size(bytes: u64) -> String {
    const KIB: f64 = 1024.0;
    const MIB: f64 = 1024.0 * 1024.0;
    if bytes >= 1024 * 1024 {
        format!("{:.2} MiB", bytes as f64 / MIB)
    } else if bytes >= 1024 {
        format!("{:.1} KiB", bytes as f64 / KIB)
    } else {
        format!("{bytes} B")
    }
}

fn escape_html(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(ch),
        }
    }
    out
}

async fn release_page(
    State(catalog): State<ReleaseCatalog>,
    headers: HeaderMap,
) -> Result<impl IntoResponse, StatusCode> {
    let manifest = catalog.manifest(&headers).await?;
    let version = escape_html(&manifest.version);
    let notes = escape_html(&manifest.notes);
    let origin = escape_html(&manifest.center_origin);
    let published_badge = manifest
        .published_at
        .as_deref()
        .map(|d| {
            format!(
                r#"<span class="pill muted">배포일 {}</span>"#,
                escape_html(d)
            )
        })
        .unwrap_or_default();

    let mut cards_html = String::new();
    for asset in &manifest.assets {
        let title = escape_html(asset.title);
        let badge = escape_html(asset.badge);
        let desc = escape_html(asset.description);
        let filename = escape_html(asset.filename);
        let url = escape_html(&asset.download_url);
        let icon_src = if asset.id == "ipad-ipa" {
            "/assets/ipad-icon.png"
        } else {
            "/assets/icon.png"
        };

        let meta_line = match (&asset.size_human, &asset.sha256) {
            (Some(size), Some(sha)) => format!(
                r#"<div class="meta"><span class="meta-size">용량 <strong>{}</strong></span><span class="hash" title="{}">SHA-256 <code>{}</code></span></div>"#,
                escape_html(size),
                escape_html(sha),
                escape_html(sha),
            ),
            _ => {
                r#"<div class="meta"><span class="pending">서버에 파일 동기화 대기 중</span></div>"#
                    .to_owned()
            }
        };

        let mut actions = if asset.available {
            format!(
                r#"<a class="btn primary" href="{url}" download="{filename}">다운로드 · {filename}</a>"#
            )
        } else {
            r#"<span class="btn disabled">준비 중</span>"#.to_owned()
        };

        if let Some(install_url) = &asset.install_url {
            actions.push_str(&format!(
                r#"<a class="btn secondary" href="{}">TrollStore로 바로 열기</a>"#,
                escape_html(install_url)
            ));
        }

        cards_html.push_str(&format!(
            r#"<article class="card">
  <div class="card-top">
    <div class="card-head">
      <img class="card-icon" src="{icon_src}" alt="{title}" width="44" height="44">
      <span class="badge">{badge}</span>
    </div>
    <h2>{title}</h2>
    <p>{desc}</p>
  </div>
  <div class="card-bottom">
    {meta_line}
    <div class="actions">{actions}</div>
  </div>
</article>"#
        ));
    }

    let checksum_link = manifest
        .checksums_url
        .as_deref()
        .map(|u| {
            format!(
                r#"<a href="{}">SHA256SUMS.txt 다운로드</a> · "#,
                escape_html(u)
            )
        })
        .unwrap_or_default();

    let html = format!(
        r##"<!doctype html>
<html lang="ko">
<head>
  <meta charset="utf-8">
  <meta name="viewport" content="width=device-width, initial-scale=1">
  <meta name="robots" content="noindex, nofollow">
  <title>StrokeSpan · {version}</title>
  <link rel="icon" type="image/png" href="/assets/icon.png">
  <link rel="apple-touch-icon" href="/assets/ipad-icon.png">
  <style>
    :root {{
      --bg: #f4f6fa;
      --bg-subtle: #edf1f8;
      --surface: #ffffff;
      --surface-glass: rgba(255, 255, 255, 0.82);
      --ink: #0f172a;
      --ink-soft: #334155;
      --muted: #64748b;
      --line: #dde3ee;
      --line-strong: #cbd5e1;
      --accent: #2563eb;
      --accent-hover: #1d4ed8;
      --accent-soft: #eff6ff;
      --stroke-grad: linear-gradient(90deg, #38bdf8 0%, #4f7cff 52%, #8b5cf6 100%);
      --code-bg: #f1f5f9;
      --shadow-card: 0 1px 2px rgba(15, 23, 42, 0.04), 0 12px 28px -14px rgba(15, 23, 42, 0.1);
      --shadow-hero: 0 2px 4px rgba(15, 23, 42, 0.04), 0 24px 48px -20px rgba(37, 99, 235, 0.16);
    }}
    * {{ box-sizing: border-box; }}
    html {{ scroll-behavior: smooth; }}
    body {{
      margin: 0;
      font-family: -apple-system, BlinkMacSystemFont, "Pretendard", "Apple SD Gothic Neo", "Segoe UI", sans-serif;
      background:
        radial-gradient(900px 420px at 82% -8%, rgba(56, 189, 248, 0.12), transparent 62%),
        radial-gradient(720px 380px at 14% 4%, rgba(139, 92, 246, 0.08), transparent 60%),
        var(--bg);
      color: var(--ink);
      line-height: 1.55;
      -webkit-font-smoothing: antialiased;
    }}
    .topbar {{
      position: sticky;
      top: 0;
      z-index: 20;
      background: var(--surface-glass);
      backdrop-filter: blur(14px);
      -webkit-backdrop-filter: blur(14px);
      border-bottom: 1px solid var(--line);
    }}
    .topbar-inner {{
      max-width: 1120px;
      margin: 0 auto;
      padding: 12px 24px;
      display: flex;
      align-items: center;
      justify-content: space-between;
      gap: 16px;
    }}
    .topbar-brand {{
      display: inline-flex;
      align-items: center;
      gap: 10px;
      font-weight: 700;
      font-size: 1.02rem;
      letter-spacing: -0.02em;
      color: var(--ink);
      text-decoration: none;
    }}
    .topbar-brand img {{
      width: 30px;
      height: 30px;
      border-radius: 8px;
      box-shadow: 0 2px 6px rgba(15, 23, 42, 0.12);
    }}
    .topbar-nav {{
      display: flex;
      align-items: center;
      gap: 16px;
      font-size: 0.9rem;
    }}
    .topbar-nav a {{
      color: var(--muted);
      text-decoration: none;
      font-weight: 600;
      transition: color 0.15s ease;
    }}
    .topbar-nav a:hover, .topbar-nav a.active {{
      color: var(--ink);
    }}
    .topbar-nav a.nav-cta {{
      background: var(--ink);
      color: #ffffff;
      padding: 7px 14px;
      border-radius: 999px;
      font-size: 0.84rem;
    }}
    .topbar-nav a.nav-cta:hover {{
      background: #1e293b;
      color: #ffffff;
    }}
    .wrap {{
      max-width: 1120px;
      margin: 0 auto;
      padding: 40px 24px 72px;
    }}
    .hero {{
      display: grid;
      grid-template-columns: minmax(0, 1.05fr) minmax(0, 1fr);
      gap: 36px;
      align-items: center;
      padding: 12px 0 44px;
    }}
    .eyebrow-row {{
      display: flex;
      flex-wrap: wrap;
      align-items: center;
      gap: 8px;
      margin-bottom: 16px;
    }}
    .pill {{
      display: inline-flex;
      align-items: center;
      gap: 6px;
      padding: 5px 12px;
      border-radius: 999px;
      font-size: 0.8rem;
      font-weight: 600;
      font-variant-numeric: tabular-nums;
      background: var(--surface);
      border: 1px solid var(--line);
      color: var(--ink-soft);
    }}
    .pill.version {{
      background: var(--accent-soft);
      border-color: #bfdbfe;
      color: var(--accent);
    }}
    .dot {{
      width: 7px;
      height: 7px;
      border-radius: 50%;
      background: var(--stroke-grad);
    }}
    h1 {{
      margin: 0 0 14px;
      font-size: clamp(1.95rem, 3.2vw, 2.7rem);
      line-height: 1.16;
      letter-spacing: -0.035em;
      color: var(--ink);
    }}
    .hero-sub {{
      margin: 0 0 22px;
      font-size: 1rem;
      color: var(--ink-soft);
      max-width: 52ch;
    }}
    .hero-actions {{
      display: flex;
      flex-wrap: wrap;
      gap: 10px;
      margin-bottom: 22px;
    }}
    .btn {{
      display: inline-flex;
      align-items: center;
      justify-content: center;
      gap: 8px;
      padding: 11px 18px;
      border-radius: 11px;
      text-decoration: none;
      font-weight: 600;
      font-size: 0.92rem;
      border: 1px solid transparent;
      transition: transform 0.14s ease, background 0.14s ease, border-color 0.14s ease, box-shadow 0.14s ease;
      cursor: pointer;
    }}
    .btn.primary {{
      background: var(--accent);
      color: #ffffff;
      box-shadow: 0 1px 2px rgba(37, 99, 235, 0.2), 0 8px 18px -8px rgba(37, 99, 235, 0.55);
    }}
    .btn.primary:hover {{
      background: var(--accent-hover);
      transform: translateY(-1px);
    }}
    .btn.secondary {{
      background: var(--surface);
      color: var(--ink);
      border-color: var(--line-strong);
    }}
    .btn.secondary:hover {{
      background: var(--bg-subtle);
      border-color: #94a3b8;
    }}
    .btn.disabled {{
      background: var(--bg-subtle);
      color: var(--muted);
      border-color: var(--line);
      cursor: not-allowed;
    }}
    .spec-strip {{
      display: flex;
      flex-wrap: wrap;
      gap: 14px;
      font-size: 0.83rem;
      color: var(--muted);
      font-weight: 500;
    }}
    .spec-strip span {{
      display: inline-flex;
      align-items: center;
      gap: 6px;
    }}
    .spec-strip span::before {{
      content: "";
      width: 5px;
      height: 5px;
      border-radius: 50%;
      background: #4f7cff;
    }}
    .showcase {{
      position: relative;
      background: var(--surface);
      border: 1px solid var(--line);
      border-radius: 22px;
      padding: 12px;
      box-shadow: var(--shadow-hero);
      overflow: hidden;
    }}
    .showcase::before {{
      content: "";
      position: absolute;
      inset: 0 0 auto 0;
      height: 3px;
      background: var(--stroke-grad);
    }}
    .showcase img {{
      display: block;
      width: 100%;
      height: auto;
      border-radius: 14px;
      border: 1px solid rgba(15, 23, 42, 0.06);
    }}
    .showcase-bar {{
      display: flex;
      align-items: center;
      justify-content: space-between;
      gap: 12px;
      padding: 10px 6px 2px;
      font-size: 0.8rem;
      color: var(--muted);
    }}
    .showcase-bar strong {{
      color: var(--ink);
      font-weight: 600;
    }}
    .section-head {{
      display: flex;
      align-items: flex-end;
      justify-content: space-between;
      gap: 16px;
      margin: 18px 0 18px;
      padding-top: 28px;
      border-top: 1px solid var(--line);
    }}
    .section-head h2 {{
      margin: 0;
      font-size: 1.32rem;
      letter-spacing: -0.025em;
    }}
    .section-head p {{
      margin: 4px 0 0;
      font-size: 0.9rem;
      color: var(--muted);
    }}
    .grid {{
      display: grid;
      grid-template-columns: repeat(3, minmax(0, 1fr));
      gap: 16px;
    }}
    .card {{
      background: var(--surface);
      border: 1px solid var(--line);
      border-radius: 18px;
      padding: 20px;
      display: flex;
      flex-direction: column;
      justify-content: space-between;
      gap: 18px;
      box-shadow: var(--shadow-card);
      transition: border-color 0.16s ease, transform 0.16s ease;
    }}
    .card:hover {{
      border-color: #bfdbfe;
      transform: translateY(-2px);
    }}
    .card-head {{
      display: flex;
      align-items: center;
      justify-content: space-between;
      gap: 12px;
      margin-bottom: 14px;
    }}
    .card-icon {{
      width: 44px;
      height: 44px;
      border-radius: 11px;
      border: 1px solid var(--line);
      box-shadow: 0 2px 6px rgba(15, 23, 42, 0.08);
    }}
    .badge {{
      display: inline-block;
      font-size: 0.75rem;
      font-weight: 600;
      color: var(--ink-soft);
      background: var(--bg-subtle);
      border: 1px solid var(--line);
      padding: 4px 10px;
      border-radius: 999px;
    }}
    .card h2 {{
      margin: 0 0 6px;
      font-size: 1.12rem;
      letter-spacing: -0.02em;
    }}
    .card p {{
      margin: 0;
      font-size: 0.88rem;
      color: var(--muted);
    }}
    .meta {{
      display: flex;
      flex-direction: column;
      gap: 5px;
      font-size: 0.78rem;
      color: var(--muted);
      padding: 10px 12px;
      border-radius: 11px;
      background: var(--bg);
      border: 1px solid var(--line);
      margin-bottom: 12px;
      font-variant-numeric: tabular-nums;
    }}
    .meta-size strong {{ color: var(--ink); }}
    .hash {{
      display: block;
      overflow: hidden;
      text-overflow: ellipsis;
      white-space: nowrap;
    }}
    code {{
      font-family: ui-monospace, SFMono-Regular, Menlo, Consolas, monospace;
      font-size: 0.78rem;
      background: var(--code-bg);
      padding: 1px 5px;
      border-radius: 5px;
      color: var(--ink-soft);
    }}
    .actions {{
      display: flex;
      flex-direction: column;
      gap: 8px;
    }}
    .actions .btn {{
      width: 100%;
      padding: 10px 14px;
      font-size: 0.87rem;
    }}
    .features {{
      display: grid;
      grid-template-columns: repeat(4, minmax(0, 1fr));
      gap: 14px;
      margin-top: 8px;
    }}
    .feat {{
      background: var(--surface);
      border: 1px solid var(--line);
      border-radius: 16px;
      padding: 18px;
      box-shadow: var(--shadow-card);
    }}
    .feat-num {{
      display: inline-block;
      font-family: ui-monospace, SFMono-Regular, Menlo, Consolas, monospace;
      font-size: 0.76rem;
      font-weight: 700;
      color: var(--accent);
      background: var(--accent-soft);
      padding: 2px 8px;
      border-radius: 999px;
      margin-bottom: 10px;
    }}
    .feat strong {{
      display: block;
      font-size: 0.96rem;
      margin-bottom: 6px;
      letter-spacing: -0.015em;
    }}
    .feat p {{
      margin: 0;
      font-size: 0.84rem;
      color: var(--muted);
      line-height: 1.5;
    }}
    .guide {{
      margin-top: 28px;
      padding: 24px;
      border-radius: 18px;
      background: var(--surface);
      border: 1px solid var(--line);
      box-shadow: var(--shadow-card);
    }}
    .guide h3 {{
      margin: 0 0 14px;
      font-size: 1.05rem;
      letter-spacing: -0.02em;
    }}
    .steps {{
      display: grid;
      grid-template-columns: repeat(4, minmax(0, 1fr));
      gap: 14px;
      list-style: none;
      margin: 0;
      padding: 0;
    }}
    .steps li {{
      background: var(--bg);
      border: 1px solid var(--line);
      border-radius: 13px;
      padding: 14px;
      font-size: 0.85rem;
      color: var(--ink-soft);
    }}
    .steps li strong {{
      display: block;
      color: var(--ink);
      margin-bottom: 5px;
      font-size: 0.9rem;
    }}
    .steps a {{
      color: var(--accent);
      font-weight: 600;
      text-decoration: none;
    }}
    .steps a:hover {{ text-decoration: underline; }}
    footer {{
      margin-top: 32px;
      padding-top: 20px;
      border-top: 1px solid var(--line);
      font-size: 0.83rem;
      color: var(--muted);
      display: flex;
      flex-wrap: wrap;
      justify-content: space-between;
      gap: 12px;
    }}
    footer a {{ color: var(--ink-soft); text-decoration: none; font-weight: 500; }}
    footer a:hover {{ color: var(--accent); text-decoration: underline; }}
    @media (max-width: 960px) {{
      .hero {{ grid-template-columns: 1fr; gap: 24px; }}
      .grid {{ grid-template-columns: 1fr; }}
      .features {{ grid-template-columns: repeat(2, minmax(0, 1fr)); }}
      .steps {{ grid-template-columns: repeat(2, minmax(0, 1fr)); }}
    }}
    @media (max-width: 600px) {{
      .topbar-inner {{ padding: 10px 16px; }}
      .wrap {{ padding: 24px 16px 56px; }}
      .features, .steps {{ grid-template-columns: 1fr; }}
    }}
  </style>
</head>
<body>
  <div class="topbar">
    <div class="topbar-inner">
      <a class="topbar-brand" href="/">
        <img src="/assets/icon.png" alt="StrokeSpan" width="30" height="30">
        <span>StrokeSpan</span>
      </a>
      <nav class="topbar-nav">
        <a href="#downloads" class="active">다운로드</a>
        <a href="/account">내 계정</a>
        <a href="/admin" id="top-admin" style="display:none">관리자</a>
        <a href="/login" id="top-login">로그인</a>
        <a href="/signup" id="top-signup" class="nav-cta">회원가입</a>
      </nav>
    </div>
  </div>

  <main class="wrap">
    <section class="hero">
      <div>
        <div class="eyebrow-row">
          <span class="pill version"><span class="dot"></span>{version}</span>
          {published_badge}
        </div>
        <h1>iPad와 Apple Pencil을<br>PC·Mac의 실시간 펜 디스플레이로</h1>
        <p class="hero-sub">{notes}</p>
        <div class="hero-actions">
          <a class="btn primary" href="/signup" id="cta-signup">계정 만들고 시작하기</a>
          <a class="btn secondary" href="/login" id="cta-login">로그인</a>
          <a class="btn primary" href="/account" id="cta-account" style="display:none">내 계정 및 기기 관리</a>
          <a class="btn secondary" href="#downloads">앱 다운로드 ↓</a>
        </div>
        <div class="spec-strip">
          <span>H.264/HEVC 하드웨어 가속</span>
          <span>USB V2 6자리 · Wi-Fi</span>
          <span>WASAPI 오디오 · VB-CABLE 마이크</span>
        </div>
      </div>

      <div class="showcase">
        <img src="/assets/hero-banner.jpg" alt="StrokeSpan iPad to PC/Mac Real-Time Mirroring">
        <div class="showcase-bar">
          <strong>1:1 저지연 스트로크 미러링</strong>
          <span>Windows · macOS · iPadOS</span>
        </div>
      </div>
    </section>

    <section id="downloads" aria-label="플랫폼별 다운로드">
      <div class="section-head">
        <div>
          <h2>플랫폼별 최신 배포본</h2>
          <p>모든 패키지는 동일 커밋에서 CI 검증 및 SHA-256 해시 서명을 거쳐 배포됩니다.</p>
        </div>
      </div>
      <div class="grid">
        {cards_html}
      </div>
    </section>

    <section aria-label="핵심 기능">
      <div class="section-head">
        <div>
          <h2>실제 작업 흐름에 맞춘 설계</h2>
          <p>선 연결부터 필기, 화질, 오디오까지 지연과 번거로움을 줄였습니다.</p>
        </div>
      </div>
      <div class="features">
        <div class="feat">
          <span class="feat-num">01</span>
          <strong>USB V2 6자리 직결 · 자동 재연결</strong>
          <p>X25519·HMAC-SHA256 상호 인증과 DPAPI/Keychain 영구 페어링, 유선↔무선 자동 전환을 지원합니다.</p>
        </div>
        <div class="feat">
          <span class="feat-num">02</span>
          <strong>하드웨어 H.264/HEVC · 자동 JPEG 폴백</strong>
          <p>Windows D3D11/MF 및 Apple VideoToolbox 저지연 하드웨어 코덱과 4단계 화질 프리셋·DXGI 병렬 JPEG 폴백을 지원합니다.</p>
        </div>
        <div class="feat">
          <span class="feat-num">03</span>
          <strong>양방향 오디오 · VB-CABLE 마이크 연동</strong>
          <p>별도 커널 드라이버 없이 PC → iPad WASAPI 오디오 미러링을 제공하며, VB-CABLE 설치 시 iPad 마이크를 PC 입력 장치(<code>CABLE Output</code>)로 바로 사용할 수 있습니다.</p>
        </div>
        <div class="feat">
          <span class="feat-num">04</span>
          <strong>Apple Pencil Smart 모드 · 주석</strong>
          <p>드로잉 앱 자동 감지, 두 손가락 스크롤, 팜 리젝션, iPad 로컬 PencilKit 주석 및 PNG 공유를 지원합니다.</p>
        </div>
      </div>
    </section>

    <section class="guide">
      <h3>4단계 빠른 시작</h3>
      <ol class="steps">
        <li>
          <strong>1. 계정 생성</strong>
          <a href="/signup">회원가입</a> 또는 앱 첫 화면에서 계정을 만듭니다. 등록된 PC와 세션은 <a href="/account">내 계정</a>에 귀속됩니다.
        </li>
        <li>
          <strong>2. Windows 호스트</strong>
          <code>strokespan-windows-x64.zip</code> 압축 해제 후 <code>pencil-display.exe</code>를 실행합니다. iPad 마이크를 PC 입력으로 쓰려면 무료 VB-CABLE 설치 후 녹음 앱에서 <code>CABLE Output</code>을 선택하세요.
        </li>
        <li>
          <strong>3. macOS 호스트</strong>
          <code>strokespan-macos-arm64.dmg</code>를 열어 <code>StrokeSpan.app</code>을 응용 프로그램 폴더로 복사합니다.
        </li>
        <li>
          <strong>4. iPad 연결</strong>
          TrollStore로 <code>StrokeSpan-iPad.ipa</code>를 설치한 뒤 로그인(<code>{origin}</code>)하거나 USB 케이블로 6자리 직결합니다.
        </li>
      </ol>
    </section>

    <footer>
      <div>{checksum_link}<a href="/api/releases/latest">JSON 매니페스트</a></div>
      <div>로그인 센터 · <code>{origin}</code></div>
    </footer>
  </main>

  <script>
  (async () => {{
    const token = localStorage.getItem('strokespan_token');
    if (!token) return;
    try {{
      const res = await fetch('/v1/auth/me', {{ headers: {{ Authorization: 'Bearer ' + token }} }});
      if (!res.ok) return;
      const me = await res.json();
      document.getElementById('top-login').style.display = 'none';
      document.getElementById('top-signup').style.display = 'none';
      document.getElementById('cta-login').style.display = 'none';
      document.getElementById('cta-signup').style.display = 'none';
      document.getElementById('cta-account').style.display = '';
      if (me.is_admin) document.getElementById('top-admin').style.display = '';
    }} catch (_) {{}}
  }})();
  </script>
</body>
</html>"##
    );

    Ok(([(header::CACHE_CONTROL, "no-store")], Html(html)))
}

async fn release_manifest_json(
    State(catalog): State<ReleaseCatalog>,
    headers: HeaderMap,
) -> Result<impl IntoResponse, StatusCode> {
    Ok((
        [(header::CACHE_CONTROL, "no-store")],
        Json(catalog.manifest(&headers).await?),
    ))
}

async fn download_artifact(
    State(catalog): State<ReleaseCatalog>,
    UrlPath(file): UrlPath<String>,
) -> Response {
    let missing = || (StatusCode::NOT_FOUND, "Release artifact not found.").into_response();
    let Some(dir) = catalog.dir else {
        return missing();
    };
    let (filename, content_type) = if file == CHECKSUM_FILENAME {
        (CHECKSUM_FILENAME, "text/plain; charset=utf-8")
    } else if let Some(spec) = CLIENT_ARTIFACTS.iter().find(|a| a.filename == file) {
        (spec.filename, spec.content_type)
    } else {
        return missing();
    };
    let Ok(input) = tokio::fs::File::open(dir.join(filename))
        .await
        .inspect_err(|e| log_io(filename, e))
    else {
        return missing();
    };
    let Ok(meta) = input.metadata().await.inspect_err(|e| log_io(filename, e)) else {
        return missing();
    };
    if !meta.is_file() {
        return missing();
    }
    let stream =
        ReaderStream::with_capacity(tokio::io::AsyncReadExt::take(input, meta.len()), 65536);
    let disposition = format!("attachment; filename=\"{filename}\"");
    (
        [
            (header::CONTENT_LENGTH, meta.len().to_string()),
            (header::CONTENT_TYPE, content_type.to_owned()),
            (header::CONTENT_DISPOSITION, disposition),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff".to_owned()),
        ],
        axum::body::Body::from_stream(stream),
    )
        .into_response()
}
