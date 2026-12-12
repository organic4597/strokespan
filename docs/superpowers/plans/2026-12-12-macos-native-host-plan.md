# MacBook 직접 개발 계획서 — macOS 네이티브 메뉴바 호스트 · Keychain · USB (`v0.4.0`)

> 작성일: 2026-12-12 · 기준 브랜치: `develop` (작업 시 `feat/macos-host` 분기 권장)
> 개발 환경: **MacBook (Apple Silicon `arm64` 및/또는 Intel `x64`, Xcode CLT + Rust + iPad 실기기)**
> 관련 코드: `src/desktop/macos.rs`, `src/identity.rs`, `src/gui.rs`, `src/main.rs`, `src/usb.rs`, `Cargo.toml`, `assets/StrokeSpan.icns`, `.github/workflows/release.yml`

---

## 1. 목적과 현재 코드 상태

### 1.1 왜 MacBook에서 직접 개발하는가
- macOS 화면 기록(`ScreenCapture`), 손쉬운 사용(`Accessibility`), Security Keychain(`SecItem*`), `/var/run/usbmuxd` USB 터널, `.app` 번들 메뉴바 UX는 macOS 실기기 권한 팝업과 Retina 스케일 좌표를 직접 보며 검증해야 합니다.

### 1.2 현재 구현되어 있는 것 vs 해야 할 것
- **이미 구현됨:**
  - `src/desktop/macos.rs`: `CGDisplayCreateImage` 기반 모니터 캡처·JPEG 인코딩, `CGEvent` 기반 펜 필압/좌·우 클릭/마우스 좌클릭 드래그(`ClickButton::Drag`, `v0.2.0-beta.4` 반영 완료).
  - `src/host_runtime.rs` & `src/profile.rs`: 플랫폼 비의존 호스트 컨트롤러(`RunningHost`)와 비비밀 설정(`profile.json`) — **macOS GUI에서 100% 그대로 재사용 가능**.
  - `assets/StrokeSpan.icns`: 공식 데스크톱 로고(`desktop_log&tray.png`) 기반 멀티해상도 ICNS 아이콘 이미 준비 완료.
  - `src/usb.rs`: macOS `/var/run/usbmuxd` Unix 도메인 소켓 연결 지원.
- **해야 할 작업:**
  1. **macOS 권한 사전 진단 및 설정 안내:** 화면 기록·손쉬운 사용 권한이 없을 때 검은 화면/입력 무반응 대신 정확한 상태 표시 및 시스템 설정 열기 버튼 제공.
  2. **Retina(HiDPI) / 다중 모니터 좌표 실기기 검증:** `CGDisplayBounds`(포인트) vs `CGDisplayCreateImage`(물리 픽셀) 매핑 및 음수 좌표 보조 모니터 클릭·드래그 정밀도 확인.
  3. **macOS Keychain 영속 신원 (`src/identity.rs`):** 현재 `#[cfg(not(windows))]` 평문 저장을 macOS Security Framework Keychain 암호화 저장으로 업그레이드.
  4. **macOS 메뉴바 상주 GUI (`src/gui.rs` + `src/main.rs`):** Windows용으로 만든 `eframe` + `tray-icon` GUI를 macOS까지 확장해 명령어 없이 메뉴바 앱으로 실행.
  5. **`StrokeSpan.app` 번들 패키징 및 USB 유선 연결 실기기 검증.**

---

## 2. MacBook 개발 환경 세팅

```bash
# 1. 저장소 최신화 및 작업 브랜치 생성
git fetch origin
git switch develop
git pull origin develop
git switch -c feat/macos-host

# 2. Rust 전체 테스트 + iPad Swift 세션 하네스 확인
cargo test --locked --workspace -- --test-threads=1
swiftc -parse-as-library ipad/PencilDisplay/CenterSession.swift ipad/tests/CenterSessionChecks.swift -o /tmp/center-session-checks
/tmp/center-session-checks

# 3. 기본 CLI 실기기 빠른 스모크 테스트
cargo run --release --locked -- --list-monitors
```

---

## 3. 단계별 상세 구현 계획

### Task M-1: `src/desktop/macos.rs` — 권한 진단 · 시스템 설정 딥링크 · 좌표 검증
- **목표:** macOS 권한 누락으로 인한 "검은 화면"과 "입력 무반응"을 GUI/CLI 시작 전에 정확히 안내한다.
- **추가할 API (`src/desktop/macos.rs`):**
  ```rust
  #[derive(Debug, Clone, Copy, PartialEq, Eq)]
  pub struct MacPermissions {
      pub screen_recording: bool,
      pub accessibility: bool,
  }

  pub fn check_permissions() -> MacPermissions
  pub fn request_screen_recording() -> bool
  pub fn open_screen_recording_settings() -> Result<()>
  pub fn open_accessibility_settings() -> Result<()>
  ```
- **구현 세부:**
  - `CGPreflightScreenCaptureAccess()` / `CGRequestScreenCaptureAccess()` FFI 바인딩.
  - `ApplicationServices.framework`의 `AXIsProcessTrusted()` FFI 바인딩.
  - 설정 열기: `open "x-apple.systempreferences:com.apple.preference.security?Privacy_ScreenCapture"` 및 `Privacy_Accessibility`.
- **실기기 확인 포인트:**
  - 내장 Retina 디스플레이(2x 스케일) + 외장 모니터(1x/2x 혼합)에서 `CGEvent` 포인터 위치가 iPad 탭 지점과 1px 오차 없이 일치하는지 확인.
  - Apple Pencil 필압이 macOS 드로잉 앱(Krita/Photoshop/Clip Studio on macOS)에서 정상 인식되는지 확인(필요 시 `kCGTabletEventPointPressure` / `kCGMouseEventSubtype = kCGEventMouseSubtypeTabletPoint` 보강).

### Task M-2: `src/identity.rs` — macOS Keychain 영속 신원 저장
- **목표:** Windows DPAPI와 동등한 수준으로 `host_token` 및 TLS 개인키(`key_der`)를 macOS Keychain에 안전하게 보관한다.
- **구현 세부 (`#[cfg(target_os = "macos")]`):**
  - `security-framework` 크레이트(또는 직접 `Security.framework` FFI)를 사용해 서비스 `"dev.strokespan.host"`, 계정 `"identity.v1"` 항목으로 `Identity` JSON을 저장/로드/삭제하거나, 랜덤 32바이트 마스터 키만 Keychain에 저장해 `identity.bin`을 `seal`/`unseal`한다.
  - **1회 안전 마이그레이션:** 기존 개발 중 생성된 평문 `identity.bin`이 있으면 로드 성공 시 Keychain 보호 형식으로 자동 승격하고, 실패 시 원본을 절대 삭제하지 않는다.
- **테스트:** MacBook에서 `cargo test --locked identity::tests` 통과 확인.

### Task M-3: `Cargo.toml`, `src/main.rs`, `src/gui.rs` — macOS 메뉴바 GUI 확장
- **목표:** Windows에서 검증된 `StrokeSpanApp` + `RunningHost` 컨트롤러를 macOS에서도 동일하게 실행한다.
- **변경 지점:**
  1. `Cargo.toml`: `eframe` 및 `tray-icon`을 `[target.'cfg(any(windows, target_os = "macos"))'.dependencies]`로 이동.
  2. `src/main.rs`: macOS에서도 인자 없이 실행(`std::env::args_os().len() == 1`) 시 `gui::run()` 실행, 인자가 있으면 기존 CLI(`host::run()`) 유지.
  3. `src/gui.rs`:
     - Windows 전용 호출(`FreeConsole`, `CreateMutexW`)을 `#[cfg(windows)]`로 분리하고, macOS에서는 `~/Library/Application Support/StrokeSpan/.instance.lock` 파일 락(`flock`)으로 단일 인스턴스 보장.
     - macOS 상단에 **`check_permissions()` 권한 상태 카드** 표시: 화면 기록 / 손쉬운 사용 미허용 시 `[시스템 설정 열기]` + `[권한 다시 확인]` 버튼 제공.
     - 기본 PC 이름: Windows `COMPUTERNAME` 대신 macOS `scutil --get ComputerName` 또는 `hostname` 사용.
     - 창 닫기 시 macOS 메뉴바 상주(열기 / 호스트 시작·중지 / 완전 종료).

### Task M-4: macOS USB 유선 연결 (`/var/run/usbmuxd`) 검증 및 GUI 통합
- **목표:** Windows USB 계획서(`2026-12-12-windows-usb-wired-plan.md`)와 동일한 `src/usb.rs`(`probe_devices`) + `src/usb_runtime.rs`를 macOS `/var/run/usbmuxd`에서 검증한다.
- macOS는 기본적으로 `usbmuxd`가 내장 상주하므로 별도 드라이버 설치 없이 iPad 케이블 연결 → Finder/시스템 "신뢰" 허용만으로 즉시 동작해야 한다.
- Wi-Fi를 끈 상태에서 iPad ↔ MacBook 단일 USB-C/Lightning 케이블 연결·필압·드래그·케이블 분리 복구를 확인한다.

### Task M-5: `StrokeSpan.app` 번들 패키징 (`.github/workflows/release.yml`)
- **목표:** macOS 사용자가 터미널 없이 `.app` 더블클릭만으로 실행할 수 있게 패키징한다.
- **번들 구조:**
  ```text
  StrokeSpan.app/
    Contents/
      Info.plist          # CFBundleIdentifier=dev.strokespan.macos, CFBundleIconFile=StrokeSpan.icns, NSHighResolutionCapable=true
      MacOS/
        pencil-display    # 릴리스 바이너리
      Resources/
        StrokeSpan.icns   # assets/StrokeSpan.icns (공식 로고 적용 완료)
  ```
- `codesign --force --deep --sign - StrokeSpan.app` (ad-hoc 서명) 후 `ditto -c -k --keepParent`로 `strokespan-macos-arm64.zip` / `strokespan-macos-x64.zip` 생성.

---

## 4. MacBook 실기기 검증 체크리스트 (arm64 / Intel 분리 기록)

| 번호 | 시나리오 | 통과 기준 |
| --- | --- | --- |
| 1 | 권한 미허용 상태에서 `StrokeSpan.app` 최초 실행 | 검은 화면 대신 권한 안내 카드 + 설정 열기 정상 동작 |
| 2 | 화면 기록 + 손쉬운 사용 허용 후 센터 로그인·6자리 승인 | Keychain 신원 저장, 앱 재실행 시 코드 재입력 없이 원탭 재접속 |
| 3 | Wi-Fi LAN 스트리밍 (Retina + 외장 모니터) | 좌표 정확도, `Pen` 필압, `Mouse` 웹 텍스트 드래그, 우클릭 정상 |
| 4 | **Wi-Fi OFF 단일 USB 케이블 연결** | 화면·입력 정상, 케이블 강제 분리 시 마우스/펜 눌림 고착 없음 |
| 5 | 메뉴바 숨기기 / 열기 / 완전 종료 | 백그라운드 heartbeat·소켓·펜 입력 깔끔히 정리 |

---

## 5. 커밋 · 테스트 · PR 절차

```bash
cargo fmt --all -- --check
cargo clippy --locked --workspace --all-targets -- -D warnings
cargo test --locked --workspace -- --test-threads=1
```

- 검증 통과 후 `feat/macos-host` 브랜치를 푸시하고 `develop`으로 병합 → GitHub Actions `ci.yml` + `release.yml`로 베타 릴리스 생성.
