# StrokeSpan

**iPad에서 데스크톱 화면을 보며 Apple Pencil로 그리세요.**

<img src="assets/connection.svg" alt="데스크톱 모니터와 iPad를 한 획으로 이은 연결 개념도" width="900" height="300">

StrokeSpan은 같은 네트워크에서 데스크톱 화면을 iPad로 복제합니다. 그림은 데스크톱 앱에서 작업하고, Apple Pencil 입력은 iPad에서 보냅니다.

**Windows + iPadOS 16.5에서 화면 표시와 펜 드래그를 확인했습니다.** macOS 호스트는 CI를 통과했으며, 화면 캡처와 입력은 Mac 실기기에서 검증할 예정입니다.

[릴리스 다운로드](https://github.com/organic4597/strokespan/releases) · [Windows에서 연결하기](#windows에서-연결하기) · [iPad 앱 빌드·설치](#ipad-앱-빌드설치) · [개발 로드맵](#다음-작업) · [CI 실행 기록](https://github.com/organic4597/strokespan/actions/workflows/ci.yml)

## 지원 상태

| 영역 | Windows | macOS |
| --- | --- | --- |
| 화면 캡처 | GDI `StretchBlt` + JPEG, 검증됨 | `CGDisplayCreateImage` + JPEG, 구현됨·**실기기 미검증** |
| 펜 주입 | `InjectSyntheticPointerInput` (필압·기울기), 검증됨 | `CGEvent` (필압만, 기울기 없음), 구현됨·미검증 |
| 좌/우 클릭 | `SendInput` 가상 데스크톱 절대 좌표, 검증됨 | `CGEvent` 버튼 이벤트, 구현됨·미검증 |
| 다중 모니터 | 3대 캡처 검증됨 (음수 좌표 포함) | 열거·선택 구현, 미검증 |
| 트레이 UI·QR 페어링 | 예정 | 예정 |

macOS는 화면 기록(Screen Recording)과 손쉬운 사용(Accessibility) 권한이 필요합니다. 첫 실행 시 시스템 설정에서 허용해야 하며, 허용 전에는 검은 화면 또는 입력 무시로 나타납니다.

현재 macOS 백엔드는 CLI입니다. iPad 앱과 프로토콜은 두 플랫폼이 동일합니다.

현재 연결 방식은 **LAN 화면 복제**입니다. USB, 가상 모니터를 통한 화면 확장, 외부 네트워크 접속은 개발 계획에 있습니다.

## Windows에서 연결하기

[릴리스](https://github.com/organic4597/strokespan/releases)에서 Windows ZIP과 iPad IPA를 받을 수 있습니다. 두 기기는 같은 로컬 네트워크에 연결합니다.

Windows ZIP을 풀고 PowerShell에서 실행합니다. 소스에서 실행하려면 대신 아래 `cargo` 명령을 사용하세요.

```powershell
.\pencil-display.exe --list-monitors
.\pencil-display.exe --listen 192.168.1.50:45902 --monitor 1
```

1. Windows에서 `ipconfig`로 LAN IPv4 주소를 확인합니다.
2. 저장소 루트에서 다음 명령을 실행합니다. `192.168.1.50`과 `1`을 PC 주소와 연결할 모니터 번호로 바꾸세요.

```powershell
cargo run --release --locked -- --list-monitors
cargo run --release --locked -- --listen 192.168.1.50:45902 --monitor 1
```

3. 호스트가 출력한 `wss://` 페어링 링크 전체를 iPad 앱에 붙여넣고 **Connect**를 누릅니다. 호스트를 다시 시작하면 새 링크를 사용합니다.

## iPad 앱 빌드·설치

Windows에서 Swift, LLVM, Python 3, Windows IPA Builder와 iPhoneOS 16.5 SDK를 준비한 뒤 실행합니다.

```powershell
Set-Location ipad
powershell -ExecutionPolicy Bypass -File .\build-ipa.ps1 -Builder "C:\tools\WindowsIPABuilder"
```

결과물은 `ipad/build/PencilDisplay.ipa`입니다. 기존 Swift 링커가 iOS 링크를 거부하면 첫 실행에 `-FixLinker`를 추가합니다. TrollStore에서 IPA 파일을 열어 설치합니다. **iPadOS 16.5(20F66)에서 이전 빌드를 설치해 확인했습니다.** 현재 빌드의 최소 OS는 16.0입니다.

> TrollStore를 사용하는 검증 기기는 iPadOS 16.5에 유지합니다.

| 입력 모드 | Apple Pencil | 손가락 |
| --- | --- | --- |
| **Pen** | 그리기·드래그 | 무시 |
| **Tap** | 그리기·드래그 | 한 손가락 탭으로 좌클릭, 두 손가락 탭으로 우클릭 |

## 호스트 옵션

| 옵션 | 기본값 | 설명 |
| --- | --- | --- |
| `--listen` | `127.0.0.1:45902` | 바인딩 주소. iPad 연결 시 LAN IP 필요 |
| `--monitor` | `1` | `--list-monitors`가 보여주는 번호 |
| `--fps` | `24` | 초당 프레임 상한 (최대 60) |
| `--max-edge` | `1600` | 전송 이미지의 긴 변 픽셀 |
| `--quality` | `78` | JPEG 품질 (40–95) |
| `--capture-layered` | 꺼짐 | Windows의 레이어 창을 캡처하는 옵션. 커서 깜빡임을 비교할 때는 끈 상태로 테스트 |
| `--list-monitors` | | 모니터 목록을 출력하고 종료 |

## 프로토콜

- 전송: HTTPS/WSS, 자체 서명 인증서 + `rcgen`, 클라이언트는 인증서 SHA-256 지문을 핀닝, `Authorization: Bearer <토큰>`.
- 호스트 → iPad: 바이너리 JPEG 한 장. 데스크톱 픽셀이 바뀔 때만 전송합니다.
- iPad → 호스트: JSON 텍스트 한 건(512바이트 이하).

```json
{"phase":"down","x":0.42,"y":0.31,"pressure":0.63,"tilt_x":-12.5,"tilt_y":7.0}
{"phase":"down","x":0.42,"y":0.31,"pressure":0.0,"tilt_x":0.0,"tilt_y":0.0,"click":"left"}
```

`x`/`y`/`pressure`는 0–1, `tilt`는 ±90도, `click`은 손 모드의 한 번짜리 클릭 명령입니다.
한 번에 한 클라이언트만 연결되며 두 번째 연결은 `409`를 받습니다. 15초 동안 입력이 없으면 세션을 닫고, 5초마다 Ping으로 유지합니다.

## 문제 해결

- **연결하면 PC 커서가 빠르게 깜빡임**: 원인 후보인 `CAPTUREBLT`를 기본 캡처에서 뺐습니다. 새 빌드에서 증상 재현 여부는 실기기 확인이 필요합니다.
- **iPad가 연결되지 않음**: `--listen`에 LAN IPv4를 넣었는지, Windows 방화벽에서 해당 포트 인바운드가 허용됐는지 확인합니다.
- **검은 화면**: 모니터 번호가 맞는지 `--list-monitors`로 확인합니다. macOS는 화면 기록 권한도 확인합니다.
- **펜은 그려지는데 클릭이 안 됨**: 클릭은 손 모드에서만 동작합니다. 관리자 권한 앱에는 UIPI 때문에 입력이 전달되지 않습니다.

## 개발

| 위치 | 역할 |
| --- | --- |
| [`src/desktop/`](src/desktop/) | Windows·macOS 화면 캡처와 입력 주입 |
| [`src/host.rs`](src/host.rs), [`src/session.rs`](src/session.rs) | 호스트 CLI와 WSS 스트리밍 |
| [`src/protocol.rs`](src/protocol.rs) | 입력 검증과 데스크톱 좌표 변환 |
| [`ipad/`](ipad/) | SwiftUI 앱과 IPA 빌드 스크립트 |
| [`tests/`](tests/) | 프로토콜·세션·Windows 캡처와 입력 테스트 |

```text
cargo fmt --all -- --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked -- --test-threads=1
```

[CI](.github/workflows/ci.yml)는 Windows와 macOS에서 이 검사를 실행합니다. [릴리스 워크플로](.github/workflows/release.yml)는 `v*` 태그에서 Windows x64, macOS arm64/x64 CLI 바이너리를 패키징합니다. IPA는 위의 별도 빌드 절차를 사용합니다.

## 다음 작업

1. Windows 트레이 아이콘 + 설정 창 + 화면 오버레이 (모니터·FPS·품질·연결 상태).
2. 인증서·토큰을 파일로 보존해 재실행 후에도 iPad가 자동 재연결.
3. 페어링 링크 QR 코드 표시.
4. Mac에서 화면 캡처·펜 입력을 실기기로 검증하고 메뉴 막대 UI와 앱 패키징 개발.
5. 계정 로그인·기기 코드로 외부 네트워크에서 릴레이 연결. 같은 네트워크에서는 LAN 직접 연결 유지.
6. 유선 USB 모드와 확장(가상) 디스플레이.

자세한 제품 정의는 [docs/PRODUCT.md](docs/PRODUCT.md)를 참고하세요.

### 앱 아이콘

[SVG 원본](assets/strokespan.svg)은 아이보리 바탕에 열린 타원과 먹색 획을 담았습니다. 직선과 모서리를 없애 작은 크기에서도 붓 획의 곡선이 먼저 보이게 했습니다. Mac 아이콘은 Dock에서 모양이 읽히도록 투명 여백을 둡니다.

- iPad: Windows IPA 빌드와 Xcode용 AppIcon에 적용했습니다.
- Mac: [StrokeSpan.icns](assets/StrokeSpan.icns)를 준비했습니다. Mac에서 앱을 패키징할 때 `Contents/Resources`에 넣고 `Info.plist`의 `CFBundleIconFile`을 `StrokeSpan.icns`로 설정합니다.
