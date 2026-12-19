# StrokeSpan 0.6 Implementation Plan

> For agentic workers: use executing-plans. 각 항목의 테스트와 구현을 함께 검토한다.

**Goal:** Wi-Fi 영상 지연이 음성에 미치는 영향을 줄이고 iPad에 맞게 전송한다.

**Architecture:** 같은 TLS 서버에서 주 세션이 소유한 음성 전용 연결을 사용한다. GPU 캡처·디코딩을 유지하고 표시 크기와 혼잡 대응 여부를 따로 협상한다.

**Tech Stack:** Rust, axum, D3D11, Swift, AVFoundation, VideoToolbox.

**Spec:** [설계](../specs/2026-12-19-streaming-design.md)

## Global Constraints

iPadOS 16+, Wi-Fi 인증·인증서 고정·USB 페어링·기존 PCM/JPEG 호환성 보존. 168 개발 저장소만 변경한다. 사용자가 선택한 설정은 재실행 후 유지한다.

## Review Focus

- 연결 키 재사용, 주 세션 종료 후 오디오 접근 금지.
- 전용 연결 실패 시 음성 중복 없이 PCM 복귀.
- 4K·세로·분할 화면의 비율과 입력 좌표 보존.
- 자동 화질 끔에서 전송 지연이 있어도 화질 저하 금지.
- 버퍼 소유권, 누락된 패킷, 긴 재생 및 재연결 검증.

### Task 1: 오디오
- [ ] `tests/session.rs`에서 인증 없는 보조 연결 거부, 일회성 연결 및 종료, 전용 연결 실패 시 복구를 검증한다.
- [ ] `src/session.rs`, `src/audio.rs`, `ipad/PencilDisplay/DisplayConnection.swift`에서 주 세션과 수명이 같은 음성 연결을 만든다. `cargo test --locked --test session`을 실행한다.
- [ ] `src/` 음성 코덱과 `ipad/PencilDisplay/AudioMirrorPlayer.swift`, `StreamPolicy.swift`에서 Opus 협상, 버퍼 적응, 누락·형식 변경 처리를 구현하고 PCM 호환 및 장시간 합성 재생을 검사한다.

### Task 2: 표시 크기 및 선택 설정
- [ ] `src/session.rs`, `src/host.rs`, `src/usb_runtime.rs`에서 화면 크기·혼잡 대응 정책을 전달한다. 3840x2160 원본, 작은 표시 영역과 잘못된 값 및 자동 조절 끔을 테스트한다.
- [ ] `ipad/PencilDisplay/PencilDisplayApp.swift` 설정에 기본 Toggle과 적용 시점을 설명한다. 기존 폼과 같은 서체·여백·강조색을 사용해 사용자가 다른 설정과 똑같이 조작하도록 한다. `DisplayConnection.swift`, `USBConnection.swift`에서 협상한다.

### Task 3: 복사 감소
- [ ] `src/video/`에서 Windows 압축 출력 복사를 줄이고 `tests/video.rs`로 VID1 호환을 검증한다.
- [ ] `ipad/PencilDisplay/VideoPacket.swift`, `H264Decoder.swift`, `PencilSurface.swift`에서 버퍼 재조립 비용을 줄이고 기존 화면 캡처 및 Pencil 좌표를 보존한다. Swift VideoChecks와 IPA를 빌드한다.

### Task 4: 통합
- [ ] `cargo fmt --all -- --check`, `cargo clippy --locked --workspace --all-targets -- -D warnings`, `cargo test --locked --workspace -- --test-threads=1` 및 3개 OS CI와 iPad 검증 후 동일 커밋 베타 배포, SHA-256·빌드 번호 확인.
- [ ] 실기기: 4K 원본과 내장 스피커로 Write 끔/켬 각각 30분, 자동 조절 양쪽 상태와 재접속, 화면 회전, USB 및 반복 지우기 검증. 악화 시 이전 양쪽 클라이언트 복귀.
