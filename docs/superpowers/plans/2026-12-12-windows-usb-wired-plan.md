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

### 2.1 사전 진단 기록 (2026-12-12, 구현 전)

| 구분 | 확인 결과 | 다음 조치 |
| --- | --- | --- |
| 소스 | 로컬 develop 및 origin/develop의 기준은 3930f29. feat/windows-usb 분기 완료 | 원격 DNS 실패, GitHub 연동 조회 404. 푸시 전 최신 develop과 대조 |
| 도구 | cargo, rustup 미발견. Swift 컴파일러는 있으나 iOS SDK 없음 | stable Rust, rustfmt, clippy, MSVC 및 Windows SDK 확인 후 기준 커밋과 변경본을 각각 검사 |
| 케이블 | 사용자 확인상 충전 중이며 신뢰 창이 뜨지 않음. 현재 연결된 PnP 목록에 VID_05AC 없음 | 잠금 해제 후 데이터 케이블과 본체 포트로 재검사. 이전 장치 기록은 현재 연결 근거에서 제외 |
| Apple 서비스 | 서비스 이름 조회 1060, TCP 27015 접속 실패 | Apple Devices 설치 및 서비스 상태 확인 후 ListDevices 요청. 포트 개방만으로 신뢰나 연결 성공을 판정하지 않음 |

### 2.2 실기기 연결 문제를 분리하는 순서

1. Windows에서 아래 읽기 전용 진단을 실행한다. 장치 일련번호와 USB 인증 코드는 검증 기록에 남기지 않는다.
2. USB 장치가 보이지 않으면 허브를 빼고 iPad 잠금을 해제한 뒤 다른 데이터 케이블과 포트를 각각 시험한다. 충전만으로 데이터 통신 가능 여부를 판단하지 않는다.
3. Windows에서 장치가 보이면 Apple Devices에서 iPad를 선택하고 신뢰 절차를 진행한다. 기존에 신뢰한 PC에서는 팝업이 생략될 수 있다. [Apple 기기 인식 안내](https://support.apple.com/ko-kr/108643)를 참고한다. 설정 초기화는 자동으로 하지 않는다.
4. 서비스 응답, USB 목록, iPad 앱의 Listen over USB, 포트 45903 연결, 인증 응답, 첫 화면 순으로 확인한다. 실패한 단계와 복구 결과를 기록한다. 실기기 연결이 막혀 있어도 로컬 모의 서버 검증은 별도로 진행한다.

```powershell
[bool](pnputil /enum-devices /connected /bus USB | Select-String 'VID_05AC')
sc.exe query "Apple Mobile Device Service"
Test-NetConnection 127.0.0.1 -Port 27015 -InformationLevel Quiet
Get-Command cargo, rustup, swiftc -ErrorAction SilentlyContinue
```

### 2.3 새 작업 환경에서만 실행할 준비 절차

이미 작업 브랜치가 있으면 아래 분기 명령을 반복하지 않는다.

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

- `TcpTestSucceeded : True`는 포트 응답만 의미한다. 실제 기기 목록은 별도로 확인한다.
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

### 3.1 구현 순서와 완료 조건

| 순서 | 변경 범위 | 다음 단계로 넘어가기 위한 확인 항목 |
| --- | --- | --- |
| 1 | usb.rs | USB만 선택, 0대·1대·다중·잘못된 응답 분리, CLI 직렬번호 선택 유지 |
| 2 | session.rs, host_runtime.rs | 무선 WebSocket 종료 신호 전달 후 캡처와 입력 워커 종료까지 대기. 스트림 점유권 반환 전 USB 시작 금지 |
| 3 | usb_runtime.rs, usb_host.rs, lib.rs, tests/usb_runtime.rs | 인증 전에는 캡처·입력 금지. 인증 거절, 강제 단절, 수동 중지에서 워커 종료와 Up 이벤트 검증 |
| 4 | gui.rs | 로그인 전에도 카드 표시. 조회 작업 중복 금지. 연결 중 취소, 트레이, 앱 종료, 재시도 경로 검증 |
| 5 | USBConnection.swift, PencilDisplayApp.swift | USB 단절 시 마지막 프레임 캐시가 무선 복구 배너를 띄우지 않도록 처리. 이전 연결의 콜백 무시 |
| 6 | README 및 검증 기록 | Windows CLI와 GUI, 기존 무선 연결, iPad 빌드, 아래 여섯 실기기 시나리오 확인 |

### 3.2 상태 전이와 예외 처리

- 장치 조회와 세션 상태는 독립적으로 관리한다. 조회 주기 3초, 응답 제한 3초. 정상 서비스에서 장치 표시 목표는 3초 이내다. 목록 갱신 실패만으로 진행 중인 스트림을 끊지 않는다.
- 대기 → 연결 중 → 스트리밍 → 종료 또는 오류 → 재시도. 연결 중에는 중복 실행을 막고 중지 요청을 허용한다. 장치가 바뀌면 이전 코드 입력을 지운다. 여러 대일 때는 명시적으로 고른 장치만 연결한다.
- USB를 시작하면 실행 중이던 무선 호스트를 종료한다. 두 워커 정리 후에만 USB 세션을 연다. USB 종료·실패 후에는 사용자가 호스트 시작 버튼으로 무선을 복구한다. 별도 로그인이나 네트워크 설정을 USB 연결 조건으로 두지 않는다.
- 터널 개설 제한 10초, WebSocket 및 인증 합계 5초, 프레임 쓰기 4초, 하트비트 간격 5초, 무응답 제한 20초. 캡처가 느려져도 수신 및 취소를 처리한다.
- 입력 큐 256개가 가득 차면 연속 펜 이동과 드래그 이동만 생략한다. Down, Up, 클릭은 최대 2초 대기 후 실패하면 세션을 정리한다. 강제 종료 시 입력 채널을 닫고 잔여 접촉 해제와 캡처 종료를 기다린다.
- 이번 범위에서는 기존 iPad 앱과 호환되는 32자리 코드를 유지하고 디스크에 저장하지 않는다. 6자리 전환은 실패 횟수 제한과 양쪽 버전 호환 설계가 필요하므로 별도 작업으로 둔다. 선택 항목인 자동 시작도 별도 변경으로 분리한다.

### 3.3 모의 검증 및 회귀 방지

- 로컬 TCP WebSocket 서버와 가짜 화면·입력 장치로 인증 메시지, ready 전후 워커 생성, 첫 프레임, 잘못된 토큰 거절을 확인한다.
- 펜 Down 후 TCP 강제 종료, 마우스 Drag Down 후 수동 중지에서 각각 해당 Up이 한 번 발생하는지 확인한다. 테스트 전체에 시간 제한을 둔다.
- 큐 포화 시 Move 누락은 허용하고 클릭이나 Up의 순서는 유지한다. 무선 세션 동작에도 같은 입력 처리 규칙을 적용한다.
- Swift 구문 검사와 실제 iPad 빌드 결과를 구분한다. iOS SDK가 있는 macOS에서 Xcode 빌드를 수행하고 테스트 기기에 설치한 버전을 기록한다.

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

### 2026-12-12 연결 재확인 및 개발본 실행

- Windows 탐색기의 내 PC에서 Apple iPad 표시 확인. Apple 기기 앱 설치와 실행도 확인했다. 이 결과만으로 usbmux의 목록 응답, 신뢰 완료, 스트리밍 성공을 판단할 수 없다.
- 다운로드한 기존 Windows 호스트는 LAN의 iPad 연결 대기 상태이며 유선 연결 카드가 없다. 개발본을 실행할 때 기존 호스트를 트레이에서 완전 종료한다. 기존 실행 파일과 사용자 설정은 그대로 둔다.
- 저장소 루트의 Windows PowerShell에서 다음 명령을 사용한다. 첫 명령은 서비스와 USB 목록만 확인하며 기기 코드나 일련번호를 출력하지 않는다. 두 번째 명령은 진단 후 Rust 검사와 Windows 릴리스 빌드를 실행한다. 기본 Cargo 출력 경로를 사용하는 경우 세 번째 명령으로 새 빌드를 연다.

```powershell
.\scripts\check-windows-usb.ps1 -ProbeOnly
.\scripts\check-windows-usb.ps1
.\target\release\pencil-display.exe
```

- iPad에서 Listen over USB를 켜고 Windows 개발본의 유선(USB) 연결에서 대상 기기를 선택한다. iPad에 표시된 32자리 코드를 입력하고 USB로 연결을 누른다. 실행 중인 무선 호스트가 중지되며 해제 후 호스트 시작으로 복구할 수 있다.
- 현재 작업 환경에서 PowerShell 실행이 차단돼 진단 스크립트, 빌드, 자동 테스트는 미실행이다. iPad용 수정본의 빌드와 설치도 별도로 확인해야 한다.

### 검증 기록 및 배포 기준

- 구현 전 기준 검사와 변경 후 검사 결과를 구분한다. 검증 기록에는 소스 커밋, Windows 및 iPadOS 버전, 사용한 앱 빌드, 시나리오 번호, 관측 결과, 실패 단계와 재시험 결과를 남긴다.
- 최초 상태는 Rust 검사 미실행, iPad 빌드 미실행, 실기기 1~6 미검증이다. 서비스 미등록 확인만으로 GUI 시나리오 1을 통과 처리하지 않는다.
- 필수 검사 실패 시 배포를 보류한다. 입력이 고착되거나 이중 캡처가 발생하면 USB 연결을 종료하고 기존 검증 빌드로 복귀한다. 사용자 설정과 저장된 기기 신원은 유지한다.
- 검증 후 작업 브랜치에서 develop 대상 PR을 연다. ci.yml은 PR과 develop/main 푸시에서 실행되며 iPad IPA 빌드는 수동 실행이다. release.yml은 v 태그 또는 수동 실행으로 동작하므로 develop 병합과 베타 배포는 분리한다.
