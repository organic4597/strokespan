# StrokeSpan 개발 로드맵

기준일: 2026-12-13 · 설계 기준 베타: `v0.3.0-beta.18` (`iPad 0.3.0 (17)`)

## 완료된 기반 (`v0.3.0-beta.1` ~ `beta.18`)

- **연결·인증**: USB V2 6자리 상호 인증(X25519·HMAC-SHA256) + DPAPI/Keychain 영구 페어링, 유선↔무선 자동 복구, 전용 회원가입/로그인/계정/관리자 웹 포털(`/`, `/login`, `/signup`, `/account`, `/admin`), Google OAuth 2.0 및 브라우저 기기 인증 서버 API, iPad 전용 첫 화면 로그인 페이지(`Build 16`).
- **스트리밍·입력·오디오**: Windows **DXGI Desktop Duplication GPU 캡처** + **4스레드 병렬 JPEG 인코딩**, 4단계 화질 프리셋(`빠름`/`보통`/`좋음`/`고화질`), 60Hz 정밀 타이머, Windows WASAPI Loopback PC→iPad 실시간 오디오 미러링 및 iPad 60ms 지터 버퍼(`Build 17`), Apple Pencil Smart 모드·두 손가락 스크롤·로컬 주석+PNG 공유.
- **UI·배포**: Studio Glass 웹 포털(새 아이콘·배너 반영), Warm Studio Light / Graphite Dark Windows GUI, macOS Apple Silicon `.dmg`, 3-OS GitHub Actions CI + SHA-256 자동 검증 릴리스.

## 개발·검증판 진행 상황

`feat/streaming-v05`의 호스트 `0.5.0-beta.1`, iPad `0.5.0 (19)`는 개발 빌드다. JPEG·오디오 개선, 하드웨어 영상 협상, 선택형 Windows 장치와 마이크 동의 코드를 포함한다. [검증 기록](superpowers/plans/2026-12-13-streaming-v05.md)과 [실측표](testing/streaming-v05.md)를 구분한다. 아래 성능 수치는 목표다.

## 단계별 로드맵

### 1단계 · JPEG 파이프라인 완성 (`v0.3.0-beta.19`)
- DXGI 쌍선형 축소를 4스레드 워커 풀로 이관해 유선 `좋음` 모드 **55~60 FPS** 목표
- iPad `AudioMirrorPlayer` 언더런 시 자동 `pause()` + 80ms(4청크) 재버퍼링으로 무선 오디오 끊김 완화

### 2단계 · 하드웨어 H.264/HEVC 스트리밍 엔진 (`v0.4.0`)
- Windows **Media Foundation 하드웨어 인코더(NVENC/QSV/AMF)** + D3D11 GPU 스케일링/NV12 변환
- macOS **ScreenCaptureKit + VideoToolbox** 하드웨어 인코딩
- iPadOS **VideoToolbox (`VTDecompressionSession`)** 하드웨어 디코딩 (`VID1` 프로토콜, JPEG 폴백 유지)
- 검증 목표: 고화질 평균 40~80 kB/프레임, 무선 QHD 60 FPS, 30분 오디오 드롭 0회. 압축률은 동일 장면 JPEG 대비 실측

### 3단계 · 자체 Windows 드라이버 번들 (`v0.5.0`)
- **가상 디스플레이 (IDD · UMDF 2.0)**: iPad 비율 전용 가상 보조 모니터 생성(확장 디스플레이)
- **가상 오디오/마이크 (WaveRT)**: `StrokeSpan Microphone` 장치 생성(iPad→PC 음성, PC별 허용 기억 및 매 연결 수동 켜기)
- **가상 HID 펜 디지타이저 (VHF)**: 네이티브 하드웨어 펜 인식(필압·기울기·호버·지우개, 앱별 검증 필요)
- 개발·검증판: WDK 빌드와 격리 Windows용 테스트 MSI. 일반 배포용 Microsoft 서명과 인증은 별도 단계

[세부 설계](superpowers/specs/2026-12-13-streaming-v05-design.md) · [작업별 검증 계획](superpowers/plans/2026-12-13-streaming-v05.md)

### 4단계 · AI 실시간 캔버스·음성 협업 진입점 (`v1.0`)
- iPad 실시간 필기·마킹·강조 벡터 레이어의 PC 양방향 미러링
- 가상 마이크 + 명시적 영역/주석 전송을 결합한 실시간 AI 대화 진입점

상세 아키텍처와 구현 계획은 [고성능 스트리밍 · 하드웨어 코덱 · 자체 드라이버 설계 계획서](superpowers/plans/2026-12-13-hardware-video-and-driver-architecture-plan.md)에서 관리합니다.
