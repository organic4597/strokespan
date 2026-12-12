# Windows PC 직접 개발 계획서 — USB 유선 연결 GUI 통합 (`v0.3.0`)

> 작성일: 2026-12-12 · 기준 브랜치: `develop` (작업 시 `feat/windows-usb` 분기 권장)
> 개발 환경: **Windows 10/11 PC (실제 USB 케이블 + iPadOS 16.5 실기기 직결)**
> 관련 코드: `src/usb.rs`, `src/usb_host.rs`, `src/gui.rs`, `src/host_runtime.rs`, `ipad/PencilDisplay/USBConnection.swift`, `ipad/PencilDisplay/PencilDisplayApp.swift`

---

## 1. 목적과 현재 코드 상태

### 1.1 왜 Windows PC에서 직접 개발하는가
- USB 유선 터널은 Windows의 **Apple Mobile Device Service (`usbmuxd`, `127.0.0.1:27015`)**와 실제 iPad 신뢰("이 컴퓨터를 신뢰") + 데이터 케이블 환경이 필요하므로 Windows 실기기에서 직접 개발·디버깅하는 것이 가장 정확합니다.

### 1.2 현재 구현되어 있는 것 vs 빠진 것
- **이미 구현됨:**
  - `src/usb.rs`: `usbmuxd` plist 프레이밍, `ListDevices` 조회, `Connect`(iPad 포트 `45903`, `DEVICE_PORT`) 터널 수립.
  - `src/usb_host.rs`: `ws://localhost/usb` WebSocket 연결, `{"usb_token": "..."}` 인증, `pencil_display::session::inject_samples` 기반 화면 캡처 및 펜/마우스 주입.
  - `ipad/PencilDisplay/USBConnection.swift`: iPad 측 로컬 포트 `45903` 리스너(`Listen over USB`) 및 32자리 16진수 `usb_token` 생성·검증.
- **현재 문제점 및 부족한 부분:**
  1. iPad에서 `Listen over USB`를 눌러도 **Windows GUI에 아무 반응/감지 UI가 없음** (별도로 PowerShell에서 `pencil-display.exe --usb`를 실행해야 함).
  2. `src/usb_host.rs`가 `rpassword::prompt_password`로 콘솔 stdin에서 32자리 긴 코드를 입력받도록 묶여 있어 GUI에서 호출 불가.
  3. `src/usb_host.rs`의 입력 채널이 구형 `mpsc::channel(64)`이며 `Move` 백프레셔 병합이 없어 연속 필기 시 끊길 위험이 있음(`src/session.rs`처럼 256 + `Move` 병합 필요).
  4. Apple Mobile Device Service 미설치/미실행(`ConnectionRefused`)과 케이블 미연결, iPad 미대기 상태가 사용자 친화적으로 구분되지 않음.

---

## 2. Windows PC 개발 환경 세팅

```powershell
# 1. 저장소 최신화 및 작업 브랜치 생성
git fetch origin
git switch develop
git pull origin develop
git switch -c feat/windows-usb

# 2. 기준 테스트 통과 확인
cargo test --locked --workspace -- --test-threads=1

# 3. Apple Mobile Device Service (usbmuxd) 포트 27015 확인
Test-NetConnection -ComputerName 127.0.0.1 -Port 27015
```

- `TcpTestSucceeded : True`가 나오면 Apple 드라이버/서비스가 준비된 상태입니다.
- `False`라면 iTunes 또는 Apple Devices(Microsoft Store) 설치 후 `Apple Mobile Device Service` 실행 상태를 확인하세요.

---

## 3. 단계별 상세 구현 계획

### Task W-USB-1: `src/usb.rs` — 기기 목록 조회 및 서비스 상태 분리
- **목표:** GUI가 2~3초 간격으로 백그라운드에서 USB iPad 연결 여부와 드라이버 상태를 논블로킹으로 조회할 수 있게 한다.
- **추가할 타입·함수 (`src/usb.rs`):**
  ```rust
  #[derive(Debug, Clone, PartialEq, Eq)]
  pub struct UsbDevice {
      pub device_id: u64,
      pub serial: String,
      pub product_id: Option<u64>,
  }

  #[derive(Debug, Clone, PartialEq, Eq)]
  pub enum UsbProbe {
      ServiceUnavailable,        // 127.0.0.1:27015 ConnectionRefused (드라이버/서비스 누락)
      Ready(Vec<UsbDevice>),     // 정상 감지 (0대 이상)
  }

  pub async fn probe_devices() -> Result<UsbProbe>
  pub async fn connect_device(device_id: u64) -> Result<Box<dyn UsbStream>>
  ```
- **주의사항:**
  - 기존 `pub async fn connect(serial: Option<&str>)` 시그니처는 CLI(`--usb`) 호환을 위해 유지하고, 내부 구현이 `probe_devices` + `connect_device`를 재사용하도록 리팩터링한다.
  - `ConnectionType == "USB"`인 항목만 필터링(Wi-Fi sync 항목 제외).
- **테스트:** `src/usb.rs` 단위 테스트에 `ListDevices` plist 파싱(USB/Network 혼합, 0대, 다중 기기) 케이스 추가.

### Task W-USB-2: `src/usb_runtime.rs` (신규) — UI 비의존 USB 세션 컨트롤러
- **목표:** `src/usb_host.rs`의 콘솔 의존(`rpassword`)을 분리하고, GUI와 CLI가 공유하는 `RunningUsbSession` 컨트롤러를 만든다.
- **추가할 구조 (`src/usb_runtime.rs`, `src/lib.rs`에 `pub mod usb_runtime;` export):**
  - `UsbPhase`: `Idle`, `Connecting`, `Streaming { serial: String }`, `Disconnected { reason: String }`, `Error { message: String }`.
  - `RunningUsbSession::start(device_id, serial, token, backend, display, interval) -> Result<Self>`:
    - `usb::connect_device(device_id)` → `tokio_tungstenite::client_async_with_config` → `{"usb_token": token}` 전송 및 `"ready"` 응답 확인.
    - **필기 안정화 적용 (필수):** `src/session.rs`와 동일하게 `mpsc::channel(256)` + `PenPhase::Move`(펜/마우스 드래그) `try_send` 병합 적용, 종료 시 `inject_samples`가 `stroke.release_all()`을 반드시 실행하도록 보장.
    - `stop(self)` 호출 또는 케이블 분리 시 캡처·펜 워커가 깔끔히 종료되어 Windows에 펜/마우스 눌림이 남지 않도록 보장.
- **테스트 (`tests/usb_runtime.rs` 신규):**
  - 로컬 TCP 목 WebSocket 서버를 상대로 정상 핸드셰이크, 잘못된 토큰 거부, 전송 중 강제 단절 시 `Stroke::release_all()` 호출 회귀 테스트 작성.

### Task W-USB-3: `src/gui.rs` — Windows GUI 유선(USB) 연결 카드 통합
- **목표:** 명령어 없이 Windows GUI 안에서 USB iPad 감지·선택·연결·해제를 완료한다.
- **구현 내용:**
  1. 백그라운드 `tokio` 태스크에서 3초 간격으로 `usb::probe_devices()` 호출 결과를 `WorkerEvent::UsbProbed(UsbProbe)`로 전달(UI 스레드 절대 블로킹 금지).
  2. GUI에 **유선(USB) 연결** 그룹 카드 추가:
     - `ServiceUnavailable` → *"Apple 기기 서비스가 감지되지 않았습니다. Microsoft Store에서 Apple Devices(또는 iTunes)를 설치하고 iPad에서 '이 컴퓨터를 신뢰'를 허용하세요."* 안내.
     - `Ready([])` → *"USB 케이블로 연결된 iPad가 없습니다. 데이터 케이블을 연결하세요."*
     - `Ready(devices)` → 기기 선택 드롭다운(1대면 자동 선택) + iPad USB 코드 입력란 + **`[USB로 연결]`** / **`[USB 연결 끊기]`** 버튼.
  3. USB 세션 시작 시 기존 무선 `RunningHost`와 충돌하지 않도록 캡처/펜 소유권을 명확히 전환(무선 호스트 일시 중지 또는 종료 후 USB 시작, USB 종료 시 선택 복구).
  4. *(권장 개선)* 32자리 16진수 코드 입력이 불편하므로, iPad `USBConnection.swift`와 협의해 **짧은 6자리 숫자 코드(로컬 USB 터널 한정, 3회 실패 시 코드 재생성 + rate-limit)**로 단순화하는 것도 함께 검토.

### Task W-USB-4: `ipad/PencilDisplay/USBConnection.swift` & `PencilDisplayApp.swift` 개선
- **목표:** iPad에서 USB 연결 상태(대기 / 신뢰 필요 / 연결 중 / 연결됨 / 분리됨)를 명확히 표시하고, 케이블 재연결 시 안정적으로 복구한다.
- **구현 내용:**
  - `USBConnection.swift`: 연결 끊김 시 `frame = nil`, `active = false`로 즉시 초기화하고, 리스너를 재시작 가능한 깨끗한 상태로 복귀.
  - `PencilDisplayApp.swift`: USB 카드의 안내 문구를 CLI(`--usb`) 대신 *"Windows StrokeSpan Host의 유선(USB) 연결에서 아래 코드를 입력하고 연결을 누르세요."*로 갱신.

### Task W-USB-5 (선택 동반 작업): Windows 자동 시작 (`src/autostart.rs`)
- `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`에 `"StrokeSpanHost" = ""<exe>" --minimized"` 등록/해제 체크박스 추가 (`--minimized` 시 트레이로 직행).

---

## 4. Windows PC 실기기 검증 체크리스트 (필수 — Wi-Fi OFF)

| 번호 | 시나리오 | 통과 기준 |
| --- | --- | --- |
| 1 | Apple 서비스 중지 상태에서 GUI 실행 | `ServiceUnavailable` 안내 표시, 크래시 없음 |
| 2 | iPad 데이터 케이블 연결 및 "이 컴퓨터를 신뢰" 허용 | 3초 이내 Windows GUI에 iPad 자동 표시 |
| 3 | **iPad Wi-Fi 완전 OFF (비행기 모드)** 후 USB 연결 | Wi-Fi 없이 화면 스트리밍 정상 출력 |
| 4 | `Pen` 모드 드로잉(Photoshop/Krita) & `Mouse` 모드 웹 텍스트 드래그 | 필압·기울기·좌/우 클릭·텍스트 드래그 정상 동작, `Reconnecting` 미발생 |
| 5 | **드로잉 중 USB 케이블 강제 분리** | Windows에 펜/마우스 눌림 고착 없음, GUI/iPad 상태가 깔끔히 해제 상태로 전환 |
| 6 | 케이블 재연결 후 다시 `[USB로 연결]` | 앱 재실행 없이 재연결 성공 |

---

## 5. 커밋 · 테스트 · PR 절차

```powershell
cargo fmt --all -- --check
cargo clippy --locked --workspace --all-targets -- -D warnings
cargo test --locked --workspace -- --test-threads=1
```

- 검증 통과 후 `feat/windows-usb` 브랜치를 푸시하고 `develop`으로 병합 → GitHub Actions `ci.yml` + `release.yml`로 베타 릴리스 생성.
