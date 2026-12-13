# StrokeSpan 개발 로드맵

기준일: 2026-12-13 · 최신 릴리스: `v0.4.0` (`iPad 0.4.0 (20)`)

## 완료된 릴리스

### 기반 (`v0.3.0-beta.1` ~ `beta.19`)
- **연결·인증**: USB V2 6자리 상호 인증(X25519·HMAC-SHA256) + DPAPI/Keychain 영구 페어링, 유선↔무선 자동 복구, 전용 회원가입/로그인/계정/관리자 웹 포털(`/`, `/login`, `/signup`, `/account`, `/admin`), Google OAuth 2.0 및 브라우저 기기 인증 서버 API, iPad 전용 첫 화면 로그인 페이지.
- **JPEG·오디오 파이프라인**: Windows **DXGI Desktop Duplication GPU 캡처** + **4스레드 병렬 축소·JPEG 인코딩**, 4단계 화질 프리셋(`빠름`/`보통`/`좋음`/`고화질`), 60Hz 정밀 타이머, Windows WASAPI Loopback PC→iPad 실시간 오디오 미러링 및 iPad 지터 버퍼 정책, Apple Pencil Smart 모드·두 손가락 스크롤·로컬 주석+PNG 공유.
- **UI·배포**: Studio Glass 웹 포털, Warm Studio Light / Graphite Dark Windows GUI, macOS Apple Silicon `.dmg`, 3-OS GitHub Actions CI + SHA-256 자동 검증 릴리스.

### 2단계 완료 · 무드라이버 하드웨어 H.264/HEVC + VB-CABLE 마이크 (`v0.4.0`)
- **Windows 하드웨어 인코더**: D3D11 + Media Foundation(NVENC/QSV/AMF) 저지연 H.264/HEVC (`bgra_copy` + 4-슬롯 NV12 풀 + `LockDevice`/`Flush` + `HighResTimerGuard`), `STROKESPAN_DISABLE_HW_VIDEO=1` A/B 스위치, JPEG 자동 폴백.
- **macOS & iPadOS**: macOS ScreenCaptureKit + VideoToolbox 인코딩, iPadOS VideoToolbox(`VTDecompressionSession`) 디코딩 (`VID1`).
- **iPad → PC 마이크 입력 (VB-CABLE 연동)**: 별도 커널 드라이버 없이 VB-CABLE(`CABLE Input`) 자동 감지·WASAPI 출력(에코 방지 가드, 300ms 버스트 링 버퍼, GUI/CLI 장치 선택) 및 iPad `Microphone.swift` 유한 FIFO 큐 적용.
- **실기기 검증 현황**: RTX 4070 SUPER에서 GPU 리셋(`nvlddmkm` 153 / `4101`) 0건 및 Discord(`CABLE Output`) 정상 음성 입력 확인. 30분 장시간 FPS·카메라 지연 실측치는 [실측표](testing/streaming-v05.md)에서 계속 보완합니다.

## 다음 단계 로드맵

### 3단계 · 자체 Windows 가상 드라이버 번들 (`v0.5.0`, 보존 브랜치 `feat/drivers-v05` · `feat/streaming-v05`)
- **가상 디스플레이 (IDD · UMDF 2.0)**: iPad 비율 전용 가상 보조 모니터 생성(확장 디스플레이)
- **가상 오디오/마이크 (WaveRT)**: 타사 VB-CABLE 없이 자체 `StrokeSpan Microphone` 장치 생성
- **가상 HID 펜 디지타이저 (VHF)**: 네이티브 하드웨어 펜 인식(필압·기울기·호버·지우개)
- **현황**: 드라이버·브로커·테스트 서명 MSI 뼈대는 `feat/drivers-v05` / `feat/streaming-v05`에 구현·보존 완료. 일반 배포는 사업자 EV 코드 서명 인증서 + Microsoft Partner Center Attestation 서명 확보 후 통합 인스톨러로 재개합니다.

[무드라이버 0.4 + VB-CABLE 계획서](superpowers/plans/2026-12-13-driver-free-v04-and-vbcable.md) · [0.5 드라이버 설계](superpowers/specs/2026-12-13-streaming-v05-design.md) · [검증 기록](testing/streaming-v05.md)

### 4단계 · AI 실시간 캔버스·음성 협업 진입점 (`v1.0`)
- iPad 실시간 필기·마킹·강조 벡터 레이어의 PC 양방향 미러링
- iPad 마이크 입력 + 명시적 영역/주석 전송을 결합한 실시간 AI 대화 진입점
