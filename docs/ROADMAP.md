# StrokeSpan 포괄적 개발 로드맵 (v0.1.x → v1.0)

> 기준일: 2026-12-11 · 기준 릴리스: `v0.1.1`  
> 관련 문서: [제품 정의](PRODUCT.md) · [연결·로그인 센터 계획](connection-plan.md) · [운영 서버 구축 계획](server-deployment.md)

## 실행·진행 현황

목표를 작업 ID, 현재 증빙, T0~T6 테스트 단계, 버전별 출시 조건으로 나눈 문서는 [로드맵별 구현·검증 계획](superpowers/plans/2026-12-11-roadmap-execution.md)에 둡니다.

- 현재 배포: `v0.1.2` 관리 CLI 핫픽스가 101에 적용됐습니다. Windows/iPad 실기기 기준선은 v0.1.1 인계 기록이며 Mac/USB는 검증 대기입니다.
- 진행 중: **Phase 1 / v0.2.0**. P1-00 설계를 승인했고 영속 신원·heartbeat·refresh·iPad 카드 코드를 반영했습니다. 설계 대조·회귀 보강·새 IPA 검증이 남았습니다.
- 2026-12-11 우선순위 변경: **Windows 호스트 + 인증센터 + 새 IPA**를 먼저 완성합니다. Mac은 Windows의 기능·플로우·구조를 확정한 뒤 포팅하고 실제 Mac에서 검증하며, Mac 미완료를 Windows 출시 차단 조건으로 두지 않습니다. 기존 Mac 코드·CI는 보존합니다.
- 관리 CLI `set-password`, `remove-user`, `list-users`, `list-devices`는 v0.1.2에 포함됐습니다. v0.2.0 Rust CI는 `f1f507f`에서 Linux/Windows/macOS 모두 통과했습니다([실행 48760032165](https://github.com/organic4597/strokespan/actions/runs/48760032165)). Swift 빌드·실기기 검증 증빙은 아닙니다.
- v0.2.0은 미게시이며 101은 변경하지 않았습니다. [실기기 체크리스트](superpowers/plans/2026-12-11-v0.2-device-checklist.md)와 새 IPA 검증 전에는 출시하지 않습니다.
- 진행은 **설계 / 구현 / 자동 테스트 / 실기기 / 배포**를 따로 기록합니다. CI 통과를 전체 지원 완료로 세지 않습니다.
- IPA 이월 패키징과 새 Swift 소스 빌드는 구분합니다. iPad 코드 변경 버전은 새 IPA 빌드·설치가 출시 조건입니다.
- 아래의 “완료”는 v0.1.x 기준 기능 상태입니다. 후속 버전 목표 또는 이번 작업의 신규 재검증 결과가 아닙니다.

---

## 1. 제품 비전과 3-티어 아키텍처

StrokeSpan은 iPad + Apple Pencil을 Windows / macOS 데스크톱의 저지연 드로잉 디스플레이로 사용하는 도구이며, 다음 3개 구성 요소로 동작합니다.

1. **인증센터 (`strokespan-center`) — 운영 서버**: 계정 로그인, 기기 등록, 6자리 최초 페어링 코드 검증, 일회용 Ed25519 연결 티켓 발급, 릴리즈 배포 페이지를 담당합니다. **화면 영상과 펜 데이터는 서버를 거치지 않습니다.**
2. **데스크톱 호스트 (`pencil-display`) — Windows / macOS**: 백그라운드 트레이(Windows 우측 하단) / 메뉴 막대(macOS 우측 상단) 상주 앱 형태로 동작하며, 모니터 캡처 전송 및 OS 펜·마우스 입력 주입을 담당합니다.
3. **클라이언트 (`StrokeSpan`) — iPadOS**: 로그인 후 등록된 데스크톱 아이콘을 선택해 로컬 네트워크(`WSS`) 또는 USB 케이블로 직접 연결하여 화면 표시와 Apple Pencil 필압·기울기 입력을 전송합니다.

### 핵심 사용자 경험 목표

- **통합 로그인 진입점**: Windows, macOS, iPadOS 모두 동일한 로그인 센터 흐름을 거쳐 계정에 연결합니다.
- **1회 등록 · 무재입력 재접속**: 새 PC를 처음 연결할 때만 6자리 코드를 한 번 승인하면, 이후 PC 재부팅·앱 재실행 뒤에도 재등록이나 비밀번호 재입력 없이 iPad에서 PC 아이콘을 탭하는 것만으로 즉시 접속합니다.
- **Tailscale 방식의 백그라운드 상주**: 데스크톱 호스트는 CLI 창을 띄워 두는 방식에서 벗어나 시스템 트레이 / 메뉴 막대 아이콘으로 상주하며 연결 상태·모니터·품질을 제어합니다.

---

## 2. 현재 달성 기준선 (`v0.1.1`, 2026-12-11 기준)

| 영역 | 완료 상태 | 비고 |
| --- | --- | --- |
| 프로토콜·스트리밍 코어 | **완료** | HTTPS/WSS + 자체 TLS 지문 핀닝 + JPEG 델타 전송 + 512B 이하 펜 JSON |
| Windows 호스트 엔진 | **실기기 검증** | GDI 다중 모니터(음수 좌표 포함) 캡처 + `InjectSyntheticPointerInput` 필압·기울기 + `SendInput` 클릭 |
| macOS 호스트 백엔드 | **빌드·CI 통과** | `CGDisplayCreateImage` + `CGEvent` 구현 (`macos-arm64`, `macos-x64` 릴리스 아티팩트 제공, 실기기 검증 대기) |
| USB 유선 모드 | **구현(실험적)** | Apple `usbmuxd` 터널 + 32자리 로컬 코드 프레이밍 (실기기 검증 대기) |
| 로그인 센터 (`strokespan-center`) | **운영 가동 중** | Rust/Axum + SQLite WAL + Argon2id + Ed25519 티켓 + 일반 ID/8자 이상 비밀번호 지원 |
| 웹 릴리즈·다운로드 페이지 | **운영 가동 중** | `GET /`, `/releases`, `/api/releases/latest`, `/downloads/*`, `SHA256SUMS.txt`, TrollStore 원클릭 설치 링크 |
| CI/CD 파이프라인 | **완료** | Linux/Windows/macOS 3-OS CI 및 태그 기반 다중 플랫폼 릴리스(`v0.1.1`) |
| iPadOS 실기기 확인 | **실기기 검증** | iPadOS 16.5 + TrollStore 2.1.1 설치, 센터 로그인, PC 페어링 코드 교환 및 직접 연결 확인 |

---

## 3. 단계별 로드맵

### Phase 1 · 1회 등록 영속 신원 & 원클릭 재접속 (Zero-Re-Pairing UX)

현재는 호스트를 재실행할 때마다 새 TLS 인증서를 생성하므로 iPad에서 6자리 코드를 다시 입력해야 합니다. 이를 해소해 **최초 1회 코드 등록 후 영구 재접속**을 구현합니다.

- **영속 호스트 신원 및 인증서 보관**
  - 호스트별 영구 장치 키(`host_secret` / TLS 키쌍 + 고정 `fingerprint`)를 로컬 보안 저장소에 보관합니다.
  - 우선 Windows: DPAPI(`CryptProtectData`) 암호화 파일. 테스트용 키 파일은 권한 `0600`을 적용합니다. macOS Keychain 포팅은 후속 단계입니다.
- **호스트 장치 토큰 및 자동 엔드포인트 갱신**
  - 최초 1회 로그인 + 6자리 코드 승인 시 서버가 호스트 전용 장기 `host_token`(회전·폐기 가능)을 발급합니다.
  - 이후 PC 재부팅·앱 재실행·IP 변경 시 비밀번호 재입력 없이 `POST /v1/devices/{id}/heartbeat`로 현재 LAN IPv4 후보 목록(`endpoints[]`)과 온라인 상태를 자동 갱신합니다.
- **클라이언트 세션 지속 및 자동 갱신**
  - iPad 로그인 토큰을 Keychain에 저장하고 Refresh 토큰 회전(`/v1/auth/refresh`)을 도입해 매번 비밀번호를 다시 치지 않도록 개선합니다.
  - iPad 홈 화면에 등록된 데스크톱을 **아이콘 + 온라인/오프라인 배지 카드**로 표시하며, 탭 한 번으로 티켓 발급 → 직접 연결합니다.
- **센터 관리 CLI 보완 (운영 P0)**
  - `set-password <account>`, `remove-user <account>`, `list-users`, `list-devices` CLI 서브커맨드 추가.

### Phase 2 · Windows 백그라운드 트레이 앱 우선 (Tailscale UX)

CLI 터미널 실행 방식을 데스크톱 상주형 GUI 앱으로 전환합니다.

- **Windows 시스템 트레이 앱 (우측 하단 알림 영역)**
  - 트레이 상주 프로세스: 연결 대기 / iPad 연결됨 / 오프라인 상태별 트레이 아이콘 표시.
  - 트레이 메뉴: 로그인 상태 및 계정 표시, 6자리 최초 등록 코드 모달/복사, 모니터 선택(`Monitor 1/2/3`), FPS(`24/60`)·해상도(`max-edge`)·화질(`quality`) 전환, Windows 시작 시 자동 실행 토글, 로그 폴더 열기, 종료.
- **macOS 메뉴 막대(Menu Bar) 앱 (우측 상단, Windows 안정화 후 포팅)**
  - `.app` 번들 패키징([`StrokeSpan.icns`](../assets/StrokeSpan.icns) 적용), Dock 아이콘 숨김(`LSUIElement`) 옵션 지원.
  - 화면 기록(Screen Recording) / 손쉬운 사용(Accessibility) 권한 상태 점검 및 시스템 설정 바로가기 안내.
- **경량 설정/로그인 창 & 웹 로그인 흐름 통합**
  - Windows·macOS 모두 첫 실행 시 로그인 센터 주소(`https://strokespan.pyochang.online` 기본값/기억)와 계정 로그인 창(또는 브라우저 로그인 페이지 승인 흐름)으로 진입합니다.
  - 초기 등록이 끝난 뒤에는 창을 닫아도 트레이/메뉴바에서 계속 대기합니다.

### Phase 3 · Windows/iPad UI·USB 검증 우선, Mac은 후속 포팅

- **로그인 페이지 기반 통합 인증 UX**
  - 센터 웹에 계정 로그인·기기 등록 승인 페이지(`/login`, `/pair` 등)를 제공해 Windows·macOS·iPadOS 어디서든 동일한 계정·기기 관리를 경험할 수 있게 합니다.
  - 사용자가 자신의 등록 PC/iPad 목록 확인 및 원격 해지(`/v1/devices/{id}`) 가능.
- **iPad 앱 UI 개편**
  - 등록된 PC 카드 그리드(Windows/Mac 아이콘, 마지막 접속 시각, LAN/USB/원격 경로 상태 표시).
  - 그리기 방해 없는 엣지 스와이프/플로팅 미니 HUD: 연결 상태(RTT ms, FPS), **Pen / Tap** 모드 전환, 화면 확대/이동 잠금, 빠른 단축키 팔레트 토글.
- **macOS 실기기 완전 검증(Windows 플로우 확정 후 별도 진행)**
  - Apple Silicon / Intel Mac에서 `ScreenCaptureKit`(macOS 12.3+ 고성능 캡처) 전환 검토 및 `CGEvent` 펜 필압·틸트·클릭 실기기 검증.

### Phase 4 · 전송 성능, 펜 기능 확장 & 원격 연결 (추가 개선 백로그)

#### A. 저지연 화면 전송 & 화질 개선
- **Dirty-Rect / 타일 기반 부분 전송**: 전체 JPEG 대신 변경된 사각형 영역만 전송해 정지·부분 브러시 작업 대역폭과 CPU 사용량 절감.
- **선택적 H.264 / HEVC 하드웨어 스트리밍**: MediaFoundation(Windows) / VideoToolbox(macOS) + iOS VideoToolbox 기반 저지연 스트림 옵션 (기존 JPEG 경로와 A/B 레이턴시 비교 후 채택).
- **하드웨어 커서 분리 렌더링**: 화면 픽셀에 커서를 합성하지 않고 좌표·모양 패킷만 별도 전송해 커서 깜빡임 제거 및 60fps+ 반응성 확보.

#### B. Apple Pencil & 작업 흐름 기능 확장
- **필압 커브 튜닝 & 기울기/방위각 보정**: Photoshop, Clip Studio Paint, Krita 등 앱별 필압 커브 프리셋 및 데드존 조정.
- **펜 제스처 & 퀵 액션**: Apple Pencil 2세대 더블탭(지우개/브러시 전환 등 단축키 매핑), 지원 기기 Apple Pencil Hover 커서 미리보기, 화면 가장자리 플로팅 퀵 바(`Undo`, `Redo`, `Space 팬`, `Alt 스포이드`, `브러시 크기`).
- **Windows UIPI(관리자 권한 앱) 대응**: Windows 서비스 또는 UIAccess 매니페스트 서명 경로 검토로 관리자 권한으로 실행된 드로잉 앱에도 펜 주입 지원.
- **다중 모니터 전환 & 가상 확장 모니터(옵션)**: iPad 화면에서 호스트 모니터 전환 또는 Windows Virtual Display Driver 연동을 통한 캔버스 전용 확장 화면 지원.

#### C. 연결 탄력성 & 원격 접속
- **다중 네트워크 후보 탐색**: 호스트가 여러 NIC(유선 LAN + Wi-Fi + Tailscale/핫스팟) IP를 센터에 함께 보고하고, iPad가 병렬 프로브로 가장 빠른 직접 경로를 자동 선택.
- **USB 유선 모드 실기기 검증 및 자동 우선 전환**: `usbmuxd` 기반 iPadOS 16.5 실기기 검증 완료 후, 케이블 연결 감지 시 Wi-Fi보다 유선을 우선 연결.
- **외부 네트워크용 선택적 Relay 모드**: 동일 LAN 도달이 불가능하고 사용자가 명시적으로 원격 접속을 허용한 경우에만 양쪽 아웃바운드 WSS로 중계(로컬 세션을 몰래 릴레이로 전환하지 않는 원칙 유지).

#### D. 센터 운영·보안·배포 자동화
- **관측 가능성**: 구조화 감사 로그(성공/실패, 계정 ID, 클라이언트 IP), `/metrics`(Prometheus) 엔드포인트.
- **프록시 단위 보안 강화**: `X-Forwarded-For` / `CF-Connecting-IP` 기반 실IP 인식 rate-limit 및 fail2ban 연동 템플릿.
- **인앱 업데이트 알림**: 호스트·iPad가 센터의 `/api/releases/latest`를 확인해 새 버전(`vX.Y.Z`) 배포 시 업데이트 안내 및 원클릭 이동.
- **iPad IPA 자동 빌드 파이프라인**: macOS CI 또는 서명 환경에서 `StrokeSpan-iPad.ipa`를 매 태그마다 직접 빌드·검증하도록 고도화.

---

## 4. 릴리즈 마일스톤 목표

| 마일스톤 | 핵심 목표 | 완료 기준 |
| --- | --- | --- |
| **v0.1.x** *(현재)* | 로그인 센터 운영 + 웹 릴리즈 페이지 + 실기기 검증 | 101 서버 가동, `v0.1.1` 전 플랫폼 배포, Windows ↔ iPadOS 16.5 연결 확인 |
| **v0.2.0** | 1회 등록 영속 신원 & 원클릭 재접속 | PC 재실행 후 코드 재입력 없이 iPad 아이콘 탭만으로 2초 내 재연결 |
| **v0.3.0** | Windows 트레이 상주 앱 | CLI 없이 트레이 아이콘으로 로그인·등록·모니터 선택·자동 실행 제어 |
| **v0.4.0** | Windows/iPad UI 개편 + Windows USB 실기기 검증 | Windows ↔ iPad 유·무선 검증과 새 IPA 설치 통과 |
| **Mac 후속 포팅** | 확정된 Windows 기능·플로우 이식 | MacBook ↔ iPad 유·무선과 메뉴바·권한을 실제 Mac에서 검증. 최종 목표는 4조합 지원 |
| **v0.5.0+** | 부분 전송/하드웨어 코덱·퀵 단축키·선택적 원격 릴레이 | 지연 p95 개선 측정, 외부망 원격 연결 검증 |
