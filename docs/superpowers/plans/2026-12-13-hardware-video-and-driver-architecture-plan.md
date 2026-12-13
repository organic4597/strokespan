# StrokeSpan 고성능 스트리밍 · 하드웨어 코덱 · 자체 드라이버 설계 및 개발 계획서

기준일: 2026-12-13  
기준 버전: `v0.3.0-beta.18` (`iPad 0.3.0 (17)`)  
대상 플랫폼: Windows 10/11 (x64) · macOS (Apple Silicon) · iPadOS (TrollStore IPA)

---

## 1. 현황 진단 (`v0.3.0-beta.18` 실측 기준)

`v0.3.0-beta.18`까지 **DXGI Desktop Duplication GPU 캡처 + 4스레드 병렬 JPEG 인코딩 + 오디오 우선 전송 + 4단계 화질 프리셋 + 계정/관리자/Google OAuth + Studio Glass 웹 포털**을 구현하고 아래 환경에서 관찰값을 기록했다. 다른 장비의 성능을 보장하지 않는다.

| 항목 | 이전 (`beta.15`) | 현재 (`beta.18`) | 남은 병목 |
|---|---|---|---|
| **USB 유선 FPS** | ~22 FPS (GDI CPU 병목) | **~40 FPS** (+82%) | `좋음`(1920px) 2×2 쌍선형 축소가 캡처 1스레드에서 실행(~12~15ms) |
| **Wi-Fi 무선 화질·오디오** | 0~5 FPS, 잦은 끊김 | ~25~40 FPS, `좋음`/`고화질` 오디오 간헐 끊김 | ① 단일 TCP에서 350~900 KB JPEG 뒤로 오디오 밀림 ② iPad `AudioMirrorPlayer` 언더런 시 재버퍼링 미동작 |
| **디스플레이 확장** | 물리 모니터 미러링만 가능 | 동일 | iPad 비율 전용 가상 보조 모니터 부재 |
| **마이크·펜 호환성** | PC→iPad 출력만 가능, 합성 펜 API | 동일 | iPad→PC 가상 마이크 부재, UAC/특수 앱 펜 제약 |

---

## 2. 전체 아키텍처 진화 로드맵

```text
[Phase A · v0.3.0-beta.19]  JPEG 파이프라인 최적화 (유선 55~60 FPS · 오디오 언더런 복구)
            │
            ▼
[Phase B · v0.4.0]          하드웨어 H.264/HEVC 스트리밍 엔진 (NVENC/QSV/AMF ↔ iPad VideoToolbox)
                            → 동일 장면에서 대역폭 절감률 측정 (고화질 평균 40~80 kB/frame 목표), 무선 고화질 60 FPS + 오디오 무끊김
            │
            ▼
[Phase C · v0.5.0]          자체 Windows 드라이버 번들 (IDD 가상 모니터 · WaveRT 가상 마이크 · HID VHF 펜)
                            → 상용 펜 디스플레이/보조 모니터 수준 완성
            │
            ▼
[Phase D · v1.0]            AI 실시간 캔버스·음성 협업 진입점
                            → 실시간 필기/마킹/강조 양방향 벡터 레이어 + AI 음성 대화 연동
```

---

## 3. 단계별 상세 설계 및 작업 계획

### Phase A · JPEG 파이프라인 최적화 및 오디오 안정화 (`v0.3.0-beta.19`)
**목표**: 드라이버/코덱 전면 교체 전, 현재 JPEG 기반에서 **유선 55~60 FPS**와 **무선 오디오 끊김 최소화**를 즉시 달성한다.

1. **쌍선형 축소 연산 4스레드 워커 이관 (`src/desktop/dxgi.rs`, `src/session.rs`)**
   - 캡처 스레드는 DXGI `CopyResource` + 순수 행 복사(목표 2~3ms)만 수행하고 원본 해상도 버퍼를 `RawFrame`에 실어 4스레드 `ParallelEncoderPool`로 전달한다.
   - 축소(Bilinear/Nearest) + JPEG 인코딩을 모두 4개 워커 스레드에서 병렬 실행한다.
   - 예상 효과: `좋음`(1920px) 기준 캡처 스레드 부하 15ms → **3ms**, USB **55~60 FPS** 달성.
2. **iPad 오디오 언더런 자동 재버퍼링 (`ipad/PencilDisplay/AudioMirrorPlayer.swift`)**
   - 현재 재생 세대의 `.dataPlayedBack` 콜백으로 `queuedBuffers`가 `0`에 도달(언더런)하면 `playerNode.pause()`를 호출해 `isPlaying = false`로 전환한다.
   - 이후 **4청크(약 80ms)**가 다시 쌓이면 자동 `play()`로 재개해, 1회 지터 후 연속 틱틱거리는 현상을 줄이는 것이 목표다.
3. **Wi-Fi 대형 프레임 백프레셔 완화 (`src/session.rs`)**
   - 무선 쓰기 지연이 25ms를 넘을 때 JPEG 품질 감쇄 응답 속도를 높여 TCP 송신 버퍼 누적(Head-of-Line Blocking)을 방지한다.

---

### Phase B · 하드웨어 H.264 / HEVC 스트리밍 엔진 (`v0.4.0`)
**목표**: JPEG의 구조적 한계(고화질 1프레임 500~900 KB)를 돌파해 **무선 Wi-Fi에서도 QHD 60 FPS + 오디오 무끊김**을 달성한다.

1. **프로토콜 확장 (`src/video/mod.rs`, `ipad/PencilDisplay/`)**
   - 핸드셰이크/능력 협상에 `codecs: ["h264", "hevc", "jpeg"]` (실제 지원 목록만 전송) 추가 (구버전 클라이언트는 JPEG 경로 유지, 구버전 조합별 검증 필요).
   - 바이너리 패킷 헤더 `VID1` (`4B magic + 1B flags(IDR/SPS/PPS/VPS) + 4B seq + 8B pts_us + Annex-B NAL payload`) 정의.
2. **Windows GPU 인코더(시스템 메모리 왕복 제거 목표) (`src/video/windows_mf.cpp`)**
   - DXGI `ID3D11Texture2D` → **D3D11 VideoProcessor (GPU 스케일링 + NV12 색공간 변환)** → **Media Foundation Hardware MFT (NVENC / Intel QSV / AMD AMF)** 직결.
   - 초저지연 설정: `CODECAPI_AVLowLatencyMode = TRUE`, `B-Frame = 0`, 1~2초 주기 IDR 또는 클라이언트 손실 요청 시 즉시 IDR 발급.
   - 품질 프리셋 매핑: `빠름`(6 Mbps) · `보통`(12 Mbps) · `좋음`(20 Mbps) · `고화질`(35 Mbps, 1:1 QHD).
3. **macOS 하드웨어 인코더 (`src/video/macos_vt.m`)**
   - `ScreenCaptureKit` → `VideoToolbox` (`VTCompressionSession`, `kVTCompressionPropertyKey_RealTime = true`, `AllowFrameReordering = false`).
4. **iPadOS 하드웨어 디코더 (`ipad/PencilDisplay/H264Decoder.swift`)**
   - `VideoToolbox` (`VTDecompressionSession`) + `AVSampleBufferDisplayLayer` (Metal/CoreAnimation 직결, CPU 점유율·발열 실측 필요).
5. **검증 기준**
   - QHD `고화질` 60 FPS 스트리밍 시 프레임당 평균 40~80 KB, Glass-to-Glass 지연 < 35ms, 30분 연속 재생 중 오디오 드롭 0건.

---

### Phase C · 자체 Windows 드라이버 번들 (`v0.5.0`)
**목표**: 별도 더미 플러그나 서드파티 가상 케이블 없이, 설치 한 번으로 **독립 보조 모니터 + 양방향 음성 + 네이티브 하드웨어 펜**을 제공한다.

| 모듈 | 기술 스택 | 핵심 기능 | 배포·서명 전략 |
|---|---|---|---|
| **C1. 가상 디스플레이** | **IDD (Indirect Display Driver, UMDF 2.0)** | iPad 비율(`4:3`, `2388×1668`, `2732×2048` 등)에 맞춘 독립 가상 보조 모니터 동적 생성·해제, 기존 모니터 선택과 캡처 경로 사용 | 1단계: 검증된 오픈소스 IDD 연동/포크 · 2단계: 자체 서명(EV + Microsoft WHQL) |
| **C2. 가상 오디오/마이크** | **WaveRT Audio Driver / Virtual Mic** | Windows에 `StrokeSpan Microphone` 입력 장치 생성 → iPad 마이크 PCM16 스트림을 PC 회의/AI 앱으로 직결 | 기존 [가상 마이크 설계서](2026-12-12-virtual-mic-driver-architecture.md) 기준, MSI 인스톨러 통합 |
| **C3. 가상 HID 펜 디지타이저** | **VHF (Virtual HID Framework, KMDF)** | Windows가 iPad를 네이티브 하드웨어 펜 디지타이저로 인식 (필압·기울기·호버·지우개, Photoshop/Clip Studio별 실측, 보호된 데스크톱 지원 보장 제외) | 테스트 서명 검증 후 EV + WHQL 정식 서명 |

- **안전 원칙**: 드라이버 미설치 환경에서도 기존 유저모드 경로(DXGI + WASAPI Loopback + Synthetic Pointer)로 기존 동작을 회귀 검증하는 **점진적 향상(Progressive Enhancement)** 구조를 유지한다.

---

### Phase D · AI 실시간 캔버스·음성 협업 진입점 (`v1.0`)
**목표**: 사용자가 어디서나 iPad를 들고 다니며 PC 화면을 미러링하고, **AI와 실시간 음성 대화 + Apple Pencil 마킹/강조/수정**을 수행하는 도구로 완성한다.

1. **양방향 벡터 주석 레이어**: iPad 로컬 PencilKit 주석을 PC 오버레이 창에도 실시간 반영 (OS 펜 입력과 분리된 투명 주석 레이어).
2. **실시간 AI 음성·시각 진입점**: C2 가상 마이크 + 명시적 영역 캡처/주석 전송 버튼으로, 사용자가 선택한 화면 영역과 필기 마킹을 AI 대화 컨텍스트에 즉시 전달.
3. **계정·인증 완성**: Google OAuth 2.0(서버 구현 완료, 101 `oauth.env` 적용 대기) + Tailscale 방식 앱→브라우저 원클릭 로그인 클라이언트 연동.

---

## 4. 개발·검증판 범위

[개정 설계](../specs/2026-12-13-streaming-v05-design.md) 및 [작업별 검증 계획](2026-12-13-streaming-v05.md)을 우선한다. 기존 로드맵의 수치는 목표이며 측정 전에는 달성으로 표시하지 않는다. 35 Mbps / 8 / 60 ≈ 72.9 kB/프레임은 평균 비트 예산이다. 저화질에도 같은 크기를 강제하지 않는다.

USB는 호스트가 인증을 시작하고 iPad가 Ready로 응답한다. Wi-Fi는 반대 방향이다. 두 전송 모두 인증 완료 전 미디어를 시작하지 않는다. 기존 512 B 입력 제한과 MIC1(12+960×2=1932 B)을 구분한다. 0.5는 드라이버 소스·빌드·테스트 MSI까지이며 EV/WHQL, 일반 배포 및 1.0은 후속 단계다.

## 5. 권장 실행 순서

1. **즉시 (`beta.19`)**: Phase A — 쌍선형 축소 4스레드 이관 + iPad 오디오 언더런 재버퍼링 (약 1회 배포로 유선 55~60 FPS & 오디오 안정화)
2. **단기 (`v0.4.0`)**: Phase B — Windows Media Foundation H.264 + iPad VideoToolbox 하드웨어 디코더 (무선 고화질 60 FPS 완성)
3. **중기 (`v0.5.0`)**: Phase C — 가상 모니터(IDD) · 가상 마이크(WaveRT) · 가상 HID 펜 드라이버 번들 및 MSI 인스톨러
4. **장기 (`v1.0`)**: Phase D — 양방향 벡터 주석 + 실시간 AI 음성/시각 협업 진입점
