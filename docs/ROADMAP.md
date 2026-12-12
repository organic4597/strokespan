# StrokeSpan 통합 개발 로드맵 (v0.1.x → v1.0)

> 기준일: 2026-12-12 · 정식 기준선(`main`): `v0.1.2` · 베타 운영 배포(`develop`): `v0.2.0-beta.3`
> 관련 문서: [제품 정의](PRODUCT.md) · [브랜치·릴리스 정책](RELEASE-POLICY.md) · [후속 단계별 상세 아키텍처·실행 계획](superpowers/plans/2026-12-12-post-beta-roadmap-and-plan.md) · [Windows USB 유선 개발 계획서](superpowers/plans/2026-12-12-windows-usb-wired-plan.md) · [macOS 네이티브 호스트 개발 계획서](superpowers/plans/2026-12-12-macos-native-host-plan.md) · [운영 서버 구성](server-deployment.md)

---

## 1. 현재 진행 현황 요약 (2026-12-12 기준)

### 1.1 지금까지 완료된 핵심 작업

| 영역 | 상태 | 완료 내용 및 검증 증빙 |
| --- | --- | --- |
| **인증센터 (`strokespan-center`)** | **`v0.2.0-beta.3` 운영 중** | 계정 관리 CLI(`v0.1.2`), 영속 `host_state`·`host_token`, 30일 미사용 Refresh 회전/유예, `heartbeat`(`endpoints`·`fingerprint`·`name` 갱신 + `approved`), 미승인 코드 재발급(`POST /v1/devices/{id}/approval`), `legacy` 식별, 기기 삭제(`DELETE /v1/devices/{id}`) |
| **101 운영 인프라 표준화** | **완료** | 운영 경로를 `/home1/strokespan`(`bin/`, `data/center.sqlite`, `data/releases/`, `config/center.key`)으로 전면 이전·통합. `strokespan-release-sync` 자동 검증 동기화 및 WD NAS 단일 최신 복구 세트 백업 가동 중 |
| **Windows 호스트 (`pencil-display`)** | **`v0.2.0-beta.3` 실기기 검증 중** | DPAPI 영속 신원(`identity.bin`), 티켓 재사용 방지(`used_tickets`), `profile.json`, **명령어 없는 더블클릭 Rust GUI(`eframe/egui`) + 시스템 트레이 상주**, 첫 실행 로그인 화면, 기존 기기 이어받기/새 등록 선택, 실시간 PC 이름 변경, 모니터·FPS·해상도·품질 설정, 연속 필기 시 `Reconnecting` 방지 백프레셔·타임아웃 안정화 |
| **iPad 앱 (`StrokeSpan-iPad.ipa`)** | **빌드 5 배포·검증 중** | 단일 원자적 Keychain 세션(`session.v2`), 로그인 401/만료 401/네트워크 오류 분리, 동시 refresh 병합·stale 응답 차단(Swift 자동 검증 7건 CI 통합), 계정 로그인 기본 홈, 기기 상태 배지·확인 후 삭제(실기기에서 구버전 중복 기기 삭제 확인됨), 펜 송신 큐·핑 안정화 |
| **macOS 호스트 (`pencil-display`)** | **CLI 빌드·실기기 검증 중** | Apple Silicon(`arm64`) 및 Intel(`x64`) CLI 바이너리 `v0.2.0-beta.3` 동시 빌드·배포, 사용자 실기기 검증 진행 중 (네이티브 메뉴바 GUI·Keychain 신원은 `v0.4.0` 예정) |
| **CI/CD 및 브랜치 체계** | **완료** | `main`(정식 릴리스) / `develop`(통합 개발·베타) 2계층 브랜치 정리 완료. 3-OS Rust CI + macOS Swift 세션 테스트 + Xcode TrollStore IPA 빌드 파이프라인 가동 중 |

---

## 2. 향후 마일스톤 로드맵 개요 (`v0.2.0` → `v1.0`)

| 버전 / 단계 | 핵심 목표 | 주요 산출물 | 출시(승격) 기준 |
| --- | --- | --- | --- |
| **Stage A · `v0.2.0` 정식** | Windows GUI + 영속 신원 + iPad 세션 유지 정식 확정 | `v0.2.0-beta.3` 실기기 검증 피드백 패치, `develop` → `main` 승격 | Windows 재시작 무코드 재접속, PC 이름 변경, 연속 필압 드로잉 무끊김, Mac CLI 기본 확인 완료 |
| **Stage A+ · `v0.2.x` / `v0.3.0`** | **Smart 입력 모드 & 두 손가락 스크롤 + 손바닥 방지** | 활성 앱 자동 감지 `Smart` 모드(일반 앱=마우스 텍스트 드래그, 드로잉 앱=필압 펜), 두 손가락 마우스 휠 스크롤(`MOUSEEVENTF_WHEEL`/macOS `ScrollWheel`), 손바닥 반경 필터(`majorRadius`)·Writing Guard·상단 바 접기 | 웹 텍스트 드래그·두 손가락 스크롤·포토샵/Krita 자동 필압 전환 및 손바닥 오작동 차단 확인 |
| **Stage B · `v0.3.0`** | **Windows USB 유선 연결 GUI 통합 & 상주 완성도** | Windows `usbmuxd` 자동 감지·원클릭 USB 연결, 드라이버 안내, Windows 자동 시작(`HKCU\...\Run`), 인앱 업데이트 알림 | Wi-Fi 끈 상태에서 단일 USB 케이블 화면·필압·분리 복구 실기기 통과, 부팅 시 트레이 자동 시작 확인 |
| **Stage C · `v0.4.0`** | **macOS 네이티브 메뉴바 앱 & Keychain 영속화** | macOS Keychain 신원 암호화, macOS `eframe`+`tray-icon` 메뉴바 GUI, 화면 기록·손쉬운 사용 권한 온보딩, `StrokeSpan.app` 번들 | MacBook(Apple Silicon/Intel) 명령어 없는 `.app` 실행, 무선·USB 연결 및 펜/클릭 주입 실기기 통과 |
| **Stage D · `v0.5.0`** | **초저지연 전송 엔진 & 크리에이터 드로잉 도구** | Dirty-Rect 타일 전송, 하드웨어 커서 분리, 선택적 H.264/HEVC 스트림, iPad 접이식 퀵 단축키 HUD(`Undo`/`Redo`/수식키), 필압 곡선 보정, Pencil 더블탭/Hover | 기존 전체 JPEG 대비 대역폭·p95 지연 개선 실측, Krita/Photoshop 필압 곡선·단축키 검증 |
| **Stage E · `v0.6.0 ~ v1.0`** | **가상 확장 모니터 · 원격 릴레이 · 운영 고도화** | Windows IDD 가상 세컨드 모니터, iPad 내 모니터 실시간 전환, UIPI 보조 도우미, 명시 허용형 원격 Relay, 감사 로그·실IP Rate-Limit·태그 자동 IPA 릴리스 | 복제 외 확장 디스플레이 동작, 외부망 명시 허용 원격 세션 보안·만료 검증, 무인 정식 릴리스 완비 |
| **Stage F · `v1.0+` (North Star)** | **양방향 스트로크 패드 & AI 실시간 시각-음성 협업 캔버스** | iPad 실시간 필기→PC 뷰어/오버레이 미러링, 화면 위 자유 마킹·강조·발표 판서 레이어, 실시간 음성 AI 대화 연동 시각 컨텍스트(펜 마킹 영역+화면 스냅샷+음성 발화) 전달 브리지 | 어디서든 iPad를 들고 다니며 AI와 대화+펜 마킹으로 실시간 수정·지시·발표 시나리오 검증 |

---

## 3. 단계별 핵심 설계 원칙

1. **입력 지연 최우선**: 어떤 GUI·상태 폴링·네트워크 재시도도 화면 캡처와 펜 주입 스레드를 블로킹하지 않는다. 백프레셔 발생 시 세션을 끊지 않고 중간 `Move` 샘플만 병합한다.
2. **미디어 서버 비경유 기본 유지**: 인증센터는 계정·기기 신원·일회용 Ed25519 티켓만 담당하며, 로컬 네트워크와 USB에서는 PC ↔ iPad가 직접 통신한다.
3. **안전한 영속 신원과 명시적 기기 관리**: 이름·IP만으로 다른 기기를 자동 병합하거나 삭제하지 않는다. 신원 파일 손상 시 원본을 보존하고 사용자에게 복구/재등록 선택권을 준다.
4. **168 개발(`develop`) → 베타 검증 → `main` 정식 릴리스 → 101(`/home1/strokespan`) 무재빌드 반영**: 모든 운영 서비스는 101의 `/home1/<서비스명>` 규약을 따른다.
