# StrokeSpan iPad 마이크 → PC 가상 마이크 드라이버 병합 설계서

작성일: 2026-12-12  
범위: 3단계(iPad 음성 업링크 + PC 가상 마이크 드라이버 내장 병합) 아키텍처 설계

## 1. 목표
- 사용자가 iPad를 들고 이동하면서 말하면, iPad 마이크 음성이 지연 없이 PC로 전달되어 **Windows/macOS의 실제 마이크 장치("StrokeSpan Virtual Microphone")** 로 인식되도록 한다.
- 별도 서드파티 프로그램(VB-Cable 등)을 수동 설치하지 않고, **StrokeSpan 설치 프로그램/번들 안에 가상 오디오 드라이버를 병합**해 원클릭으로 활성화한다.
- PC 소리가 iPad 스피커로 재생되는 동시에 iPad 마이크를 켜도 하울링/에코가 생기지 않도록 하드웨어 AEC(에코 캔슬링)를 기본 적용한다.

## 2. 전체 오디오 업링크 아키텍처

```
[iPad Mic]
  │ AVAudioSession(.playAndRecord, mode: .voiceChat)  ← iPadOS 하드웨어 AEC + AGC + NS
  │ AVAudioEngine inputNode tap (48kHz Mono, 20ms PCM16 / Opus)
  ▼
[WebSocket Binary Frame: "MIC1" 헤더] (USB / Wi-Fi 공용)
  │ [0..4]: "MIC1"
  │ [4..8]: sample_rate (u32 LE, 48000)
  │ [8..10]: channels (u16 LE, 1)
  │ [10..12]: format (u16 LE, 1 = PCM16 LE, 2 = Opus)
  │ [12..]: payload
  ▼
[PC StrokeSpan Host (Rust)]
  │ 링 버퍼(Jitter Buffer, 40~80ms 상한, 언더런 시 무음 채움)
  ▼
[StrokeSpan Virtual Microphone Driver]
  ├── Windows: MSVAD / SysVAD 기반 가상 오디오 드라이버 (Shared Ring Buffer IPC)
  └── macOS: CoreAudio AudioServerPlugIn (HAL 유저스페이스 드라이버, 커널 확장 불필요)
  ▼
[PC 앱: AI 음성 에이전트 / 브라우저 / Discord / Zoom / 녹음기]
```

## 3. 플랫폼별 가상 드라이버 병합 전략

### A. Windows (`StrokeSpanVirtualMic.sys` / SysVAD 기반)
1. **드라이버 구조**:
   - Microsoft 공식 WDK `SysVAD` (Simple Audio Sample)에서 불필요한 스피커/블루투스 엔드포인트를 제거하고 **단일 캡처(마이크) 엔드포인트 `StrokeSpan Virtual Microphone`** 만 남긴 경량 드라이버로 구성.
   - 유저스페이스 `pencil-display.exe` ↔ 드라이버 간 통신은 Named Shared Memory(또는 IOCTL 링 버퍼)로 구현해 48kHz 16-bit 모노 PCM을 10~20ms 단위로 공급.
2. **서명 및 배포(병합) 방식**:
   - Windows 10/11 64비트 일반 PC에서 테스트 모드 없이 설치되려면 **EV 코드 서명 인증서 + Microsoft Hardware Dev Center(WHQL/Attestation) 서명**이 필요.
   - StrokeSpan Windows 인스톨러(NSIS/WiX MSI)에 `pnputil /add-driver StrokeSpanVirtualMic.inf /install` 단계를 병합해 설치 시 자동 등록, 제거 시 자동 삭제.
   - **개발·베타 단계 폴백**: WHQL 서명 확보 전까지는 `pencil-display.exe` 설정에서 기존 가상 케이블(VB-Cable 등)을 출력 대상으로 선택하는 폴백 경로를 유지해 즉시 검증 가능하게 함.

### B. macOS (`StrokeSpanAudio.driver` — CoreAudio AudioServerPlugIn)
1. **드라이버 구조**:
   - macOS는 커널 확장(kext) 없이 **유저스페이스 `AudioServerPlugIn`**(`/Library/Audio/Plug-Ins/HAL/StrokeSpanAudio.driver`)만으로 가상 마이크 장치를 등록할 수 있음.
   - `StrokeSpan.app`과 Mach Port 또는 Shared Memory(`shm_open`)로 PCM16 링 버퍼 공유.
2. **병합 및 배포**:
   - `strokespan-macos-arm64.dmg` 내부에 `StrokeSpan.app`과 함께 드라이버 번들을 포함하고, 앱 첫 실행 시 권한 안내 후 `/Library/Audio/Plug-Ins/HAL/` 설치 및 `coreaudiod` 재시작.

## 4. iPad 송신 및 하울링 방지 (AEC)
- `AppSettings.micMuted == false`일 때 `AVAudioSession`을 `.playAndRecord` + `.voiceChat` 모드로 전환.
- iPadOS `.voiceChat` 모드는 하드웨어 **Acoustic Echo Cancellation(AEC)**, 잡음 억제(NS), 자동 게인 제어(AGC)를 자동 활성화하므로 PC 소리가 iPad 스피커로 나오는 상태에서도 하울링 없이 깨끗한 음성만 PC로 전달.
- 마이크 권한(`NSMicrophoneUsageDescription`)은 `Info.plist`에 추가하고, 사용자가 마이크 음소거를 해제할 때 최초 1회 요청.

## 5. 제어·안전장치
- **하드웨어 음소거 보장**: `micMuted == true`이면 iPad에서 오디오 패킷 자체를 송신하지 않고, PC 가상 마이크 링 버퍼에는 무음(`0`)을 공급.
- **세션 종료/연결 끊김 시 즉시 무음**: USB/Wi-Fi 세션이 끊기면 PC 측 링 버퍼를 즉시 0으로 플러시해 마지막 샘플이 반복되는 잡음(버즈)을 원천 차단.
- **통합 설정 UI 연동**: Windows `설정` 탭과 iPad `SettingsSheet`에서 마이크 장치 상태(`설치됨 / 미설치`), 게인, 음소거를 한 화면에서 제어.
