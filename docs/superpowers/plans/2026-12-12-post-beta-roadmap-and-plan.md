# StrokeSpan 후속 로드맵 상세 구성 및 단계별 구현 계획서

> 작성일: 2026-12-12 · 기준 커밋: `c686b0d` (`v0.2.0-beta.3`)
> 브랜치 기준: 개발·베타 `develop` (`/home1/strokespan-develop`) / 정식 배포 `main`
> 운영 경로: 101 서버 `/home1/strokespan`

---

## 1. 현재 아키텍처 구성도 (`v0.2.0-beta.3` 기준)

### 1.1 3-티어 모듈 분리 구조
- **인증센터 (`center/src/lib.rs`, `center/src/releases.rs`, `center/src/main.rs`)**
  - SQLite WAL 스키마: `users`, `logins`, `hosts`, `host_state`(승인 여부·장기 `host_token` 해시·`endpoints`·`last_seen`), `refresh`(30일 미사용 만료·회전·grace 복구).
  - 주요 API:
    - `POST /v1/auth/login`, `POST /v1/auth/refresh`, `POST /v1/auth/logout`
    - `GET /v1/devices` (`legacy` 플래그 포함), `POST /v1/devices`, `DELETE /v1/devices/{id}`
    - `POST /v1/devices/{id}/approval` (호스트 토큰 기반 6자리 승인 코드 재발급, 분당 5회 제한)
    - `POST /v1/devices/{id}/heartbeat` (`endpoints`, `fingerprint`, `name` 실시간 갱신 + `approved` 반환)
    - `POST /v1/pairing/redeem`, `POST /v1/sessions/{id}` (단일 사용 Ed25519 연결 티켓 발급)
- **데스크톱 호스트 (`src/`)**
  - **코어 라이브러리 (`pencil_display`)**:
    - `identity.rs`: Windows DPAPI 암호화 `identity.bin` 원자적 읽기/쓰기.
    - `profile.rs`: 비비밀 설정 `profile.json` (`center_origin`, `account`, `device_name`, `listen_ip`, `monitor_index`, `fps`, `max_dim`, `jpeg_quality`, `minimize_to_tray`) + `HostPhase` 상태 모델.
    - `authorization.rs`: Ed25519 티켓 검증기(`DirectVerifier`) + 디스크 기반 재사용 방지 저장소(`TicketStore`).
    - `session.rs`: TLS 1.2/1.3 자체 서명 인증서 핀닝 WSS 서버, 백프레셔 `Move` 드롭/병합, 일시적 펜 주입 오류 내성, 실시간 연결 상태(`connected_rx`) 발행.
    - `host_runtime.rs`: UI 비의존 호스트 컨트롤러(`RunningHost`, `ApprovalRenewer`, LAN IPv4 자동 감지).
  - **실행 계층 (`bin`)**:
    - `gui.rs` (`#[cfg(windows)]`): 인자 없이 실행 시 `FreeConsole` + 단일 인스턴스 뮤텍스 + `eframe/egui` 설정/상태 창 + `tray-icon` 트레이 상주.
    - `host.rs` / `usb_host.rs`: 명시적 CLI 실행 및 Mac 호스트/USB 실험 모드 유지.
- **iPad 클라이언트 (`ipad/PencilDisplay/`)**
  - `CenterSession.swift`: `CenterSessionEngine` — 원자적 Keychain(`session.v2`), 로그인/만료/네트워크 오류 분리, 단일 refresh 병합, `generation` 기반 stale 응답 격리.
  - `LoginCenter.swift` & `PencilDisplayApp.swift`: 계정 로그인 기본 홈, 25초 주기 자동 상태 갱신, 구버전(`legacy`) 배지, 확인 다이얼로그 후 기기 삭제, 6자리 코드 승인·직접 연결.
  - `DisplayConnection.swift` & `PencilSurface.swift`: TLS 지문 핀닝 WSS 수신기, `Move` 샘플 병합, 8초 2회 연속 실패 핑 정책, Apple Pencil 필압·기울기 및 손가락 탭 클릭 분리.

---

## 2. 이후 단계별 상세 구성 및 구현 계획

### Stage A · `v0.2.0` 정식 릴리스 승격 (단기 최우선)

**목표:** 현재 배포된 `v0.2.0-beta.3`의 Windows GUI · iPad · Mac CLI 실기기 검증 결과를 마감하고 `main` 정식 `v0.2.0`으로 승격한다.

- **Task A-1: 실기기 검증 피드백 수렴 및 마감 패치**
  - 확인 항목:
    1. Windows GUI 더블클릭 실행 → 계정 연결 배너 / PC 이름 변경 → iPad 목록 즉시 반영 여부.
    2. Photoshop / Krita / Clip Studio 등에서 연속 빠른 스트로크 입력 시 `Reconnecting` 배너 미발생 및 필압·기울기 정상 반영 여부.
    3. Windows 호스트 종료(트레이 Quit) 후 재실행 시 6자리 코드 재입력 없이 iPad 카드 원탭 재접속 여부.
    4. Mac 호스트(`strokespan-macos-arm64.tar.gz` / `x64`) 기본 실행 및 연결 검증 결과 반영.
  - 발견된 결함은 `develop`에서 재현 테스트(RED→GREEN)와 함께 패치.
- **Task A-2: `v0.2.0` 정식 승격 및 운영 동기화**
  - `docs/testing/v0.2.0.md`에 실기기 검증 결과 기록.
  - `develop` → `main` fast-forward 병합 후 `v0.2.0` 정식 태그 푸시(또는 동일 커밋 검증 IPA 포함 정식 Release 게시).
  - 101 `/home1/strokespan` 센터 바이너리 및 공개 다운로드 카탈로그 정식 `v0.2.0` 전환 확인.

---

- **Task A-3 (구현 예정): `Smart` 앱 자동 감지 입력 + 두 손가락 휠 스크롤 + 이중 손바닥 방지**
  - **Windows 활성 앱 감지 (`Smart` 기본 모드):** 커서/포커스 창 프로세스명을 조회해 일반 앱(Chrome·Edge·VS Code·탐색기 등)에서는 Apple Pencil을 실제 마우스 좌클릭 드래그(텍스트 선택·창 이동)로, 드로잉 앱(Photoshop·Krita·Clip Studio·OneNote·그림판 등, GUI에서 목록 편집 가능)에서는 `WM_POINTER` 필압·기울기 펜으로 자동 전환(수동 `Pen`/`Mouse` 고정 토글 유지).
  - **두 손가락 위/아래 드래그 → 마우스 휠 스크롤:** 프로토콜에 휠 이벤트(`scroll_y`) 추가, Windows `SendInput(MOUSEEVENTF_WHEEL)` 및 macOS `CGEventCreateScrollWheelEvent`로 웹·코드·문서 부드러운 스크롤 지원.
  - **이중 손바닥 방지:** `Smart`/`Pen` 모드 1손가락 무시, 두 손가락 스크롤·마우스 모드에 `touch.majorRadius > 28pt` 필터 + 펜 사용 직후 1.2초 Writing Guard + iPadOS 4면 시스템 제스처 지연 + 상단 바 접기/펼치기 적용.

---

### Stage B · `v0.3.0` Windows USB 유선 연결 GUI 통합 & 상주 고도화

**목표:** 터미널 명령 없이 Windows GUI 안에서 USB 케이블 연결까지 원클릭으로 처리하고, PC 부팅 시 무인 상주 환경을 완성한다.

- **Task B-1: USB 기기 탐색기 및 상태 머신 분리 (`src/usb_runtime.rs` 신규)**
  - 변경 파일: `src/usb.rs`, `src/usb_host.rs`, `src/usb_runtime.rs`(신규), `tests/usb_runtime.rs`(신규).
  - 상세 구성:
    - Windows Apple Mobile Device Service (`127.0.0.1:27015` usbmuxd) 소켓 연결 가능 여부와 연결된 iPad 기기 목록(`DeviceID`, `SerialNumber`, 연결 타입 USB)을 비동기 폴링/감지.
    - 서비스 미설치·미실행(`ConnectionRefused`)과 케이블 미연결(기기 0대), iPad 앱 미대기(`Listen over USB` 미실행) 상태를 명확한 열거형(`UsbStatus`)으로 구분.
    - 케이블 분리 시 활성 세션의 `Stroke::release()`가 즉시 호출되어 Windows에 펜 눌림이 남지 않도록 보장하는 회귀 테스트 추가.
- **Task B-2: Windows GUI + iPad 유선 연결 UX 통합 (`src/gui.rs`, `USBConnection.swift`, `PencilDisplayApp.swift`)**
  - 상세 구성:
    - Windows GUI에 **유선(USB) 연결 카드** 추가: iPad 감지 시 `[USB로 연결]` 버튼 활성화, 미설치 시 Apple Mobile Device Support 설치 안내 표시.
    - 기존 무선 호스트와 USB 세션을 `HostController`에서 상호 배타/안전 전환으로 관리.
    - iPad 홈 화면에서 USB 연결 상태를 상단 보조 카드에 명확히 노출하고, 대기·연결 중·신뢰 필요·연결됨 안내 문구를 정비(계정 로그인 없이도 로컬 케이블 페어링 또는 자동 세션 수립 지원).
- **Task B-3: Windows 로그인 시 자동 시작 & 업데이트 알림**
  - 변경 파일: `src/autostart.rs`(신규, `#[cfg(windows)]`), `src/profile.rs`, `src/gui.rs`, `ipad/PencilDisplay/LoginCenter.swift`.
  - 상세 구성:
    - `profile.json`에 `start_on_login: bool` 추가, Windows 레지스트리 `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`에 `"StrokeSpanHost" = ""<exe경로>" --minimized"` 등록/해제 구현.
    - `--minimized` 실행 시 창을 띄우지 않고 트레이 아이콘만 생성한 뒤 저장된 `identity.bin`으로 즉시 `WaitingForIpad` 상태 진입.
    - 센터 `GET /api/releases/latest` 응답과 현재 앱 버전을 대조해 새 정식/베타 버전이 있으면 Windows GUI 상단과 iPad 홈에 업데이트 안내 배지 표시.
- **완료·검증 기준:** Wi-Fi를 끈 iPad + Windows 단일 데이터 케이블 연결에서 화면 전송·필압·클릭·케이블 탈부착 복구 실기기 통과, Windows 재부팅 후 무인 트레이 시작 확인.

---

### Stage C · `v0.4.0` macOS 네이티브 메뉴바 앱 & Keychain 영속 신원

**목표:** Windows에서 검증된 `HostController`·`Profile` 구조를 macOS로 확장하여 Mac에서도 명령어 없는 메뉴바 앱과 안전한 Keychain 신원 보관을 제공한다.

- **Task C-1: macOS Keychain 영속 신원 암호화 (`src/identity.rs`)**
  - `#[cfg(target_os = "macos")]`에서 `Security.framework` (`SecItemAdd` / `SecItemCopyMatching` / `SecItemUpdate`)를 사용해 `identity` 페이로드 또는 마스터 키를 macOS Keychain에 보관(기존 개발용 파일이 있으면 1회 안전 마이그레이션).
- **Task C-2: macOS 권한 진단 및 온보딩 (`src/desktop/macos.rs`)**
  - 화면 캡처 권한(`CGPreflightScreenCaptureAccess` / `CGRequestScreenCaptureAccess`)과 입력 주입 손쉬운 사용 권한(`AXIsProcessTrusted`) 확인 API를 노출.
  - 권한 누락 시 빈 검은 화면이나 무응답 대신 GUI에서 정확한 권한 상태와 `x-apple.systempreferences:` 설정 열기 버튼을 제공.
- **Task C-3: macOS GUI·메뉴바 상주 및 `.app` 번들 패키징 (`Cargo.toml`, `src/gui.rs`, `src/main.rs`, `release.yml`)**
  - `eframe` + `tray-icon` 의존성을 `#[cfg(any(windows, target_os = "macos"))]`로 확장.
  - `release.yml`에서 `StrokeSpan.app` 번들(`Contents/MacOS/pencil-display`, `Contents/Info.plist`, ad-hoc 서명)을 생성해 `strokespan-macos-arm64.zip` / `x64.zip`으로 배포.
- **완료·검증 기준:** MacBook에서 터미널 없이 `StrokeSpan.app` 실행 → 권한 안내 → 계정 로그인 → iPad 무선/유선 연결 및 재실행 무코드 재접속 통과.

---

### Stage D · `v0.5.0` 초저지연 스트리밍 엔진 & 드로잉 프로 도구

**목표:** 실제 드로잉 체감 지연과 무선 대역폭을 줄이고, 아티스트가 키보드 없이 iPad 단독으로 작업할 수 있는 드로잉 도구를 추가한다.

- **Task D-1: 성능 계측 기준선 및 Dirty-Rect 타일 전송 (`src/protocol.rs`, `src/desktop/`, `DisplayConnection.swift`)**
  - 프로토콜 협상 버전(`v2` 프레임 헤더) 도입(구버전 전체 프레임 JPEG와 하위 호환).
  - 화면을 64×64 또는 128×128 블록으로 비교해 변경된 바운딩 영역(Dirty Rect)만 JPEG 인코딩·전송, iPad에서 캔버스 텍스처 부분 합성.
  - 시스템 커서 위치·형태 메타데이터를 별도 경량 메시지로 분리해 `capture_layered` 깜빡임 제거.
  - (선택) 전체 화면 스크롤·영상 재생 시 하드웨어 H.264 저지연 인코더 전환 실측 비교.
- **Task D-2: iPad 플로팅 퀵 단축키 HUD & 필압 곡선 보정 (`PencilSurface.swift`, `DisplayConnection.swift`, `src/desktop/`)**
  - 화면 가장자리로 접고 끌 수 있는 미니 단축키 팔레트(`Undo`, `Redo`, `Space`, `Alt`, `Shift`, `[` `]`, 모니터 전환).
  - 키 입력 프로토콜 메시지 추가 시 **세션 종료/취소 시 눌린 수식키(`Ctrl`/`Alt`/`Shift`/`Space`) 자동 Key-Up 보장** 로직을 `inject_samples` 정리 경로에 필수 포함.
  - iPad 내 3점 베지어/감마 기반 필압 곡선 프리셋(부드럽게 / 표준 / 단단하게) 및 Apple Pencil 2세대 측면 더블탭(`UIPencilInteraction`), Hover 좌표 미리보기 지원.

---

### Stage E · `v0.6.0 ~ v1.0` 가상 확장 모니터 · 원격 릴레이 · 운영 완성

- **Task E-1: Windows 가상 확장 디스플레이(Indirect Display Driver) 연동 및 iPad 내 실시간 모니터 전환**
  - 물리 모니터 복제뿐 아니라 iPad 해상도 맞춤 가상 세컨드 스크린 생성·해제 연동 및 스트리밍 중 모니터 즉시 전환 API.
- **Task E-2: UIPI(관리자 권한 앱) 입력 보조 구성**
  - 표준 사용자 세션 GUI는 유지하되, 관리자 권한 앱 위에서도 펜/마우스 주입이 필요한 사용자를 위한 선택적 서명 서비스/작업 스케줄러 헬퍼 구조 설계.
- **Task E-3: 사용자 명시 허용형 외부 원격 Relay**
  - 외부 네트워크 접속 시에만 양측 명시 동의 하에 암호화 릴레이 세션을 여는 선택 기능(기본 비활성, 로컬망 직접 연결 실패 시 무단 릴레이 전환 금지).
- **Task E-4: 운영 관측성 및 완전 자동 릴리스 파이프라인**
  - 센터 구조화 감사 로그(비밀정보 마스킹), Cloudflare `CF-Connecting-IP` 신뢰 경계 기반 실IP Rate-Limit, 정식 태그 푸시 시 macOS runner의 신규 IPA 빌드까지 단일 파이프라인으로 통합.

---

### Stage F · `v1.0+` (North Star) 양방향 라이브 패드 & AI 실시간 멀티모달 마킹 캔버스

**목표:** iPad를 단순 보조 모니터가 아닌, 어디서든 들고 다니며 실시간 필기를 컴퓨터에 투영하고 **AI와 대화하며 화면 위에 바로 마킹·수정·강조·발표할 수 있는 AI 시대의 시각적 진입점**으로 확장한다.

- **Task F-1: iPad → 데스크톱 실시간 스트로크 미러링 & 투명 오버레이 렌더러**
  - iPad의 독립 화이트보드/트레이패드 모드 또는 미러링 화면 위에 그리는 스트로크 벡터(`PenSample` 스트림 + 색상/하이라이터/레이저 포인터 도구)를 데스크톱의 투명 클릭-스루 오버레이 창(또는 전용 뷰어 창)에 1:1 실시간 렌더링.
  - 발표·코드 리뷰·디자인 피드백 시 데스크톱 화면 어느 곳이나 펜으로 자유롭게 밑줄·박스·주석을 그릴 수 있는 **Live Annotation Layer** 제공(원탭 지우기·영역 캡처 포함).
- **Task F-2: AI 에이전트 연동 멀티모달 컨텍스트 패킷 (`Voice + Screen ROI + Pen Markup`)**
  - 사용자가 AI와 음성/채팅으로 대화하면서 펜으로 마킹·강조·수정한 영역(Bounding Box + 원본 화면 크롭 + 펜 마킹 합성 이미지 + 스트로크 좌표/순서 메타데이터)을 실시간 컨텍스트로 패키징하는 로컬 브리지 API(MCP / WebSocket 이벤트) 설계.
  - 휴대하며 집/연구실 어디서든 iPad 화면으로 AI 작업 결과를 모니터링하고, 펜 마킹과 음성 발화만으로 즉각적인 수정·개선 지시를 내리는 워크플로 완성.
