# StrokeSpan 양방향 오디오 미러링 및 통합 설정 UI 개발 계획서

작성일: 2026-12-12  
대상 플랫폼: Windows Host, iPadOS 클라이언트, macOS Host (후속)

## 1. 목표
- **PC 소리 → iPad 출력**: Windows/macOS의 시스템 사운드를 iPad로 실시간 전달 (음소거·볼륨 제어 포함).
- **iPad 마이크 → PC 입력**: iPad에서 말한 음성을 PC로 실시간 전달 (에코 캔슬링 AEC + 마이크 음소거·게인 제어 포함).
- **통합 설정 UI**: iPad 앱과 데스크톱 GUI 모두 전용 **설정(`⚙`) 화면**을 두고, 앞으로 추가·수정되는 입력/화면/오디오/연결 설정을 한 곳에서 통합 관리.

## 2. 통합 설정 UI 설계 (Phase 1 선행)
### iPad 앱 (`PencilDisplayApp.swift`)
- 홈 화면 상단 우측 및 스트리밍 HUD 상단 바에 **설정(`gearshape`) 버튼** 추가 → `SettingsSheet` 표시.
- 스트리밍 HUD 빠른 제어: **스피커 음소거**, **마이크 음소거**, **설정(`⚙`)**.
- `SettingsSheet` 섹션 구성 (`UserDefaults` 영구 저장):
  1. **입력(Input)**: 기본 입력 모드(`Smart / Pen / Mouse`), 팜 리젝션 강도, 두 손가락 스크롤 방향(자연/반전).
  2. **오디오(Audio)**: PC 소리 수신 ON/OFF, 출력 볼륨 슬라이더(0–100%), 출력 음소거, iPad 마이크 전송 ON/OFF, 마이크 음소거, 에코 캔슬링(Voice Processing) ON/OFF.
  3. **화면·연결(Display & Connection)**: 지연/FPS 상태 배지 표시, 유선/무선 자동 재연결 옵션.

### Windows GUI (`src/gui.rs`)
- 기존 **설정** 탭에 **오디오 미러링** 섹션 추가 (`Profile` 영구 저장):
  - PC 시스템 사운드 송출 ON/OFF (WASAPI Loopback).
  - iPad 마이크 수신 ON/OFF 및 출력 대상 장치 선택 (예: VB-Cable Input 등 가상 마이크 장치 또는 지정 오디오 출력).

## 3. 양방향 오디오 프로토콜 설계
- **채널 분리(권장)**: 영상 프레임(JPEG)과 오디오 패킷이 서로 블로킹하지 않도록 별도 경량 WebSocket/프레임 타입 분리 (`0x01` 영상, `0x02` 오디오 다운링크 PC→iPad, `0x03` 오디오 업링크 iPad→PC, 또는 전용 `/audio` 엔드포인트).
- **포맷**: 48kHz, 20ms 프레임 단위 (초기 검증은 16-bit PCM 모노/스테레오 또는 저지연 Opus 64kbps).
- **하울링 방지(AEC)**: iPad에서 `AVAudioSession` 카테고리 `.playAndRecord`, 모드 `.voiceChat` 사용 시 iPadOS 하드웨어 에코 캔슬링 자동 적용.

## 4. 단계별 구현 로드맵
- **Phase 1 (즉시 구현 가능)**:
  1. iPad 통합 설정 UI (`SettingsSheet` + HUD 스피커/마이크/설정 버튼) 및 `UserDefaults` 영구화.
  2. Windows WASAPI Loopback 캡처 (`PC 소리 → iPad AVAudioPlayerNode` 실시간 재생, 볼륨·음소거 즉시 반영).
  3. iPad `AVAudioEngine` 마이크 캡처(`voiceChat` AEC) → Windows 수신 및 지정 장치(VB-Cable 등 가상 마이크 연동) 출력.
- **Phase 2 (후속 확장)**:
  1. Opus 압축 적용(Wi-Fi 대역폭 절감 및 지터 버퍼 고도화).
  2. macOS `ScreenCaptureKit` 오디오 캡처 및 가상 마이크(BlackHole/AudioServerPlugIn) 연동.
  3. StrokeSpan 내장 AI 음성 파이프라인 직결(가상 드라이버 없이 iPad 음성 → AI 바로 전달).
