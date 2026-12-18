<div align="center">
<img src="assets/github-banner.jpg" alt="StrokeSpan" width="100%">

# StrokeSpan

iPad에서 PC 화면을 저지연으로 보고 Apple Pencil로 그리며 양방향 오디오까지 주고받습니다. 영상·입력·오디오는 같은 네트워크(Wi-Fi) 또는 USB 케이블로 직접 오갑니다.

[다운로드 센터](https://strokespan.pyochang.online/) · [GitHub Releases](https://github.com/organic4597/strokespan/releases) · [설치와 문제 해결](docs/wiki/Quick-Start-and-Installation.md) · [변경 기록](CHANGELOG.md)
</div>

> **v0.5.0-beta.10 베타** · Write 필기 모드와 별개로 Mouse/Pen/Smart 입력 모드에서 Apple Pencil로 PC를 조작할 수 있습니다. Write에서는 기존 PencilKit 도구 팔레트로 라이브 PC 화면에 쓰고 선택한 모니터의 투명 오버레이로 실시간 미러링합니다. Apple Silicon과 macOS 13 이상의 네이티브 GUI도 포함합니다. [설치, 권한 및 연결 안내](docs/MACOS-GUI.md)를 확인하세요.

## 주요 기능 (`v0.5.0-beta.10` · `iPad 0.5.0 (30)`)

- **하드웨어 H.264 / HEVC 스트리밍 (`VID1`)**: Windows D3D11 + Media Foundation(NVENC/QSV/AMF), macOS ScreenCaptureKit + VideoToolbox, iPadOS VideoToolbox 하드웨어 가속을 지원하며, 미지원 환경이나 오류 시 **DXGI + 4스레드 병렬 JPEG**로 자동 복귀합니다.
- **무드라이버 단일 실행**: 별도 커널 드라이버나 테스트 서명 없이 Windows 단일 실행 파일(`pencil-display.exe`)만으로 동작합니다.
- **양방향 오디오**:
  - **PC → iPad 오디오 미러링 (`AUD1`)**: Windows WASAPI Loopback으로 PC 시스템 소리를 iPad로 실시간 전달합니다.
  - **iPad → PC 마이크 입력 (`MIC1`, 선택 기능)**: 무료 가상 오디오 케이블(**VB-CABLE**)을 설치하면 별도 커널 드라이버 없이 iPad 마이크를 Discord·Zoom·OBS·Windows 녹음기의 입력 장치(`CABLE Output`)로 사용할 수 있습니다.
- **필기 모드 PC 오버레이**: 툴바의 **Write**를 켰을 때만 Apple Pencil로 라이브 PC 화면 위에 로컬 잉크를 그리고, 같은 획을 Windows/macOS의 선택한 모니터 전체에 투명·클릭 통과·캡처 제외 오버레이로 실시간 표시합니다. Write 모드에서는 기존 PencilKit 도구 팔레트의 펜·연필·마커·색상·굵기·지우개를 사용할 수 있으며, 색상과 굵기도 PC 오버레이에 반영됩니다. Write를 끄면 선택한 입력 모드로 돌아갑니다.
- **펜 입력 안정화**: 필기 모드의 PencilKit 입력 경로와 팔레트 응답 상태를 정리해 앱 전환이나 알림창 뒤 Apple Pencil 입력이 간헐적으로 멈추던 문제를 줄였습니다.
- **주석 PC 미러링**: 고정 화면 주석의 **PC 미러링**도 같은 투명 오버레이를 사용합니다. 미러링을 끄거나 주석을 닫으면 PC 오버레이를 지웁니다. PencilKit 화면 고정 주석과 PNG 공유를 지원합니다.
- **HEVC 우선·적응형 전송**: HEVC를 우선 협상하고 미지원 환경은 H.264/JPEG로 대체합니다. 혼잡 시 하드웨어 비트레이트를 60%까지, 프레임률을 최대 절반까지 낮춥니다.

## 처음 연결할 때

| 연결 | PC | iPad |
|---|---|---|
| USB | Windows에서 Apple Devices를 설치하고 데이터 케이블을 연결합니다. 호스트의 USB 탭에서 iPad를 선택합니다. | 컴퓨터를 신뢰한 뒤 **Listen over USB**를 누릅니다. 화면의 여섯 자리를 PC에 입력합니다. |
| Wi-Fi · 계정 | Windows 호스트에서 로그인하고 공유할 모니터를 선택합니다. | 같은 계정으로 로그인해 **PC에 나온 코드**를 입력합니다. 이후 등록된 PC를 선택합니다. |
| Wi-Fi · 수동 | `pencil-display --listen 192.168.1.50:45902`에서 예시 IP를 PC의 LAN 주소로 바꿉니다. | Manual LAN에 출력된 `wss://` 링크 전체를 붙여넣습니다. 링크는 호스트 재시작 전까지 재사용할 수 있는 비밀정보입니다. |

USB와 Wi-Fi의 승인 코드는 입력 방향이 반대입니다. USB에는 로그인 센터가 필요 없습니다. Wi-Fi 계정 모드도 영상 중계는 하지 않으므로 서로 통신할 수 있는 네트워크가 필요합니다.

## iPad → PC 마이크 사용 방법 (선택 · VB-CABLE 연동)

1. Windows PC에 무료 [VB-CABLE](https://vb-audio.com/Cable/)을 설치합니다 (`winget install --id VB-Audio.Cable` 또는 공식 설치 파일).
2. **Windows 설정 → 시스템 → 소리 → 출력**에서 기본 스피커를 원래 사용하던 스피커/헤드셋으로 유지합니다. *(기본 출력이 `CABLE Input`이면 에코 방지를 위해 StrokeSpan이 자동으로 마이크를 차단합니다.)*
3. `pencil-display.exe` 실행 후 iPad와 연결합니다. (GUI 설정 → **iPad 마이크 입력**에서 `준비됨: CABLE Input(VB-Audio Virtual Cable)` 확인 가능)
4. iPad 앱 상단 바 **⚙️ → `iPad microphone` → `Send microphone audio to this PC`** 를 켜고 권한을 허용합니다.
5. Discord·Zoom·OBS·Windows 녹음기 등에서 마이크 입력 장치로 **`CABLE Output(VB-Audio Virtual Cable)`** 을 선택합니다.

*(VB-CABLE 미설치 PC에서는 iPad 마이크 기능만 자동으로 비활성화되며 화면·펜·PC 오디오는 정상 동작합니다.)*

## 설치 파일 (`v0.5.0-beta.10`)

[다운로드 센터](https://strokespan.pyochang.online/) 또는 [GitHub Releases](https://github.com/organic4597/strokespan/releases/tag/v0.5.0-beta.10)에서 동일 커밋으로 빌드·검증된 파일을 받을 수 있습니다.

| 환경 | 파일 | 지원 범위 |
|---|---|---|
| Windows x64 | `strokespan-windows-x64.zip` | 압축 해제 후 `pencil-display.exe` 실행. 하드웨어 H.264/HEVC + DXGI 병렬 JPEG, 트레이, 모니터 선택, 필기 모드 투명 오버레이, PC 오디오 미러링, VB-CABLE 마이크 연동 |
| macOS Apple Silicon | `strokespan-macos-arm64.dmg` | 네이티브 연결 창·메뉴 막대, ScreenCaptureKit + VideoToolbox 및 CLI 호스트. 화면 기록·손쉬운 사용 권한 필요 |
| iPadOS 16 이상 | `StrokeSpan-iPad.ipa` | `0.5.0 (30)`, TrollStore 호환 환경용 임시 서명 (일반 App Store 설치 파일 아님) |
| Linux x64 | `strokespan-center-linux-x64.tar.gz` | 계정·장치·다운로드 센터를 직접 운영할 때만 필요 |

## 그리기와 주석

- **Mouse**에서 Apple Pencil과 손가락으로 PC 버튼을 클릭하거나 드래그합니다. 두 손가락으로 스크롤합니다. 처음 사용할 때는 Mouse가 기본이며 기존에 선택한 모드는 유지됩니다.
- **Pen**에서 PC 앱으로 필압과 기울기를 전달합니다. **Smart**는 Windows에서 활성 앱에 맞춰 펜 또는 마우스 입력을 선택합니다. Write가 꺼진 상태에서 지원하는 Apple Pencil 몸체를 두 번 탭하면 Mouse와 Pen이 전환됩니다. Smart에서는 Mouse로 전환됩니다.
- **Write(필기 모드)**: 툴바의 **Write** 버튼으로 명시적으로 켜며 기본은 꺼짐입니다. 켜면 라이브 PC 화면 위에 로컬 잉크로 그리고 같은 획을 선택한 모니터의 투명 오버레이에 실시간으로 표시합니다. 화면 아래의 **PencilKit 도구 팔레트**에서 펜·연필·마커, 색상, 굵기, 지우개를 선택해 다양한 방식으로 필기할 수 있습니다. 오버레이는 클릭 통과 방식이라 아래 앱 입력을 가로채지 않으며 화면 캡처에서도 제외됩니다. Write를 끄면 iPad 로컬 잉크와 PC 오버레이가 모두 지워집니다.
- **주석**: 도구 막대의 연필 버튼으로 현재 화면을 고정합니다. PencilKit으로 표시하고 PNG로 공유합니다. 이 모드의 획은 PC 앱에 입력되지 않습니다.
- **주석 PC 미러링**: 주석 화면에서 **PC 미러링**을 켜면 새로 그린 획을 같은 투명 오버레이로 표시합니다. 미러링을 끄거나 주석을 닫거나 주석을 모두 지우면 오버레이도 지워집니다. 실행 취소·다시 실행·지우개·전체 지우기는 iPad에만 적용됩니다.
- **진단 / 기준선 전환**: 하드웨어 인코더를 끄고 DXGI + JPEG 경로만 시험하려면 `STROKESPAN_DISABLE_HW_VIDEO=1` 환경 변수로 실행할 수 있습니다.

## 문서 및 개발

[사용 가이드](docs/wiki/Home.md) · [전송 구조](docs/wiki/Architecture-and-Protocol.md) · [로드맵](docs/ROADMAP.md) · [배포 정책](docs/RELEASE-POLICY.md)

```sh
git switch develop
cargo fmt --all -- --check
cargo clippy --locked --workspace --all-targets -- -D warnings
cargo test --locked --workspace -- --test-threads=1
```

- `develop`은 무드라이버 `0.5.x` 기준선이며, 커스텀 Windows 가상 드라이버(IDD/WaveRT/VHF) 개발 코드는 `feat/drivers-v05` · `feat/streaming-v05` 브랜치에 보존되어 있습니다.
