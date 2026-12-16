<div align="center">
<img src="assets/github-banner.jpg" alt="StrokeSpan" width="100%">

# StrokeSpan

iPad에서 PC 화면을 보고 Apple Pencil로 그립니다. 영상과 입력은 같은 네트워크 또는 USB 케이블로 직접 오갑니다.

[다운로드 센터](https://strokespan.pyochang.online/) · [GitHub Releases](https://github.com/organic4597/strokespan/releases) · [설치와 문제 해결](docs/wiki/Quick-Start-and-Installation.md) · [변경 기록](CHANGELOG.md)
</div>

## 처음 연결할 때

| 연결 | PC | iPad |
|---|---|---|
| USB | Windows에서 Apple Devices를 설치하고 데이터 케이블을 연결합니다. 호스트의 USB 탭에서 iPad를 선택합니다. | 컴퓨터를 신뢰한 뒤 **Listen over USB**를 누릅니다. 화면의 여섯 자리를 PC에 입력합니다. |
| Wi-Fi · 계정 | Windows 호스트에서 로그인하고 공유할 모니터를 선택합니다. | 같은 계정으로 로그인해 **PC에 나온 코드**를 입력합니다. 이후 등록된 PC를 선택합니다. |
| Wi-Fi · 수동 | `pencil-display --listen 192.168.1.50:45902`에서 예시 IP를 PC의 LAN 주소로 바꿉니다. | Manual LAN에 출력된 `wss://` 링크 전체를 붙여넣습니다. 링크는 호스트 재시작 전까지 재사용할 수 있는 비밀정보입니다. |

USB와 Wi-Fi의 승인 코드는 입력 방향이 반대입니다. USB에는 로그인 센터가 필요 없습니다. Wi-Fi 계정 모드도 영상 중계는 하지 않으므로 서로 통신할 수 있는 네트워크가 필요합니다.

## 베타 설치 파일

이 안내는 **`develop`의 v0.5.0-beta.2** 기준입니다. `main`의 실행 코드는 실기기 검증을 마친 정식 기준선입니다. [베타 소스](https://github.com/organic4597/strokespan/tree/develop)와 [릴리스별 파일](https://github.com/organic4597/strokespan/releases)을 구분해 주세요.

| 환경 | 파일 | 지원 범위 |
|---|---|---|
| Windows x64 | `strokespan-windows-x64.zip` | 압축 해제 후 `pencil-display.exe` 실행. 트레이, 모니터 선택, Windows 펜 입력, 시스템 오디오 |
| macOS Apple Silicon | `strokespan-macos-arm64.dmg` | CLI 중심. 화면 기록·손쉬운 사용 권한 필요. 마우스 이벤트에 압력 값을 전달하며 Windows와 동일한 기울기 입력을 보장하지 않습니다. |
| iPadOS 16 이상 | `StrokeSpan-iPad.ipa` | 0.5.0 빌드 20, TrollStore 호환 환경용 임시 서명. 일반 App Store 설치 파일이 아닙니다. |
| Linux x64 | `strokespan-center-linux-x64.tar.gz` | 계정·장치·다운로드 센터를 직접 운영할 때만 필요합니다. |

## 그리기와 주석

- **Smart**: Windows에서 활성 앱에 따라 펜 또는 마우스를 선택합니다. 필압이 필요하면 **Pen**으로 고정하세요.
- **Mouse**: 탭과 드래그로 데스크톱을 조작합니다. 두 손가락으로 스크롤합니다.
- **주석**: 도구 막대의 연필 버튼으로 현재 화면을 고정합니다. PencilKit으로 표시하고 PNG로 공유합니다. 기본적으로 이 모드의 획은 PC 앱에 입력되지 않습니다.
- **주석 PC 미러링**: 주석 화면에서 **PC 미러링**을 켜면 이후에 그린 획만 StrokeSpan이 캡처하도록 선택한 모니터의 최대화된 활성 앱에 펜 입력으로 보냅니다. 창 모드·다른 모니터·해상도 변경은 지원하지 않습니다. 실행 취소·다시 실행·지우개·전체 지우기는 iPad에만 적용됩니다.
- **진단**: FPS는 바뀐 화면의 수신 빈도입니다. JPEG는 디코딩 시간, RTT는 Wi-Fi 왕복 시간으로, 펜부터 화면까지의 전체 지연과 다릅니다.

## 문서 및 개발

[사용 가이드](docs/wiki/Home.md) · [전송 구조](docs/wiki/Architecture-and-Protocol.md) · [로드맵](docs/ROADMAP.md) · [배포 정책](docs/RELEASE-POLICY.md) · [실기기 체크리스트](docs/testing/beta10.md)

```sh
git switch develop
cargo fmt --all -- --check
cargo clippy --locked --workspace --all-targets -- -D warnings
cargo test --locked --workspace -- --test-threads=1
```

Windows와 macOS에서 호스트를 빌드합니다. iPad 앱의 Xcode 프로젝트는 `ipad/PencilDisplay.xcodeproj`입니다. Linux에서는 센터와 공통 로직을 검증할 수 있습니다.
