# StrokeSpan

<img src="assets/strokespan.svg" alt="아이보리 바탕에 화면 경계를 건너는 먹색 붓 획" width="104" height="104">

**iPad에서 데스크톱 화면을 보며 Apple Pencil로 그리세요.**

StrokeSpan은 같은 네트워크에서 기존 모니터를 iPad로 복제하고, 펜 입력을 데스크톱 앱으로 보냅니다. Windows 호스트와 iPad 연결은 실기기에서 확인했으며, macOS 호스트는 개발 중입니다.

[연결하기](#빌드와-실행) · [iPad 앱 설치](#ipad-앱) · [개발 로드맵](#다음-작업) · [CI 실행 기록](https://github.com/organic4597/strokespan/actions/workflows/ci.yml)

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

## 저장소 구조

```
src/
  main.rs, host.rs      실행 진입점과 CLI
  protocol.rs           펜 샘플 검증, 좌표 변환, 스트로크 상태
  session.rs            TLS/WSS 서버, 토큰 인증, 단일 클라이언트, 캡처 페이싱
  desktop/
    mod.rs              플랫폼 공통 Monitor 정의
    windows.rs          GDI 캡처, 합성 펜, SendInput 클릭
    macos.rs            Quartz 캡처, CGEvent 주입
tests/                  프로토콜·세션·캡처·입력 주입 테스트
ipad/                   SwiftUI iPad 앱과 IPA 빌드 스크립트
docs/PRODUCT.md         제품 정의와 원칙
.github/workflows/      CI와 릴리스
```

## 빌드와 실행

Rust stable이 필요합니다.

```powershell
cargo test --locked
cargo run --release --locked -- --list-monitors
cargo run --release --locked -- --listen 192.168.1.18:45902
```

호스트는 시작할 때 페어링 링크를 한 줄 출력합니다.

```
wss://192.168.1.18:45902/session#<인증서 SHA-256>.<토큰>
```

iPad 앱에 그대로 붙여넣으면 연결됩니다. `--listen`에는 이 PC의 실제 LAN IPv4 주소나 `127.0.0.1`만 넣을 수 있습니다.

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

## iPad 앱

`ipad/PencilDisplay`는 SwiftUI 앱입니다. 화면은 두 가지 입력 모드를 가집니다.

- **펜 모드**: 펜으로 그리기·드래그, 손가락은 무시(손바닥 거부).
- **손 모드**: 한 손가락 탭 = 좌클릭, 두 손가락 탭 = 우클릭. 펜은 계속 그리기.

빌드는 Windows에서 크로스 컴파일합니다.

```powershell
Set-Location ipad
powershell -ExecutionPolicy Bypass -File .\build-ipa.ps1 -FixLinker
```

결과물은 `ipad/build/PencilDisplay.ipa`입니다. `-FixLinker`는 Swift for Windows의 오래된 `ld64.lld`를 LLVM 것으로 한 번만 바꾸는 옵션입니다. `-MinOs 15.0`으로 최소 버전을 낮출 수 있지만, 이 툴체인의 하한은 iOS 16.0입니다(그 아래는 `_swift_FORCE_LOAD_$_swiftCompatibility56` 미해결).

### TrollStore로 설치

TrollStore로 ad-hoc 서명 `.ipa`를 설치하므로 개발자 계정과 프로비저닝 프로파일이 필요 없습니다.

| iPadOS | TrollStore | 비고 |
| --- | --- | --- |
| 15.5 – 16.6.1 | 지원 | 현재 검증된 기기: 16.5 (20F66) |
| 16.7 RC (20H18) | 지원 | |
| 16.7.x 정식 / 17.0 이상 | 미지원 | TrollStore 설치 불가 |

> **iPadOS를 업데이트하지 마세요.** 16.6.1 이하가 서명 해제되어 재설치가 불가능하고, TrollStore 2.1.1의 지원도 16.6.1에서 끝납니다.

## CI/CD

- `.github/workflows/ci.yml`: `windows-latest`와 `macos-latest`에서 `fmt --check`, `clippy -D warnings`, `test`.
- `.github/workflows/release.yml`: `v*` 태그 푸시 시 Windows x64, macOS arm64/x64 바이너리를 빌드해 GitHub Release에 첨부.

macOS 백엔드는 Windows 개발 PC에서 컴파일할 수 없으므로(macOS용 C 툴체인 부재), CI의 macOS 러너가 유일한 컴파일 검증 경로입니다.

## 다음 작업

1. Windows 트레이 아이콘 + 설정 창 + 화면 오버레이 (모니터·FPS·품질·연결 상태).
2. 인증서·토큰을 파일로 보존해 재실행 후에도 iPad가 자동 재연결.
3. 페어링 링크 QR 코드 표시.
4. Mac에서 화면 캡처·펜 입력을 실기기로 검증하고 메뉴 막대 UI와 앱 패키징 개발.
5. 계정 로그인·기기 코드로 외부 네트워크에서 릴레이 연결. 같은 네트워크에서는 LAN 직접 연결 유지.
6. 유선 USB 모드와 확장(가상) 디스플레이.

자세한 제품 정의는 [docs/PRODUCT.md](docs/PRODUCT.md)를 참고하세요.

### 앱 아이콘

[SVG 원본](assets/strokespan.svg)은 종이를 닮은 아이보리 바탕과 한 획으로 구성했습니다. 획이 화면 테두리의 열린 부분을 가로지르는 형태는 기기 사이로 펜 입력을 보내는 동작을 나타냅니다. iPad는 화면 전체를 채우고, Mac 아이콘은 Dock에서 모양이 읽히도록 투명 여백을 둡니다.

- iPad: Windows IPA 빌드와 Xcode용 AppIcon에 적용했습니다.
- Mac: [StrokeSpan.icns](assets/StrokeSpan.icns)를 준비했습니다. Mac에서 앱을 패키징할 때 `Contents/Resources`에 넣고 `Info.plist`의 `CFBundleIconFile`을 `StrokeSpan.icns`로 설정합니다.
