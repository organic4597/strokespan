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
        description: "단일 실행 파일(pencil-display.exe). 모니터 GDI 캡처 및 Windows WM_POINTER 펜 입력 주입을 수행합니다.",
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

pub fn router(catalog: ReleaseCatalog) -> Router {
    Router::new()
        .route("/", get(release_page))
        .route("/releases", get(release_page))
        .route("/api/releases/latest", get(release_manifest_json))
        .route("/downloads/{file}", get(download_artifact))
        .with_state(catalog)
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

        let meta_line = match (&asset.size_human, &asset.sha256) {
            (Some(size), Some(sha)) => format!(
                r#"<div class="meta"><span>용량 <strong>{}</strong></span><span class="hash" title="{}">SHA-256: <code>{}</code></span></div>"#,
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
                r#"<a class="btn primary" href="{url}" download="{filename}">다운로드 ({filename})</a>"#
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
    <span class="badge">{badge}</span>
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
  <title>StrokeSpan 릴리즈 및 다운로드 ({version})</title>
  <link rel="icon" type="image/svg+xml" href="data:image/svg+xml,%3Csvg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 1024 1024'%3E%3Cpath fill='%23f5edda' d='M0 0h1024v1024H0z'/%3E%3Cpath fill='none' stroke='%233f372c' stroke-linecap='round' stroke-width='44' d='M793 544c-18 116-132 197-285 197-166 0-286-105-286-230 0-130 123-230 290-230 115 0 214 49 258 120'/%3E%3Cpath fill='%23211e19' d='M139 580c61-42 128-39 202-13 74 26 139 27 198-17 54-41 90-91 152-108 75-22 138-5 199 25-73-12-122 0-170 28-57 33-93 93-157 124-74 36-146 22-238-18-63-27-122-34-186-21z'/%3E%3C/svg%3E">
  <style>
    :root {{
      --bg: #f5edda;
      --surface: #fffdf8;
      --ink: #211e19;
      --muted: #5f5648;
      --line: #ded3bc;
      --accent: #211e19;
      --accent-fg: #faf6ec;
      --ok-bg: #e4f2e8;
      --ok-fg: #1b653a;
      --code-bg: #efe7d4;
    }}
    * {{ box-sizing: border-box; }}
    body {{
      margin: 0;
      font-family: -apple-system, BlinkMacSystemFont, "Apple SD Gothic Neo", "Pretendard", "Segoe UI", sans-serif;
      background: var(--bg);
      color: var(--ink);
      line-height: 1.55;
      -webkit-font-smoothing: antialiased;
    }}
    .wrap {{
      max-width: 980px;
      margin: 0 auto;
      padding: 36px 20px 56px;
    }}
    header {{
      display: flex;
      flex-direction: column;
      gap: 16px;
      padding-bottom: 26px;
      border-bottom: 1px solid var(--line);
    }}
    .brand {{
      display: flex;
      align-items: center;
      gap: 16px;
    }}
    .brand svg {{
      width: 56px;
      height: 56px;
      border-radius: 14px;
      box-shadow: 0 2px 8px rgba(33, 30, 25, 0.12);
      flex-shrink: 0;
    }}
    h1 {{
      margin: 0;
      font-size: 1.85rem;
      letter-spacing: -0.02em;
    }}
    .pills {{
      display: flex;
      flex-wrap: wrap;
      gap: 8px;
      align-items: center;
    }}
    .pill {{
      display: inline-flex;
      align-items: center;
      padding: 4px 11px;
      border-radius: 999px;
      font-size: 0.82rem;
      font-weight: 600;
      background: var(--code-bg);
      color: var(--ink);
    }}
    .pill.ok {{
      background: var(--ok-bg);
      color: var(--ok-fg);
    }}
    .pill.muted {{
      color: var(--muted);
      font-weight: 500;
    }}
    .lead {{
      margin: 0;
      color: var(--muted);
      font-size: 0.98rem;
      max-width: 760px;
    }}
    .grid {{
      display: grid;
      grid-template-columns: repeat(auto-fit, minmax(290px, 1fr));
      gap: 16px;
      margin-top: 26px;
    }}
    .card {{
      background: var(--surface);
      border: 1px solid var(--line);
      border-radius: 16px;
      padding: 20px;
      display: flex;
      flex-direction: column;
      justify-content: space-between;
      gap: 16px;
    }}
    .badge {{
      display: inline-block;
      font-size: 0.76rem;
      font-weight: 600;
      color: var(--muted);
      background: var(--code-bg);
      padding: 3px 9px;
      border-radius: 6px;
      margin-bottom: 8px;
    }}
    .card h2 {{
      margin: 0 0 6px;
      font-size: 1.15rem;
    }}
    .card p {{
      margin: 0;
      color: var(--muted);
      font-size: 0.9rem;
    }}
    .meta {{
      display: flex;
      flex-direction: column;
      gap: 4px;
      font-size: 0.8rem;
      color: var(--muted);
      padding-top: 10px;
      border-top: 1px dashed var(--line);
    }}
    .hash {{
      overflow-wrap: anywhere;
    }}
    .hash code {{
      font-family: ui-monospace, SFMono-Regular, Menlo, Consolas, monospace;
      font-size: 0.75rem;
      background: var(--code-bg);
      padding: 1px 5px;
      border-radius: 4px;
      user-select: all;
    }}
    .actions {{
      display: flex;
      flex-wrap: wrap;
      gap: 8px;
      margin-top: 12px;
    }}
    .btn {{
      display: inline-flex;
      align-items: center;
      justify-content: center;
      min-height: 42px;
      padding: 9px 15px;
      border-radius: 10px;
      font-size: 0.9rem;
      font-weight: 600;
      text-decoration: none;
      transition: opacity 0.15s ease;
    }}
    .btn:hover {{ opacity: 0.88; }}
    .btn.primary {{
      background: var(--accent);
      color: var(--accent-fg);
    }}
    .btn.secondary {{
      background: var(--code-bg);
      color: var(--ink);
      border: 1px solid var(--line);
    }}
    .btn.disabled {{
      background: var(--code-bg);
      color: var(--muted);
      cursor: not-allowed;
    }}
    .guide {{
      margin-top: 28px;
      background: var(--surface);
      border: 1px solid var(--line);
      border-radius: 16px;
      padding: 22px;
    }}
    .guide h3 {{
      margin: 0 0 12px;
      font-size: 1.08rem;
    }}
    .guide ol {{
      margin: 0;
      padding-left: 20px;
      display: flex;
      flex-direction: column;
      gap: 12px;
      font-size: 0.92rem;
    }}
    pre {{
      margin: 8px 0 0;
      padding: 12px 14px;
      background: var(--code-bg);
      border-radius: 10px;
      overflow-x: auto;
      font-family: ui-monospace, SFMono-Regular, Menlo, Consolas, monospace;
      font-size: 0.82rem;
      line-height: 1.45;
    }}
    footer {{
      margin-top: 28px;
      font-size: 0.83rem;
      color: var(--muted);
      text-align: center;
    }}
    footer a {{
      color: var(--ink);
    }}
    .topbar {{
      background: var(--surface);
      border-bottom: 1px solid var(--line);
      padding: 13px 24px;
      display: flex;
      align-items: center;
      justify-content: space-between;
      gap: 16px;
    }}
    .topbar-brand {{
      font-weight: 700;
      font-size: 1.05rem;
      color: var(--ink);
      text-decoration: none;
    }}
    .topbar-nav {{
      display: flex;
      align-items: center;
      gap: 14px;
      font-size: 0.9rem;
    }}
    .topbar-nav a {{
      color: var(--muted);
      text-decoration: none;
      font-weight: 600;
    }}
    .topbar-nav a:hover, .topbar-nav a.active {{
      color: var(--ink);
    }}
    .hero-actions {{
      display: flex;
      flex-wrap: wrap;
      gap: 10px;
      margin-top: 4px;
    }}
    .features {{
      display: grid;
      grid-template-columns: repeat(auto-fit, minmax(220px, 1fr));
      gap: 12px;
      margin: 22px 0 6px;
    }}
    .feat {{
      background: var(--surface);
      border: 1px solid var(--line);
      border-radius: 12px;
      padding: 15px 16px;
    }}
    .feat strong {{
      display: block;
      font-size: 0.95rem;
      margin-bottom: 4px;
    }}
    .feat p {{
      margin: 0;
      font-size: 0.84rem;
      color: var(--muted);
    }}
  </style>
</head>
<body>
  <div class="topbar">
    <a class="topbar-brand" href="/">StrokeSpan</a>
    <nav class="topbar-nav">
      <a href="/" class="active">다운로드</a>
      <a href="/account">내 계정</a>
      <a href="/admin" id="top-admin" style="display:none">관리자</a>
      <a href="/login" id="top-login">로그인</a>
      <a href="/signup" id="top-signup">회원가입</a>
    </nav>
  </div>
  <main class="wrap">
    <header>
      <div class="brand">
        <svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 1024 1024" aria-hidden="true">
          <path fill="#f5edda" d="M0 0h1024v1024H0z"/>
          <path fill="none" stroke="#3f372c" stroke-linecap="round" stroke-width="44"
                d="M793 544c-18 116-132 197-285 197-166 0-286-105-286-230 0-130 123-230 290-230 115 0 214 49 258 120"/>
          <path fill="#211e19"
                d="M139 580c61-42 128-39 202-13 74 26 139 27 198-17 54-41 90-91 152-108
                   75-22 138-5 199 25-73-12-122 0-170 28-57 33-93 93-157 124-74 36-146 22-238-18
                   -63-27-122-34-186-21z"/>
        </svg>
        <div>
          <h1>StrokeSpan</h1>
          <div class="pills">
            <span class="pill">{version}</span>
            <span class="pill ok">인증서버 정상 동작 중</span>
            {published_badge}
          </div>
        </div>
      </div>
      <p class="lead">{notes} 이 서버는 로그인과 일회용 연결 티켓 발급만 처리하며, 화면 영상과 Apple Pencil 입력은 데스크톱과 iPad 사이 로컬 네트워크(또는 USB 케이블)로 직접 오갑니다.</p>
      <div class="hero-actions" id="hero-auth">
        <a class="btn primary" href="/signup" id="cta-signup">회원가입</a>
        <a class="btn secondary" href="/login" id="cta-login">로그인</a>
        <a class="btn secondary" href="/account" id="cta-account" style="display:none">내 계정 및 기기 관리</a>
      </div>
    </header>

    <section class="features" aria-label="핵심 기능">
      <div class="feat">
        <strong>USB V2 6자리 직결 · 자동 재연결</strong>
        <p>X25519·HMAC-SHA256 상호 인증과 DPAPI/Keychain 영구 페어링, 유선↔무선 자동 전환을 지원합니다.</p>
      </div>
      <div class="feat">
        <strong>4단계 화질 프리셋 · 60Hz 정밀 타이머</strong>
        <p>빠름·보통·좋음·고화질(QHD 1:1 BitBlt·HALFTONE·4:4:4) 선택과 iPad 실측 FPS 표시를 제공합니다.</p>
      </div>
      <div class="feat">
        <strong>PC → iPad 실시간 오디오 미러링</strong>
        <p>별도 드라이버 없이 Windows WASAPI Loopback으로 PC 소리를 전송하고 iPad HUD에서 음소거·볼륨을 제어합니다.</p>
      </div>
      <div class="feat">
        <strong>Apple Pencil Smart 모드 · 주석</strong>
        <p>드로잉 앱 자동 감지, 두 손가락 스크롤, 팜 리젝션, iPad 로컬 PencilKit 주석 및 PNG 공유를 지원합니다.</p>
      </div>
    </section>

    <section class="grid" aria-label="플랫폼별 다운로드">
      {cards_html}
    </section>

    <section class="guide">
      <h3>빠른 시작 안내 (계정 · 데스크톱 호스트 · iPad)</h3>
      <ol>
        <li>
          <strong>계정 생성 및 관리</strong> — <a href="/signup">회원가입</a> 또는 앱 내 가입 탭에서 계정을 만듭니다. 등록된 PC 관리와 비밀번호 변경은 <a href="/account">내 계정</a>에서 할 수 있습니다.
        </li>
        <li>
          <strong>Windows 호스트 실행</strong> — <code>strokespan-windows-x64.zip</code> 압축 해제 후 <code>pencil-display.exe</code>를 더블클릭해 실행합니다. 상단 탭에서 <strong>USB 유선(6자리 페어링)</strong>, <strong>무선(Wi-Fi)</strong>, <strong>설정(4단계 화질 프리셋 · 오디오 미러링)</strong>을 바로 제어할 수 있습니다.
        </li>
        <li>
          <strong>macOS 호스트 설치 (Apple Silicon)</strong> — <code>strokespan-macos-arm64.dmg</code>를 열어 <code>StrokeSpan.app</code>을 응용 프로그램 폴더로 복사한 뒤 실행합니다.
        </li>
        <li>
          <strong>iPad 앱 연결</strong> — TrollStore로 <code>StrokeSpan-iPad.ipa</code>를 설치한 뒤 최상단 <strong>USB &amp; Wi-Fi 통합 카드</strong>에서 유선 대기(6자리) 또는 계정 로그인(<code>{origin}</code>)으로 바로 연결합니다.
        </li>
      </ol>
    </section>

    <footer>
      {checksum_link}<a href="/login">로그인</a> · <a href="/signup">회원가입</a> · <a href="/account">내 계정</a> · <a href="/admin">관리자</a> · <a href="/api/releases/latest">릴리즈 JSON</a> · <a href="/healthz">서버 상태(/healthz)</a>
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
