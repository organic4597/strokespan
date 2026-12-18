# 변경 기록

## v0.5.0-beta.8 · iPad 0.5.0 (28) · Write 획 분리

- iPad가 Write의 각 점에 획 번호를 보냅니다. Windows는 번호가 다른 획을 직선으로 잇지 않으며, 이전 획의 늦은 종료 신호를 무시합니다.
- 이 기능을 사용하려면 iPad와 Windows 앱을 모두 업데이트하세요.

## v0.5.0-beta.7 · iPad 0.5.0 (27) · Write 필기 누락 완화

- USB와 Wi-Fi 전송이 밀릴 때 iPad와 PC에서 Write 획의 중간 점을 보존하도록 수정했습니다.
- Build 24·25에서 일반 펜 입력이 차단된 경우 iPad 앱도 업데이트해 주세요. Write를 끈 상태에서 Mouse 모드로 PC 버튼을 누를 수 있습니다.

## v0.5.0-beta.6 · iPad 0.5.0 (26) · Pencil 입력 모드와 Write 분리

- **Write 모드를 꺼도 Apple Pencil로 PC를 조작할 수 있도록 입력 모드를 분리했습니다.** Write가 꺼져 있으면 선택한 Mouse/Pen/Smart 모드에 따라 Apple Pencil 접촉을 PC 입력으로 전달하고, Write를 켜면 기존 PencilKit 도구 팔레트로 라이브 PC 화면에 필기합니다.
- Mouse 모드에서 Apple Pencil과 손가락으로 PC 버튼을 클릭·드래그하고 두 손가락으로 스크롤합니다. 처음 사용할 때 기본 모드는 Mouse이며 기존에 선택한 모드는 유지됩니다.
- Write가 꺼진 상태에서 지원하는 Apple Pencil 몸체를 두 번 탭하면 Mouse와 Pen이 전환되고, Smart에서는 Mouse로 전환됩니다.
- Write 필기 중에는 별도 wet ink·로컬 획 레이어 대신 PencilKit 캔버스와 PC 오버레이 미러링으로 입력을 통일했습니다.

## v0.5.0-beta.5 · iPad 0.5.0 (25) · 필기 팔레트와 펜 입력 안정화

- **Write 필기 모드에 기존 PencilKit 도구 팔레트를 연결했습니다.** 펜·연필·마커, 색상, 굵기, 지우개 등 기존 팔레트의 도구로 라이브 PC 화면에 쓰고, 같은 색·굵기·도구 스타일을 PC 오버레이에 실시간 반영합니다.
- 지우개·올가미·실행 취소처럼 기존 획을 바꾸는 동작은 PC 오버레이를 남은 획 기준으로 다시 맞춥니다.
- **Apple Pencil 입력이 간헐적으로 먹통이 되던 문제를 수정했습니다.** 필기 모드의 PencilKit 입력 경로를 정리하고, 앱 전환·알림창 뒤 캔버스와 도구 팔레트의 응답 상태를 복구하며, 이전 펜 접촉 상태가 남아 새 입력을 막지 않게 했습니다.

## v0.5.0-beta.4 · iPad 0.5.0 (24) · 필기 모드 PC 오버레이

- **일반 모드에서 Apple Pencil 입력을 PC로 보내지 않습니다.** 일반 모드에서는 펜 샘플과 wet ink를 만들지 않으며, 손가락 마우스·스크롤만 유지합니다.
- 툴바에 **Write** 필기 모드 토글을 추가했습니다. 기본은 꺼짐이며, 켠 동안에만 라이브 PC 화면 위에 iPad 로컬 잉크로 그리고 같은 획을 PC 모니터에 실시간 표시합니다.
- Windows는 선택한 모니터를 덮는 Win32 레이어드·최상위·클릭 통과·캡처 제외 오버레이를 사용하고, macOS GUI는 AppKit 투명 창을 사용합니다. 활성 앱에 펜을 주입하지 않으므로 바탕화면이나 일반 앱 위에서도 동작합니다.
- 필기 모드를 끄면 iPad 로컬 잉크와 PC 오버레이를 모두 지웁니다.
- 고정 화면 주석의 **PC 미러링**도 활성 앱 펜 입력 대신 같은 투명 오버레이를 사용합니다. 미러링 끄기·주석 닫기·전체 지우기 시 오버레이를 정리합니다.
- Windows GUI의 하드코딩된 `v0.3`/`v0.4` 표기를 제거하고 실제 Cargo 패키지 버전과 일치시켰습니다.

## v0.5.0-beta.3 · iPad 0.5.0 (23) · 미러링 토글 수정

- 주석 화면의 **PC 미러링** 토글이 SwiftUI 갱신 때 이전 `Binding` 값을 다시 읽어 반복해서 꺼지던 문제를 수정했습니다. 이제 갱신마다 현재 바인딩으로 교체하고 현재 값으로 동기화합니다.
- 미러링을 켜면 새 주석 획이 PC 활성 앱에 전송되고, 끈 상태가 프레임 갱신 후에도 유지됩니다.

## v0.5.0-beta.2 · iPad 0.5.0 (22) · 주석 PC 미러링

- 주석 화면에서 **PC 미러링**을 켜면 새로 그린 획을 StrokeSpan이 캡처하도록 선택한 모니터의 최대화된 활성 앱에 펜 입력으로 재생합니다. 기본은 꺼짐이며 창 모드·다른 모니터·해상도 변경은 지원하지 않습니다.
- 실행 취소·다시 실행·지우개·전체 지우기는 iPad 로컬에만 적용하고, 미러링을 끄거나 주석을 닫을 때 눌림 상태를 정리합니다.
- 일반 펜 모드에 로컬 wet ink와 예측 터치를 추가하고 iPadOS 18에서는 저지연 업데이트를 요청합니다. 예측 좌표는 PC로 보내지 않습니다.
- HEVC를 실제 스트리밍 경로에서 우선 협상하고 미지원 환경은 H.264/JPEG로 대체합니다. 혼잡 시 하드웨어 비트레이트를 100%에서 60%까지, 프레임률을 최대 절반까지 낮추고 여유가 생기면 복구합니다.
- macOS 하드웨어 인코더의 저지연 모드를 요청합니다.

## v0.4.1-beta.2 · macOS 로그인 및 권한 수정

- 로그인 직후 보안 저장소에 세션을 저장하여 앱을 다시 열어도 로그인 상태를 유지합니다.
- 화면 기록 및 손쉬운 사용 권한을 대기 중에도 다시 확인하고, 화면 기록 허용 후 재시작을 안내합니다.
- 베타 설치본에서 후속 베타 업데이트를 감지합니다.

## v0.4.1-beta.1 · iPad 0.4.1 (21) · macOS GUI

- Apple Silicon과 macOS 13 이상에서 네이티브 연결 창, 설정 및 메뉴 막대를 지원합니다. iPad 앱 아이콘과 기기 그림을 적용했습니다.
- 처음 실행하면 로그인 화면이 열립니다. 계정 Wi-Fi에서 처음 연결할 때는 Mac의 승인 코드를 iPad에 입력하세요. **로그인 없이 계속**을 선택하면 USB와 수동 Wi-Fi를 쓸 수 있습니다.
- USB에서는 iPad의 **Listen over USB**를 누르고 Mac에 여섯 자리를 입력하세요. 저장된 연결을 다시 사용할 수 있습니다.
- 화면 기록 권한을 허용하고 디스플레이, 화질, FPS, 하드웨어 인코딩을 선택하세요. 기본값은 보기 전용입니다. Mac 조작을 켜면 손쉬운 사용 권한도 필요합니다.
- 새 정식판을 감지하면 다운로드, 나중에 알림, 해당 버전 건너뛰기를 선택할 수 있습니다. 크기와 SHA-256을 확인한 DMG를 Finder에서 열어 직접 설치합니다.
- Mac 앱은 임시 서명 상태로 Apple 공증을 받지 않았습니다. iPad IPA는 TrollStore 테스트용이며 이번 변경은 버전과 빌드 번호에 한정됩니다. 실제 iPad의 화면 수신, 재연결 및 Pencil 동작은 추가 확인이 필요합니다.

## v0.4.0 · iPad 0.4.0 (20) · 무드라이버 하드웨어 H.264/HEVC + VB-CABLE 마이크

### 하드웨어 영상 스트리밍 & 성능
- **하드웨어 H.264 / HEVC 스트리밍 (`VID1`)**: Windows(D3D11 + Media Foundation NVENC/QSV/AMF), macOS(ScreenCaptureKit + VideoToolbox), iPadOS(VideoToolbox) 하드웨어 인코딩·디코딩을 추가했습니다. 미지원 환경이나 오류 시 JPEG 경로로 자동 복귀합니다.
- **Windows Media Foundation 안정화 (GPU 리셋/지연 수정)**:
  - DXGI Desktop Duplication 표면을 자체 `bgra_copy` 텍스처로 복사하고 리소스를 해제한 뒤 `ReleaseFrame()`을 호출하도록 분리해 GPU 리셋(`nvlddmkm` Event ID `153`) 원인을 제거했습니다.
  - 4-슬롯 NV12 링 버퍼·뷰 재사용, `IMFDXGIDeviceManager::LockDevice` + `context->Flush()`, 디스플레이 어댑터 벤더 일치 MFT 선택, `MF_LOW_LATENCY` 및 하드웨어 스트림 구간 `HighResTimerGuard`(`timeBeginPeriod(1)`)를 적용했습니다.
  - A/B 기준선 비교 및 문제 분리를 위한 `STROKESPAN_DISABLE_HW_VIDEO=1` 환경 변수와 단계별 `HRESULT` 진단 로그를 추가했습니다.
- **JPEG & 오디오 파이프라인 개선 (beta.19 반영)**:
  - DXGI 프레임 축소를 4스레드 JPEG 워커 풀로 이관하고 출력 순서 역전을 차단했습니다.
  - iPad `AudioMirrorPlayer` 큐 정책(3→최대 5→언더런 후 4)과 Wi-Fi 쓰기 지연 백프레셔(`VideoBudget`)를 개선했습니다.

### iPad → PC 마이크 입력 (VB-CABLE 연동 · 무드라이버)
- **VB-CABLE WASAPI 출력기**: 커널 드라이버·EV 서명 없이 무료 VB-CABLE(`CABLE Input`)을 자동 감지해 iPad `MIC1`(48kHz mono PCM16, 20ms) 음성을 저지연으로 재생합니다. Discord·Zoom·OBS·Windows 녹음기에서 `CABLE Output`을 마이크 입력으로 사용할 수 있습니다.
- **에코 방지 & 안정성**: 일반 스피커 자동 출력을 금지하고, `CABLE Input`이 Windows 기본 출력 장치로 잡혀 있을 때 WASAPI 루프백과의 무한 에코를 막기 위해 자동 차단·경고합니다. 300ms 링 버퍼(60ms 프리버퍼·350ms 무응답 무음·44.1kHz 리샘플링·`default_output_config` F32 우선 선택)를 적용했습니다.
- **iPad 마이크 패킷 손실 수정**: iOS `AVAudioEngine` 100ms 버스트 콜백 시 5청크 중 4청크가 버려지던 문제를 유한 FIFO 전송 큐(`pendingPackets`)와 `setPreferredIOBufferDuration(0.02)`로 수정했습니다.
- **호스트 설정 UI / CLI**: Windows GUI 설정에 **iPad 마이크 입력 (VB-CABLE)** 상태 표시·장치 선택·새로고침을 추가하고, CLI에 `--mic-device` / `--no-mic` 옵션을 추가했습니다.

### 브랜치 & 웹 배포 정리
- 0.5 커스텀 Windows 가상 드라이버(IDD/WaveRT/VHF) 및 브로커 작업물은 `feat/drivers-v05` · `feat/streaming-v05` 브랜치에 보존하고, `develop`을 무드라이버 단일 실행판(`0.4.0`)으로 정리했습니다.
- 다운로드 센터 웹 페이지(`center/src/releases.rs`) 설명을 `v0.4.0` 기능에 맞게 갱신했습니다.

## v0.3.0-beta.10 · iPad 0.3.0 (14) · USB V2

- Windows와 macOS CLI가 GUI와 같은 여섯 자리 USB 인증을 사용합니다. 재등록 도중 취소하거나 최종 확인이 실패해도 PC의 이전 페어링을 유지합니다.
- 펜 입력 성공 후에만 상태를 반영합니다. 버튼 해제 실패 시 재시도하고, 호스트 인증이 거절되면 연결을 정리합니다.
- iPad는 연결을 재시도할 때 원래 PC를 대상으로 합니다. Pencil의 중간 샘플을 수집하고 JPEG 디코딩 대기는 최신 한 장으로 제한합니다.
- 정지 화면에서는 캡처 빈도를 줄입니다. iPad에 디코딩 시간과 Wi-Fi 왕복 시간을 표시합니다.
- 고정 화면에 PencilKit으로 주석을 달고 PNG로 공유할 수 있습니다.
- Mac의 호스트 신원과 USB 페어링 저장 파일은 Keychain 키로 암호화합니다. 이전 프로그램으로 돌아갈 때 새 파일을 읽지 못할 수 있습니다.
- 센터 배포본에 파일 스트리밍과 매니페스트 캐시를 추가했습니다. 운영 센터 적용은 별도입니다.
- 배포 과정은 같은 커밋의 IPA를 새로 빌드하고 이전 IPA를 가져오지 않습니다. 앱은 설치된 버전과 빌드 번호를 비교합니다.

## 이전 버전

[이전 릴리스 전체 보기](https://github.com/organic4597/strokespan/releases)
