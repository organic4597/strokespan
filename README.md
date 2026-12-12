<div align="center">

<img src="assets/github-banner.jpg" alt="StrokeSpan — Real-Time Tablet-to-Desktop Stroke Mirroring" width="100%">

# StrokeSpan

**iPad와 데스크톱을 잇는 초저지연 스트로크 미러링 & AI 시대의 시각적 인터랙션 캔버스**

[![CI](https://github.com/organic4597/strokespan/actions/workflows/ci.yml/badge.svg)](https://github.com/organic4597/strokespan/actions/workflows/ci.yml)
[![Release](https://img.shields.io/github/v/release/organic4597/strokespan?include_prereleases&label=latest)](https://github.com/organic4597/strokespan/releases)
[![Download Center](https://img.shields.io/badge/Download_Center-strokespan.pyochang.online-2563eb)](https://strokespan.pyochang.online/)

[**다운로드 센터**](https://strokespan.pyochang.online/) · [**GitHub Releases**](https://github.com/organic4597/strokespan/releases) · [**위키 가이드**](docs/wiki/Home.md) · [**개발 로드맵**](docs/ROADMAP.md) · [**상세 설계·계획**](docs/superpowers/plans/2026-12-12-post-beta-roadmap-and-plan.md) · [**Windows USB 계획**](docs/superpowers/plans/2026-12-12-windows-usb-wired-plan.md) · [**macOS 개발 계획**](docs/superpowers/plans/2026-12-12-macos-native-host-plan.md)

</div>

---

## 개요 (Overview)

**StrokeSpan**은 별도의 고가 액정 타블렛이나 유료 클라우드 중계 서비스 없이, **iPad + Apple Pencil**과 **Windows / macOS 컴퓨터**를 로컬 네트워크(Wi-Fi) 및 USB로 1:1 직접 연결하는 초저지연 드로잉·미러링 도구입니다.

<table>
  <tr>
    <td align="center" width="140">
      <img src="assets/desktop-icon.png" alt="StrokeSpan Desktop & Tray Icon" width="96" height="96"><br>
      <sub><b>Desktop & Tray</b></sub>
    </td>
    <td>
      <b>데스크톱 호스트 (<code>pencil-display</code> · Rust)</b><br>
      명령어 없이 더블클릭으로 실행되는 Windows 네이티브 GUI 및 시스템 트레이 상주 앱입니다(macOS CLI 지원, 메뉴바 GUI 예정). DPAPI 보안 신원으로 최초 1회 승인 후 재부팅·IP 변경에도 코드 재입력 없이 연결됩니다.
    </td>
  </tr>
  <tr>
    <td align="center" width="140">
      <img src="assets/ipad-icon.png" alt="StrokeSpan iPad Icon" width="96" height="96"><br>
      <sub><b>iPadOS Client</b></sub>
    </td>
    <td>
      <b>iPad 클라이언트 (<code>StrokeSpan</code> · SwiftUI)</b><br>
      단일 원자적 Keychain 세션으로 30일간 로그인을 유지하며, 등록된 PC 카드를 한 번 탭해 즉시 연결합니다. Apple Pencil의 240Hz 위치·필압·기울기와 손가락 탭 클릭을 명확히 분리해 전달합니다.
    </td>
  </tr>
</table>

---

## 지향점과 장기 비전 (Vision for the AI Era)

StrokeSpan은 단순한 원격 화면 복제를 넘어 **3단계 진화 목표**를 가지고 설계되었습니다.

1. **1단계 — 무설정 1:1 저지연 액정 타블렛 (현재 · `v0.2.x`)**
   - 데스크톱 드로잉 앱(Photoshop, Krita, Clip Studio 등)의 화면을 iPad로 보며 Apple Pencil 필압과 기울기를 네이티브 포인터 입력으로 직결합니다.
2. **2단계 — 양방향 실시간 스트로크 미러링 & 휴대용 트레이패드 (`v0.5+`)**
   - 데스크톱 화면을 iPad로 보는 것뿐 아니라, **iPad에서 실시간으로 필기·스케치하는 획을 컴퓨터 화면에서 즉시 확인**할 수 있는 양방향 스트로크 미러링 및 휴대용 라이브 패드로 확장합니다.
3. **3단계 — AI와 실시간으로 대화하며 그리는 멀티모달 진입점 (North Star · `v1.0+`)**
   - 책상 앞에 묶이지 않고 원하는 곳 어디서든 iPad를 들고 다니며 작업 화면을 확인하고,
   - **AI 에이전트와 실시간으로 대화(음성·텍스트)하면서** 화면 위 원하는 부분만 펜으로 직접 **마킹·수정·강조·영역 정의**하거나 발표 화면 위에 자유롭게 필기하며 *"이 부분을 이렇게 개선해 줘 / 여기를 강조해 줘"*라고 직관적으로 전달하는 **AI 시대 맞춤형 실시간 시각-음성 협업 인터페이스**를 목표로 합니다.

---

## 핵심 아키텍처 (3-Tier Zero-Relay Direct Design)

```mermaid
flowchart LR
    subgraph Center["인증센터 (strokespan-center)"]
        Auth["계정 인증 · 기기 승인(6자리)
일회용 Ed25519 연결 티켓 발급"]
    end
    subgraph Desktop["Windows / macOS 호스트"]
        Host["화면 캡처 · TLS 핀닝 WSS
필압·기울기·클릭 주입"]
    end
    subgraph Tablet["iPad + Apple Pencil"]
        iPad["SwiftUI 캔버스 · Keychain 세션
240Hz Pencil 스트로크 전송"]
    end

    Host -- "1. Heartbeat (IP·지문·PC이름)" --> Auth
    iPad -- "2. 로그인 · 원탭 티켓 요청" --> Auth
    iPad <== "3. 1:1 로컬 직접 스트리밍 (화면 & 펜 데이터 서버 비경유)" ==> Host
```

- **미디어 서버 비경유:** 로그인 센터(`strokespan-center`)는 계정 인증과 일회용 Ed25519 서명 티켓 발급만 수행합니다. 실제 화면 프레임과 Apple Pencil 데이터는 두 기기 사이를 로컬 네트워크(또는 USB 케이블)로 직접 오갑니다.
- **영속 기기 신원 & 무코드 재접속:** 최초 1회만 6자리 승인 코드를 입력하면 이후 PC 재시작이나 내부 IP 변경 시에도 iPad에서 PC 카드 탭 한 번으로 연결됩니다.
- **필기 무끊김 백프레셔 설계:** 고빈도 펜 입력 중 일시적 무선 지연이 발생해도 세션을 끊지 않고 중간 `Move` 샘플만 병합하여 끊김 없는 드로잉을 유지합니다.

---

## 빠른 시작 (Quick Start)

### 1. 설치 파일 다운로드
[**공식 다운로드 페이지 (`strokespan.pyochang.online`)**](https://strokespan.pyochang.online/) 또는 [**GitHub Releases**](https://github.com/organic4597/strokespan/releases)에서 플랫폼에 맞는 파일을 받습니다.
- **iPad:** `StrokeSpan-iPad.ipa` (TrollStore 2.1+ 원클릭 설치 지원, iPadOS 16.0+)
- **Windows (10/11 x64):** `strokespan-windows-x64.zip` (`pencil-display.exe` 단일 실행 파일)
- **macOS (Apple Silicon / Intel):** `strokespan-macos-arm64.tar.gz` / `strokespan-macos-x64.tar.gz`

### 2. Windows GUI로 연결하기 (명령어 불필요)
1. `pencil-display.exe`를 **더블클릭**해 실행합니다.
2. 첫 실행 화면에서 센터 주소(`https://strokespan.pyochang.online`), 계정, 비밀번호, **PC 이름**을 입력해 로그인합니다.
3. 화면에 표시된 **6자리 승인 코드**를 iPad 앱의 **Approve a new PC** 칸에 입력하고 **Approve & Connect**를 탭합니다.
4. 이후부터는 Windows 트레이에 상주하며, iPad에서 **PC 카드 탭 한 번**으로 즉시 연결됩니다. 설정 창에서 언제든 **PC 이름·모니터·FPS(24~60)·해상도·화질**을 실시간 변경할 수 있습니다.

### 3. CLI / 수동 LAN 모드 (macOS 및 고급 사용자)
계정 로그인 없이 같은 네트워크에서 일회용 `wss://` 페어링 링크로도 연결할 수 있습니다.

```bash
# 모니터 목록 확인
./pencil-display --list-monitors

# 수동 로컬 WSS 실행 (출력된 wss:// 링크를 iPad Manual LAN 메뉴에 붙여넣기)
./pencil-display --listen 192.168.1.50:45902 --monitor 1

# 센터 계정 연동 CLI 실행 (macOS 등)
./pencil-display --listen 192.168.1.50:45902 --center https://strokespan.pyochang.online --email <계정> --name "MacBook"
```

---

## 플랫폼 지원 현황 (`v0.2.0-beta.3` 기준)

| 기능 영역 | Windows 10/11 (x64) | macOS (arm64 / x64) | iPadOS 16.0+ |
| --- | --- | --- | --- |
| **네이티브 GUI / 트레이** | `eframe/egui` + 시스템 트레이 상주 | CLI 지원 (`v0.4.0` 메뉴바 `.app` 예정) | SwiftUI 네이티브 앱 |
| **화면 캡처·전송** | GDI `StretchBlt` + 변경 감지 JPEG | `CGDisplayCreateImage` + JPEG | TLS SHA-256 지문 핀닝 WSS |
| **펜 입력 (필압·기울기)** | `InjectSyntheticPointerInput` (`WM_POINTER`) | `CGEvent` 포인터 주입 | 240Hz Apple Pencil 분리 수집 |
| **마우스 클릭 모드** | `SendInput` 다중 모니터 가상 좌표 | `CGEvent` 좌/우 클릭 | Pen / Tap 모드 즉시 전환 |
| **영속 신원·세션** | Windows DPAPI (`identity.bin`) | 파일 저장 (`v0.4.0` Keychain 예정) | 단일 원자적 Keychain (`session.v2`) |
| **USB 유선 연결** | `usbmuxd` CLI 및 GUI (개발 브랜치, 실기기 검증 전) | `usbmuxd` CLI 구현 | `Listen over USB` 실험 모드 |

---

## 로드맵 요약 (Roadmap)

| 단계 | 핵심 목표 |
| --- | --- |
| **Stage A · `v0.2.0`** | Windows 네이티브 GUI·트레이 + 영속 신원 + iPad 세션 유지·기기 관리 정식 출시 |
| **Stage B · `v0.3.0`** | Windows USB 유선 자동 감지·원클릭 GUI 연결, 부팅 시 무인 트레이 자동 시작, 인앱 업데이트 알림 |
| **Stage C · `v0.4.0`** | macOS Keychain 영속 신원, 화면/손쉬운 사용 권한 온보딩, macOS 메뉴바 상주 `StrokeSpan.app` |
| **Stage D · `v0.5.0`** | Dirty-Rect 부분 전송·커서 분리 저지연 엔진, iPad 플로팅 단축키 HUD, 필압 곡선, **iPad→PC 실시간 스트로크 미러링 기반** |
| **Stage E · `v0.6 ~ v1.0+`** | 가상 확장 세컨드 모니터(IDD), 원격 명시 허용 Relay, **AI 실시간 음성 대화 연동 화면 마킹·강조·발표 오버레이 캔버스** |

전체 세부 아키텍처와 작업 단위는 [**로드맵(`docs/ROADMAP.md`)**](docs/ROADMAP.md) 및 [**후속 상세 구현 계획서**](docs/superpowers/plans/2026-12-12-post-beta-roadmap-and-plan.md)에서 확인할 수 있습니다.

---

## 저장소 구조 및 개발 검증

| 경로 | 설명 |
| --- | --- |
| [`src/`](src/) | 데스크톱 호스트 엔진(`session`, `host_runtime`, `profile`, `identity`, `authorization`, `usb`) 및 Windows GUI(`gui.rs`) |
| [`src/desktop/`](src/desktop/) | Windows(`GDI`/`WM_POINTER`) 및 macOS(`CoreGraphics`/`CGEvent`) 네이티브 캡처·입력 백엔드 |
| [`center/`](center/) | 인증센터 서버(`axum`, `SQLite WAL`, `Argon2id`, `Ed25519` 티켓, 웹 다운로드 카탈로그) |
| [`ipad/`](ipad/) | iPadOS SwiftUI 클라이언트(`CenterSession`, `LoginCenter`, `DisplayConnection`, `PencilSurface`) 및 Swift 세션 검증 하네스 |
| [`docs/`](docs/) | 제품 정의, 로드맵, 브랜치·릴리스 정책(`main` 정식 / `develop` 개발·베타), 배포 이력 |

```bash
cargo fmt --all -- --check
cargo clippy --locked --workspace --all-targets -- -D warnings
cargo test --locked --workspace -- --test-threads=1
```
