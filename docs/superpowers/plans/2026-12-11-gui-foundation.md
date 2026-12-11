# GUI Foundation Implementation Plan

> **For agentic workers:** Use executing-plans inline. Steps use checkboxes for tracking. User explicitly requested implementation now, USB deferred.

**Goal:** Windows GUI와 iPad 로그인 유지·기기 관리의 실제 동작 기반을 만든다.
**Architecture:** 기존 Rust 엔진과 SwiftUI를 유지하고 UI 상태·프로필·계정 인증·호스트 실행을 분리한다.
**Tech Stack:** Rust, eframe/egui, tray-icon, SwiftUI, URLSession/Keychain, Axum/SQLite.
**Spec:** docs/superpowers/specs/2026-12-11-gui-foundation-design.md

## Global Constraints

- 개발·시험은168, 운영 배포는 검증된 릴리스 자산만101에 적용.
- USB 신규 구현·Mac GUI 제외. 기존USB/Mac CLI 보존.
- 비밀번호 저장 금지, 이름/IP 자동 병합 금지, 운영 등록 자동 삭제 금지.
- iPadOS16.5·TrollStore·번들ID dev.pencildisplay.ios 유지.
- 세션은30일 미사용 만료, 액세스12시간. PC 재실행은 기존 identity 재사용.
- 단계별 cargo fmt/clippy/workspace test, 작은 커밋, 최종 새IPA와 같은 커밋의 배포 파일.

## Review Focus

- 승인 대기에서 재실행해도 비밀번호·명령어 없이 새 코드를 보여야 한다: Task1/3.
- 같은 계정의 다른PC를 이름/IP로 덮어쓰지 않아야 한다: Task1/3.
- Keychain 잠금·쓰기 실패에서 로그인 성공을 거짓 표시하지 않아야 한다: Task4.
- 로그아웃/계정변경 중 응답 도착이 이전 상태를 복원하지 않아야 한다: Task4.
- 창 닫기/중지/종료가 펜 해제·백그라운드 작업 정리를 일관되게 수행해야 한다: Task3/6.

## Task1: 승인 복원과 기존 등록 식별 API

Files: center/src/lib.rs, center/tests/flow.rs, src/heartbeat.rs.
Produces: Device.legacy:bool; Seen.approved:bool; POST /v1/devices/{id}/approval → {approved,code,expires_in}.

- [ ] 미승인 호스트의 토큰으로 코드를 재발급하고 새코드만 redeem 가능한 API 테스트를 먼저 추가해 실패 확인.
- [ ] 승인됨→빈코드, 오인증401, 인증 전 quota 소모 없음, 분당5회 제한을 수직 슬라이스로 구현·검증.
- [ ] 기기 목록 legacy 식별과 heartbeat 승인 상태 테스트·구현.
- [ ] fmt/clippy/workspace test 후 feat(center) 커밋.

## Task2: 저장 프로필과 GUI 상태 모델

Files: src/profile.rs(new), src/lib.rs, src/identity.rs, tests/profile.rs(new).
Produces: Profile::load/save/validate, HostPhase 상태, 주소/센터 origin 검증.

- [ ] default profile, JSON roundtrip, 손상 시 오류와 원본 유지, 범위 밖 설정 거부 테스트 RED→GREEN.
- [ ] 기존 신원 경로를 재사용하고 profile.json에 비밀번호·토큰이 없음을 검증.
- [ ] 원자적 쓰기 공통 구현은 필요한 범위에서만 재사용.
- [ ] 전체 검증 후 커밋.

## Task3: 호스트 실행 컨트롤러와 Windows GUI

Files: src/host.rs, src/main.rs, src/registration.rs, src/host_runtime.rs(new), src/gui.rs(new), Cargo.toml, Cargo.lock, tests/host_identity.rs.
Consumes: Task1 승인 API, Task2 Profile, 기존 SessionBackend/BoundSessionServer/Identity.
Produces: no-argument Windows GUI, 상태 이벤트, 등록/재개/중지/설정·트레이.

- [ ] 등록 신원 재사용·잘못된 origin·승인대기 재실행·기존 host_id 선택에서 새등록이 생기지 않는 컨트롤러 테스트 RED→GREEN.
- [ ] CLI에 묶인 DesktopBackend·실행 흐름을 재사용 가능한 컨트롤러로 이동. 기존CLI/USB 동작 보존.
- [ ] 센터 client에 로그인/목록/선택등록/approval/heartbeat를 모으고 비밀번호를 요청 종료 후 버린다.
- [ ] GUI에서 로그인·기존기기선택·승인코드/갱신·상태·모니터·품질·오류복구 구현.
- [ ] LAN주소 자동감지와 실패 시 GUI입력, 단일 실행, 트레이 열기/중지/종료·작업 정리.
- [ ] UI 스레드에서 네트워크/캡처를 실행하지 않고 설정 변경은 재시작/실제반영 결과를 표시.
- [ ] 전체 검증·Windows CI/GUI 렌더 확인 후 커밋.

## Task4: iPad 로그인 수명과 오류 분리

Files: ipad/PencilDisplay/LoginCenter.swift, ipad/PencilDisplay/CenterSession.swift(new), ipad/tests/CenterSessionChecks.swift(new), Xcode project, ci.yml.
Produces: 원자적 Keychain 세션, 단일 refresh, stale 응답 격리.

- [ ] macOS Swift harness로 login401/refresh401/네트워크실패/동시refresh/로그아웃중응답/저장실패 재현테스트 RED→GREEN.
- [ ] URLSession과 Keychain은 작은 실제 adapter로 분리해 앱과 harness가 같은 세션 로직을 호출.
- [ ] origin·account·refresh를 같은 저장 항목에 쓰고 성공 확인. 기존 refresh 키 이행은 저장origin을 확인할 때만.
- [ ] 시작·전면복귀 갱신, 한 번의 요청 재시도, 30일 미사용 계약 유지.
- [ ] 새IPA 컴파일·harness/전체Rust 검증 후 커밋.

## Task5: iPad 홈·기기 관리와 재연결 UX

Files: ipad/PencilDisplay/PencilDisplayApp.swift, DeviceHome.swift(new if needed), LoginCenter.swift.
Consumes: Task1 legacy 상태와 Task4 인증상태.

- [ ] 승인/기기제거/주기갱신이 같은 세션을 쓰고 로그아웃하면 중단되는 테스트.
- [ ] 계정로그인을 기본진입점으로, 기기목록·승인·연결/재시도·삭제확인을 화면에서 제공.
- [ ] legacy는 상태없음으로, 네트워크오류는 갱신실패로 표시. 오프라인으로 단정하지 않는다.
- [ ] 수동LAN·기존USB는 보조기능으로 보존; 신규USB구현은 하지 않는다.
- [ ] 회전·분할화면·DynamicType·VoiceOver·라이트/다크 렌더 확인 후 커밋.

## Task6: 통합 회귀·릴리스

Files: ci.yml, release.yml, build metadata, docs/PRODUCT.md, docs/ROADMAP.md, docs/deployments/, DESIGN.md.

- [ ] 새버전 메타데이터를 Rust/IPA/Windows 빌더에 일관되게 적용하고 같은커밋 CI와IPA·바이너리 빌드.
- [ ] 최종 독립 리뷰1회, 중요한 지적은 재현테스트 RED→GREEN으로 한 번에 수정.
- [ ] 베타 릴리스에 새IPA와GUI Windows파일·센터·체크섬 게시, 이전IPA이월 금지.
- [ ] 백업·해시·출처 검증 후101센터 적용, 계정·세션·키·기기 보존, 공개다운로드 체크섬 확인.
- [ ] 실기기에서만 확인 가능한 항목은 미검증으로 명시하고 사용자에게 재현가능한 GUI절차 제공.
