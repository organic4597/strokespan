# StrokeSpan

**iPad에서 데스크톱 화면을 보며 Apple Pencil로 그리세요.**

<img src="assets/connection.svg" alt="데스크톱 모니터와 iPad를 한 획으로 이은 연결 개념도" width="900" height="300">

StrokeSpan은 같은 네트워크에서 데스크톱 화면을 iPad로 복제합니다. 그림은 데스크톱 앱에서 작업하고, Apple Pencil 입력은 iPad에서 보냅니다.

**Windows + iPadOS 16.5에서 화면 표시와 펜 드래그를 확인했습니다.** macOS 호스트는 CI를 통과했으며, 화면 캡처와 입력은 Mac 실기기에서 검증할 예정입니다. 계정 로그인(로그인 센터)과 Apple USB 터널 기반 유선 모드는 코드가 준비됐고 실기기 검증을 남겨 두었습니다.

[릴리스 다운로드](https://github.com/organic4597/strokespan/releases) · [Windows에서 연결하기](#windows에서-연결하기) · [계정 로그인](#계정-로그인--로그인-센터) · [USB 유선 모드](#usb-유선-모드-실험적) · [iPad 앱 빌드·설치](#ipad-앱-빌드설치) · [개발 로드맵](#다음-작업) · [CI 실행 기록](https://github.com/organic4597/strokespan/actions/workflows/ci.yml)

## 지원 상태

| 영역 | Windows | macOS |
| --- | --- | --- |
| 화면 캡처 | GDI `StretchBlt` + JPEG, 검증됨 | `CGDisplayCreateImage` + JPEG, 구현됨·**실기기 미검증** |
| 펜 주입 | `InjectSyntheticPointerInput` (필압·기울기), 검증됨 | `CGEvent` (필압만, 기울기 없음), 구현됨·미검증 |
| 좌/우 클릭 | `SendInput` 가상 데스크톱 절대 좌표, 검증됨 | `CGEvent` 버튼 이벤트, 구현됨·미검증 |
| 다중 모니터 | 3대 캡처 검증됨 (음수 좌표 포함) | 열거·선택 구현, 미검증 |
| 계정 로그인·기기 코드 | 로그인 센터 + 호스트 등록 구현, 실기기 미검증 | 동일 코드 공유 |
| 유선 USB | Apple usbmuxd 터널 구현 (실험적) | usbmuxd 터널 구현, 미검증 |
| 트레이 UI·QR 페어링 | 예정 | 예정 |

macOS는 화면 기록(Screen Recording)과 손쉬운 사용(Accessibility) 권한이 필요합니다. 첫 실행 시 시스템 설정에서 허용해야 하며, 허용 전에는 검은 화면 또는 입력 무시로 나타납니다.

현재 macOS 백엔드는 CLI입니다. iPad 앱과 프로토콜은 두 플랫폼이 동일합니다.

현재 기본 연결 방식은 **LAN 화면 복제**입니다. 같은 네트워크에서 화면과 펜 데이터는 두 기기 사이를 직접 오갑니다. 로그인 센터는 계정 인증과 일회용 연결 티켓 발급만 담당하며 화면·펜 데이터는 중계하지 않습니다. 같은 원칙으로 Apple USB 터널을 쓰는 **유선 모드**와 가상 모니터 화면 확장을 개발 중입니다.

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

## 계정 로그인 · 로그인 센터

로그인 센터는 선택 기능입니다. 링크를 직접 붙여넣는 LAN 연결은 계정 없이 그대로 동작합니다. 로그인 센터는 계정 인증, 기기 등록, 6자리 기기 코드 승인, 일회용 연결 티켓 발급만 맡습니다. 티켓은 Ed25519로 서명되고 호스트 id와 TLS 지문에 묶이며, 호스트가 로컬에서 검증합니다. **화면과 펜 데이터는 로그인 센터를 거치지 않습니다.**

```powershell
# 센터 서버 (Rust + axum + SQLite)
cargo run --locked -p strokespan-center -- add-user you@example.com
cargo run --locked -p strokespan-center -- serve 0.0.0.0:8080

# 호스트를 계정에 등록 (한 번만)
.\pencil-display.exe --listen 192.168.1.50:45902 --center https://center.example.com --email you@example.com --name "작업실 PC"
```

호스트가 출력한 6자리 코드를 iPad 앱의 **Account login** 항목에서 승인하면, iPad는 로그인 센터에서 받은 연결 티켓으로 데스크톱에 직접 접속합니다. 티켓은 단일 사용이며 연결 창은 약 90초, 세션은 1시간입니다.

## USB 유선 모드 (실험적)

데이터 케이블로 iPad를 PC에 연결하고 iPad에서 **이 컴퓨터 신뢰**를 허용한 뒤 실행합니다. Apple의 로컬 usbmuxd 서비스(Windows는 Apple Mobile Device Service)가 필요합니다.

```powershell
.\pencil-display.exe --usb --monitor 1 --fps 60
```

1. iPad 앱 설정에서 **USB cable → Listen over USB**를 누릅니다. 32자리 코드가 표시됩니다.
2. 호스트가 묻는 코드를 입력합니다.
3. 화면과 펜 데이터는 USB 케이블 안에서만 오갑니다. LAN 포트를 열지 않습니다.

USB 경로는 iPadOS 16.5 실기기에서 아직 검증하지 않았습니다. 여러 대가 연결돼 있으면 `--usb-device <serial>`로 대상을 고릅니다.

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
| `--center` | | 로그인 센터 주소. 계정 등록과 티켓 검증에 사용 |
| `--email` / `--name` | | `--center`와 함께 쓰는 계정 이메일과 기기 이름 |
| `--usb` | 꺼짐 | Apple USB 터널로 직접 연결 (실험적, LAN 리스너 없음) |
| `--usb-device` | | `--usb`에서 대상 iPad 일련번호 지정 |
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
| [`src/authorization.rs`](src/authorization.rs) | Ed25519 연결 티켓 발급·검증 |
| [`src/usb.rs`](src/usb.rs), [`src/usb_host.rs`](src/usb_host.rs) | Apple usbmuxd 클라이언트와 USB 세션 |
| [`center/`](center/) | 로그인 센터 (axum, SQLite, Argon2id) |
| [`src/protocol.rs`](src/protocol.rs) | 입력 검증과 데스크톱 좌표 변환 |
| [`ipad/`](ipad/) | SwiftUI 앱과 IPA 빌드 스크립트 |
| [`tests/`](tests/) | 프로토콜·세션·Windows 캡처와 입력 테스트 |

```text
cargo fmt --all -- --check
cargo clippy --locked --workspace --all-targets -- -D warnings
cargo test --locked --workspace -- --test-threads=1
```

[CI](.github/workflows/ci.yml)는 Windows와 macOS에서 이 검사를 실행합니다. [릴리스 워크플로](.github/workflows/release.yml)는 `v*` 태그에서 Windows x64, macOS arm64/x64 CLI 바이너리를 패키징합니다. IPA는 위의 별도 빌드 절차를 사용합니다.

## 다음 작업

1. Windows 트레이 아이콘 + 설정 창 + 화면 오버레이 (모니터·FPS·품질·연결 상태).
2. 인증서·토큰을 파일로 보존해 재실행 후에도 iPad가 자동 재연결.
3. 페어링 링크 QR 코드 표시.
4. Mac에서 화면 캡처·펜 입력과 유선/무선 연결을 실기기로 검증하고 메뉴 막대 UI와 앱 패키징 개발.
5. iPadOS 16.5 실기기에서 계정 로그인·USB 유선 모드 검증.
6. 운영 서버 구축: [docs/server-deployment.md](docs/server-deployment.md) 계획에 따라 센터 배포·백업·모니터링 적용.
7. 확장(가상) 디스플레이와 외부 네트워크용 선택적 릴레이.

자세한 제품 정의는 [docs/PRODUCT.md](docs/PRODUCT.md), 전체 개발 로드맵은 [docs/ROADMAP.md](docs/ROADMAP.md), 연결·인증 구조는 [docs/connection-plan.md](docs/connection-plan.md), 운영 서버 구축 절차는 [docs/server-deployment.md](docs/server-deployment.md)를 참고하세요.

### 앱 아이콘

[SVG 원본](assets/strokespan.svg)은 아이보리 바탕에 열린 타원과 먹색 획을 담았습니다. 직선과 모서리를 없애 작은 크기에서도 붓 획의 곡선이 먼저 보이게 했습니다. Mac 아이콘은 Dock에서 모양이 읽히도록 투명 여백을 둡니다.

- iPad: Windows IPA 빌드와 Xcode용 AppIcon에 적용했습니다.
- Mac: [StrokeSpan.icns](assets/StrokeSpan.icns)를 준비했습니다. Mac에서 앱을 패키징할 때 `Contents/Resources`에 넣고 `Info.plist`의 `CFBundleIconFile`을 `StrokeSpan.icns`로 설정합니다.
