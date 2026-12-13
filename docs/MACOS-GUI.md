# StrokeSpan macOS 호스트

## v0.4.1-beta.2 · 2026-12-14

[GitHub 프리릴리스](https://github.com/organic4597/strokespan/releases/tag/v0.4.1-beta.2)에서 `strokespan-macos-arm64.dmg`를 열고 StrokeSpan을 응용 프로그램 폴더로 옮긴다. Apple Silicon과 macOS 13 이상이 필요하다. 앱은 임시 서명 상태이며 Apple 공증을 받지 않았다. 기존 앱이 메뉴 막대에 남아 있으면 ⌘Q로 종료하고 새 앱을 연다.

### 연결과 설정

- 첫 화면에서 iPad와 같은 계정으로 로그인하거나 **로그인 없이 계속**을 누른다. 로그인만으로 화면이 공유되지는 않는다. 나중에 **설정(⌘,)** 에서 로그인하거나 이 Mac의 등록을 해제할 수 있다.
- **Wi-Fi → 계정 연결**에서 같은 네트워크의 Mac 주소를 선택하고 **Wi-Fi 공유 시작**을 누른다. 처음 등록할 때는 Mac의 승인 코드를 iPad에 입력하고 **StrokeSpan Mac**을 선택한다. 계정 비밀번호는 저장하지 않는다. 로그인 상태는 Mac 키체인으로 보호해 앱을 다시 열어도 유지한다.
- **Wi-Fi → 수동 링크**에서 링크를 생성하고 복사한 뒤 iPad의 **Manual LAN pairing link**에 붙여넣는다. 링크는 공유 중 재사용할 수 있으므로 다른 사람에게 보내지 않는다. 중지하면 링크가 만료된다.
- 앱을 열 때와 24시간마다 다운로드 센터에서 새 버전을 확인한다. 자동 알림은 공유가 끝난 뒤에 표시한다. 다운로드, 나중에 알림, 이번 버전 건너뛰기 중에서 선택한다. 다운로드한 DMG의 크기와 SHA-256을 확인한 다음 Finder에서 보여 준다. 설치하려면 앱을 종료하고 직접 교체한다. 설정에서 자동 확인을 끄거나 직접 확인할 수 있다.
- **권한**에서 화면 기록을 허용한다. 기본값은 보기 전용이다. 탭·드래그·스크롤로 Mac을 조작하려면 **iPad에서 Mac 조작 허용**을 켜고 손쉬운 사용도 허용한다. 권한 요청은 사용자가 버튼을 누를 때만 진행한다. 화면 기록 허용 후에는 ⌘Q로 앱을 종료하고 다시 연다. 목록에 StrokeSpan이 여러 개 있으면 현재 설치한 앱을 허용한다.
- iPad의 잠금을 풀고 데이터 케이블로 연결한다. 컴퓨터 신뢰를 승인하고 iPad의 StrokeSpan에서 **Listen over USB**를 누른다. 일부 0.4.0 iPad 화면에 Windows 대기 문구가 표시되어도 Mac에서 같은 USB V2 절차를 쓴다.
- Mac의 **USB** 탭에서 기기를 선택하고 iPad의 6자리를 입력한 뒤 **USB 연결**을 누른다. 같은 기기에는 **저장된 연결 사용**을 누른다. 재등록이 필요할 때는 iPad에서 새 코드를 받는다. USB 목록에는 다른 Apple 기기도 표시될 수 있으므로 일련번호 끝 네 자리를 확인한다.
- 화면과 화질은 왼쪽에서 바꾼다. **설정(⌘,)** 에서 최대 24·30·45·60 FPS와 하드웨어 인코딩을 조절한다. 화질별 JPEG 품질은 아래 표를 따른다. 영상이 깨지면 공유를 중지하고 하드웨어 인코딩을 끈 채 다시 연결한다.
- 첫 영상 프레임을 전송하면 공유 중으로 표시한다. 창을 닫으면 기본적으로 메뉴 막대에 남는다. 메뉴 막대에서 창을 열거나 공유를 중지할 수 있다. 메뉴 막대 유지 옵션을 끄면 창을 닫을 때 앱이 종료된다. ⌘Q도 연결을 정리한 뒤 종료한다.

### 소스에서 빌드

Apple 개발자 명령줄 도구와 Rust stable을 설치한 뒤 실행한다. CLI도 앱의 `Contents/MacOS/pencil-display`에 포함된다.

```sh
scripts/build-macos.sh --check
open target/macos/StrokeSpan.app
```

### 실제 코드 경계와 검증 범위

[SwiftUI 연결 창](../macos/ConnectionView.swift), [설정](../macos/SettingsView.swift), [메뉴와 앱 수명](../macos/App.swift)이 [Host](../macos/Host.swift)의 상태를 공유한다. [C 헤더](../macos/Bridge.h)와 [Rust 브리지](../src/mac_gui.rs)가 기기 검색, 시작, 상태 조회, 중지를 연결한다. Rust 작업자 하나가 세션을 소유하며 USB는 RunningUsbSession, 계정 Wi-Fi는 RunningHost, 수동 연결은 BoundSessionServer를 사용한다. macOS 전용 설정은 UserDefaults에 저장하고 기존 CLI 설정과 분리한다. 비밀값은 UserDefaults에 넣지 않는다. USB 등록은 CLI와 같은 암호화된 저장소를 사용한다.

[빌드 스크립트](../scripts/build-macos.sh)는 정적 라이브러리와 Swift를 링크하고 CLI도 포함한다. `--check`는 앱 서명·CLI 실행, 설정 복원, 잘못된 인자 거부 및 브리지 응답을 검사한다. 화면 일러스트는 [SVG](../macos/Devices.svg)를 `rsvg-convert -w 1200 macos/Devices.svg > macos/Devices.png`로 변환해 앱에 포함한다. 실기기 인수에는 실제 iPad에서 첫 화면 수신, 방향과 좌표, 재연결, 케이블 분리, 장시간 공유를 별도로 확인해야 한다.

## 1. 초기 설계 및 재사용 범위 (v0.4.0 기준)

아래 1~4절은 구현 전 조사와 향후 계획을 포함한다. 베타 사용법은 위의 연결과 설정을 따른다.

| 영역 | 저장소에서 확인한 동작 | Mac GUI에 필요한 작업 |
|---|---|---|
| 앱 시작 | [release.yml](../.github/workflows/release.yml)의 DMG는 인자가 없으면 AppleScript로 Terminal에서 도움말을 연다. [main.rs](../src/main.rs)의 Mac 경로는 CLI 전용이다. | 실제 앱 실행 파일과 메뉴 막대를 추가한다. 기존 CLI 경로와 인자 호출을 유지한다. |
| Windows | [gui.rs](../src/gui.rs)의 eframe 화면에 트레이, Win32 단일 실행, 작업자 이벤트, 로그인과 USB 처리 코드가 함께 있다. [Cargo.toml](../Cargo.toml)도 GUI 의존성을 Windows로 한정한다. | 프리셋과 상태 전이 규칙을 공유한다. Win32 API, 콘솔, 트레이 코드는 그대로 둔다. |
| 호스트 | [host.rs](../src/host.rs)의 DesktopBackend는 바이너리 내부에 있다. [lib.rs](../src/lib.rs)에 세션·등록·저장소·런타임은 이미 공개돼 있다. | DesktopBackend와 캡처·입력 어댑터를 라이브러리로 이동해 Mac 앱과 CLI가 같은 구현을 사용한다. |
| 화면 | [desktop/macos.rs](../src/desktop/macos.rs)의 권한 검사는 경고만 출력한다. 주 화면 우선으로 목록을 정렬한 뒤 ID를 버린다. Quartz JPEG는 한 화면을 캡처한다. | 구조화한 권한 상태, 화면의 안정적인 식별과 분리 감지, 권한 거부 시 복구 화면이 필요하다. |
| 영상 | [macos_vt.m](../src/video/macos_vt.m)은 ScreenCaptureKit과 하드웨어 VideoToolbox를 사용한다. [video](../src/video/mod.rs)의 공통 협상은 H.264 우선, 다음 HEVC다. | 기존 협상과 JPEG 복귀를 유지한다. 실제 선택된 경로를 보고하는 이벤트를 추가해야 진단에 표시할 수 있다. |
| 입력 | CGEvent가 클릭·드래그·스크롤 및 마우스 압력 값을 전달한다. Hover와 Eraser 분기는 입력을 보내지 않는다. | 기본 조작부터 검증한다. 앱별 필압과 네이티브 태블릿 지원은 별도 검증 과제다. |
| 연결 | [USB](../src/usb.rs)와 [USB V2](../src/usb_runtime.rs), [계정 호스트](../src/host_runtime.rs), [수동 LAN 서버](../src/session.rs)가 있다. | 창과 메뉴 막대가 하나의 세션 상태를 구독한다. 수동 LAN에는 별도 중지·상태 관리가 필요하다. |
| 오디오 | [audio.rs](../src/audio.rs)의 시스템 소리 캡처와 가상 케이블 출력은 Windows용이다. | Mac에서 오디오·마이크 토글은 숨긴다. 두 기능은 별도 조사 후 추가한다. |

[센터](../center)는 계정·장치·승인·티켓을 담당한다. 화면과 입력은 Mac과 iPad 사이에서 직접 오간다. iPad의 [연결 화면](../ipad/PencilDisplay/PencilDisplayApp.swift)과 기존 통신 형식은 유지한다. Windows 드라이버 브랜치나 서버 변경은 첫 버전에 필요하지 않다.

## 2. 화면 구성과 우선순위

### 시각 디자인

- Mac 앱은 [iPad 앱 아이콘 원본](../ipad/PencilDisplay/Assets.xcassets/AppIcon.appiconset/AppIcon.png)을 공유한다. 원본이 바뀌면 저장소 루트에서 `swift scripts/build-macos-icon.swift`를 실행해 [Mac 아이콘](../assets/StrokeSpan.icns)을 갱신한다. 배포 작업이 이 파일을 앱 번들로 복사한다.
- 연결 창은 청록색과 파란색으로 선택 상태와 주요 버튼을 구분한다. 기기 그림 아래에 화면 선택과 화질 4단계를 크게 배치한다. 밝은 모드와 어두운 모드에 같은 정보 순서를 유지한다.
- USB 코드는 여섯 칸으로 보이지만 하나의 입력란으로 처리한다. Wi-Fi 승인은 읽기 전용 코드와 남은 시간을 표시한다. 상단의 권한 및 진단 버튼은 연결 화면을 벗어나지 않고 사용할 수 있다.

### 창 구성

**권장 구성은 기본 창 A와 메뉴 막대 C의 조합이다.** 기본 창에서는 iPad를 연결하기 전에 항상 공유 대상을 볼 수 있다. 자주 쓰는 사용자는 그림 작업 중에도 메뉴 막대에서 현재 화면을 확인하고 중지할 수 있다. 첫 실행에 권한이 빠져 있을 때만 B의 순서형 안내를 쓴다. 아래는 제안이며 사용자 평가 전이다.

| 시안 | 첫 화면에서 바로 할 일 | 검토할 점 |
|---|---|---|
| A · 연결 창 | 왼쪽에서 공유 화면과 화질을 정하고 오른쪽에서 USB, 계정 Wi-Fi, 수동 LAN 중 하나를 선택해 연결 | 설정을 바꾸며 반복 연결할 때 클릭 수, 현재 공유 대상 식별 |
| B · 단계별 안내 | 권한 → 화면과 화질 → 연결 방법 → 연결 결과 순서로 진행 | 처음 쓰는 사람이 코드를 입력할 기기를 혼동하는지, 재방문 시 건너뛰기 |
| C · 메뉴 막대 | 저장된 대상과 권한 상태 확인, 빠른 연결 및 공유 중지 | 긴 설명과 계정 관리가 필요할 때 기본 창으로 전환, 창이 없어도 중지 가능 |

| 우선순위 | 화면 및 동작 | 성공 기준 |
|---|---|---|
| P0 · 첫 실행 | 화면 기록과 손쉬운 사용의 목적·상태를 따로 표시한다. 사용자가 누르면 해당 시스템 설정으로 안내한다. 앱 활성화 시 재검사하고 수동 새로고침도 제공한다. | 두 권한이 확인돼야 시작할 수 있다. 다시 실행이 필요하면 이유를 밝힌다. 권한을 얻어도 사용자가 시작하기 전에는 전송하지 않는다. |
| P0 · 공유 화면 | 주 화면 표시, 번호·논리 크기·배치로 구분한다. 실제 스크린샷 없이 화면 모양과 이름을 표시한다. 화질과 목표 FPS를 함께 보여준다. | 화면이 하나면 미리 선택한다. 여러 화면에서 이전 대상이 불명확하면 재선택한다. 대상이 사라지면 중지하고 다른 화면으로 자동 전환하지 않는다. |
| P0 · USB | 기기 검색·선택, 최초 6자리, 저장된 기기 재연결, 케이블 분리와 재시도 | 계정 없이 USB 연결부터 종료까지 가능하다. 연결 전에 USB로 LAN 리스너를 열지 않는다. |
| P0 · 계정 Wi-Fi | 로그인, 새 Mac 등록 또는 기존 장치 선택, 승인·코드 갱신, 저장된 Mac 시작, IP 자동/직접 입력, 재인증 | 센터 온라인, iPad 대기, 실제 연결을 구분한다. 인증이 취소되면 세션을 닫는다. |
| P0 · 세션과 메뉴 막대 | 연결 방식·화면·적용 화질·경과 시간, 창 열기, 공유 중지, 종료. 창 닫기는 메뉴 막대 유지가 기본이다. | 닫기와 종료의 차이를 첫 사용 시 알린다. ⌘Q는 세션 정리 후 종료한다. 종료 후 같은 포트에서 즉시 재시작된다. |
| P0 · 진단 | 권한별 상태, 선택 화면, 연결 단계, 최근 오류와 복구 버튼. 복사할 정보는 미리 보여준다. | 코드, 링크, 계정, 토큰, IP, 일련번호, 원본 오류 문자열이 복사본에 없다. |
| P1 · 고급 연결 | 수동 LAN 링크 생성·명시적 복사·폐기, 저장된 USB 등록 개별 해제, 가입 안내와 계정 전환 | 재시작 후 이전 링크는 쓸 수 없다. 등록 해제와 공유 중지는 별개다. |
| P1 · 작업 최적화 | 이미 등록한 대상 빠른 시작, 연결 전환 확인, 실제 코덱과 전송률, 밝은/어두운 모드 세부 조정 | 측정값과 목표값을 구분한다. 정지 화면은 낮은 FPS만으로 오류 처리하지 않는다. |
| 별도 과제 | 시스템 소리, iPad 마이크 입력 장치, 네이티브 펜, 가상 확장 화면, Intel 배포 | 각각 기술 검증과 지원 범위 결정 후 공개한다. |

### 연결 방식별 안내 문구와 복구

- **USB · iPad → Mac** — “iPad에서 Listen over USB를 누른 뒤 표시된 6자리를 이 Mac에 입력하세요.” 데이터 케이블, 잠금 해제와 컴퓨터 신뢰를 먼저 안내한다. 여러 대면 직접 선택한다. 장치명은 USB 응답에 없으므로 기기 번호와 식별자 끝 일부를 사용한다. 저장된 등록은 먼저 재개하고 `UnknownPairing`이면 새 코드를 받는다. 입력은 앞의 0을 보존하는 ASCII 숫자 6자리다. 코드는 iPad에서 3분간 유효하며 Mac에서 임의 카운트다운을 시작하지 않는다. [iPad 발급 코드](../ipad/PencilDisplay/USBPairingProtocol.swift)
- **계정 Wi-Fi · Mac → iPad** — “같은 계정으로 iPad에 로그인하고 Approve & Connect에 아래 코드를 입력하세요.” [로그인](../src/registration.rs) 후 새로 등록하거나 기존 PC를 명시적으로 선택한다. 기존 장치 인계 전 영향을 확인한다. 최초 만료는 현 런타임의 300초, 갱신은 센터의 유효 시간으로 계산한다. 만료·빈 코드에는 갱신 버튼을 제공한다. 승인 후에는 iPad에서 등록된 Mac을 선택한다. 이미 승인되었으면 코드 화면을 건너뛴다.
- **수동 LAN · Mac → iPad** — “같은 네트워크에서 Manual LAN에 링크 전체를 붙여넣으세요.” 기본 포트 45902. `#` 뒤까지 포함한 링크는 실행 중 재사용할 수 있어 기본 마스킹한다. 자동 복사와 기록 저장을 하지 않는다. 연결을 끊고 대기 상태로 돌아가도 링크는 유효하다. ‘호스트 중지’로 리스너를 닫아야 폐기된다.

| 예외 | 화면에서 제시할 행동 | 지켜야 할 동작 |
|---|---|---|
| USB 서비스 없음 / 기기 없음 / 리스너 닫힘 | 각각 서비스 확인 / 신뢰·케이블 확인 / Listen over USB 실행 | 빈 목록과 서비스 장애를 구분한다. 스캔 중 중복 요청을 막는다. |
| 코드 오류 / 만료 / 잠금 / iPad 저장 실패 | 다시 입력 / iPad에서 재발급 / 잠금 해제 대기 / iPad 저장 상태 확인 | [UsbAuthFailure](../src/usb_auth.rs)를 분기한다. 무한 재시도와 임의 등록 삭제를 금지한다. |
| IP 탐지 실패 / 포트 사용 중 | 사설 IPv4 직접 입력 / 다른 포트 선택 | 자동 모드만 5초 주기로 주소를 재확인한다. 고정 IP는 유지하고 주소 변경 중 중복 시작을 막는다. |
| 센터 일시 장애 / 인증 철회 | 재시도 중 표시 / 다시 로그인 | 네트워크 오류에서 기존 직접 연결을 보존한다. 401·403은 전송을 중지한다. |
| Keychain 거부 / 파일 손상 | 잠금 해제 또는 접근 허용 후 다시 읽기 | 기존 파일을 덮어쓰지 않는다. 저장에 실패한 설정은 적용 완료로 표시하지 않는다. |
| 권한 취소 / 화면 분리 / 잠자기 | 중지 원인과 재검사 표시, 복귀 후 사용자 확인 | 입력 접촉을 해제하고 캡처를 종료한다. 다른 화면으로 전송을 재개하지 않는다. |

## 3. 구현 구조 제안

**Apple Silicon, macOS 13 이상을 첫 검증 대상으로 제안한다.** 최소 버전은 기존 사용자의 OS와 패키지 검증 결과를 보고 확정한다. SwiftUI로 기본 창과 메뉴 막대를 구성하고 AppKit으로 앱 재활성화와 종료 처리를 보완한다. Rust를 정적 라이브러리로 링크해 UI와 캡처·입력이 한 앱 프로세스에서 동작하게 한다. 권한 요청 주체와 실제 캡처 주체를 일치시키는 것이 첫 기술 검증의 목적이다.

| 후보 | 장점 | 비용과 선택 이유 |
|---|---|---|
| SwiftUI + Rust 정적 라이브러리 **권장** | macOS 창, 메뉴 막대, 접근성, 기존 iPad Swift 경험 활용. 영상 버퍼가 UI 경계를 넘지 않는다. | C 인터페이스와 빌드 단계가 추가된다. 작은 시제품으로 링크, 권한 귀속, 종료부터 확인한다. |
| Rust eframe 공용화 | 한 언어로 런타임 호출, Windows 화면 일부 재사용 | Windows 전용 트레이와 작업자 코드를 먼저 분리해야 한다. Mac 앱 수명 주기와 권한 창 연동이 여전히 필요하다. 초기 링크 검증이 실패할 때 재평가한다. |
| 기존 CLI를 자식 프로세스로 실행 | 도움말과 단발성 명령을 재사용하기 쉽다. | 숨김 입력, 로그 문구, 종료와 권한 귀속에 의존한다. CLI 문자열 파싱을 앱의 상태 계약으로 사용하지 않는다. |

### 코드 변경 단위

1. **공통 엔진** — `src/host.rs`의 DesktopBackend, DesktopCapture, DesktopPen을 예컨대 `src/desktop/backend.rs`로 이동한다. `src/main.rs`, `src/gui.rs`는 기존 동작을 유지한다. Profile → backend 변환은 공통으로 두고 Mac용 오디오와 layered 옵션은 끈다. 플랫폼별 컴파일 가드를 유지한다.
2. **제어 계층** — 새 `src/host_controller.rs`가 Tokio 작업 하나에서 명령을 직렬로 취급한다. `Idle | Starting | Usb | Account | Manual | Stopping` 중 하나만 소유하고 GUI에 읽기 전용 스냅샷을 보낸다. 기존 Windows 작업자 전면 교체는 범위 밖이다.
3. **Mac 브리지** — 새 `macos/Bridge`의 작은 Rust staticlib가 호스트 라이브러리에 의존한다. C 헤더에 create, send, next_event, free_buffer, shutdown, destroy를 정의한다. 요청은 호출 중 복사하고 응답은 길이와 소유자를 명시한다. 해제는 생성한 쪽에서 한 번만 한다. panic은 경계에서 오류로 변환한다. macOS 최종 링크에 [build.rs](../build.rs)의 시스템 프레임워크와 ScreenCaptureKit을 포함해 네이티브 심벌을 확인한다.
4. **Mac UI** — 새 `macos/StrokeSpan`의 App, HostStore, ConnectionView, PermissionsView, DisplaySettings, MenuBar, Diagnostics. HostStore는 메인 스레드에서 화면 상태만 바꾼다. 브리지 이벤트 대기, Keychain, 기기 검색, 캡처는 백그라운드에서 한다. 코드와 암호는 제출·취소 즉시 화면에서 지운다.
5. **패키지** — `.github/workflows/ci.yml`에 Swift 빌드와 제어 계층 테스트를 추가한다. `.github/workflows/release.yml`의 Terminal 실행기를 GUI로 교체하고 `Contents/MacOS/pencil-display`는 유지한다. 기존 인자 호출도 CLI로 전달한다. 번들 ID `online.pyochang.strokespan.macos`, 아이콘 파일명과 DMG 이름은 유지한다. 버전은 Cargo에서 읽는다. 서명 방식 변경에 따른 권한 재요청과 Keychain 접근을 새 설치와 업그레이드에서 모두 검증한다.

### 화면과 엔진의 계약

| 명령 또는 이벤트 | 구현 경로 | 처리 원칙 |
|---|---|---|
| Inspect, ListDisplays, ProbeUsb | desktop 권한 검사·monitors, usb::probe_devices | 읽기만 한다. 일련번호는 Rust에 보관하고 화면에 임시 선택 ID만 전달한다. |
| StartUsb, PairUsb | RunningUsbSession::start_resume_v2 / start_pair_v2 / wait_or_stop | 후보와 인증을 분리한다. 취소 시 아직 진행 중인 페어링과 이미 시작된 세션을 각각 정리한다. |
| Login, Register, StartSaved, Renew | login_and_list_devices, RunningHost::register_and_start / start_saved / approval_renewer | 임시 토큰은 Rust가 소유한다. 장치 선택 취소, 등록 전 바인드 실패 등 조기 반환 경로도 로그아웃 처리한다. |
| StartManual, RevealLink | BoundSessionServer::bind_with_tls / pairing_link / connected_rx | 링크는 명시적 요청에만 응답한다. 일반 상태와 로그에서 제외한다. |
| Snapshot, Failure, Stopped | HostSnapshot, UsbPhase, 세션 종료 결과 | 요청 ID와 세션 세대 번호로 지연된 이벤트를 무시한다. 오류는 분류 코드로 매핑한다. |
| Stop, Quit | RunningHost::stop, USB 취소 후 join, 수동 서버 handle과 control 정리 | 시작 중에도 취소를 수락한다. 중지 완료 전 새 시작은 차단한다. 앱 종료 시 이벤트 수신 종료 후 핸들을 해제한다. |

`HostSnapshot`은 계정 호스트 상태를 담는다. USB와 수동 LAN 상태, 권한, 화면 목록, 적용 설정, UI에 표시할 실패 원인을 합친 별도 표현이 필요하다. 기존 `HostPhase::PendingApproval`의 코드는 일반 진단 스냅샷에서 제거한다. 메뉴 막대와 창은 같은 상태를 읽고, 영상·입력 패킷은 기존 Rust 경로만 거친다.

```mermaid
stateDiagram-v2
    [*] --> Idle
    Idle --> PermissionRequired: 권한 부족
    PermissionRequired --> Idle: 재검사 통과
    Idle --> Starting: 대상 확인 후 시작
    Starting --> Pairing: USB 신규 등록
    Starting --> Approving: Wi-Fi 신규 승인
    Starting --> Waiting: 계정 재개 또는 수동 LAN
    Starting --> Connected: USB 재개
    Pairing --> Connected: 상호 인증 완료
    Approving --> Waiting: 승인됨
    Approving --> Connected: iPad 즉시 연결
    Waiting --> Connected: 세션 수립
    Connected --> Waiting: 무선 피어 이탈
    Connected --> Stopping: 중지 또는 USB 분리
    Starting --> Stopping: 취소 또는 실패
    Pairing --> Stopping: 취소
    Approving --> Stopping: 취소
    Waiting --> Stopping: 호스트 중지
    Stopping --> Idle: 리소스 해제 완료
```

재시도 및 재인증 표시는 [HostPhase](../src/profile.rs)를 따른다. 어느 단계에서든 권한 철회·화면 상실·종료 명령이 오면 정리를 우선한다. 사용자가 중지하면 자동 재연결을 억제한다. 무선 기기 이탈로 리스너가 남은 상태와 완전히 중지된 상태에 다른 문구를 쓴다.

### 설정과 저장 정책

| [프리셋](../src/profile.rs) | 긴 변 상한 | 목표 FPS | 하드웨어 목표 비트율 | JPEG 품질 |
|---|---:|---:|---:|---:|
| 빠름 | 1280 px | 60 | 6 Mbps | 65 |
| 보통 | 1600 px | 60 | 12 Mbps | 78 |
| 좋음 | 1920 px | 60 | 20 Mbps | 86 |
| 고화질 | 2560 px | 60 | 35 Mbps | 92 |

- 신규 GUI 프로필은 보통을 명시적으로 적용한다. 현재 Profile 기본 JPEG는 75, 보통을 적용하면 78, CLI 기본 FPS는 24다. 기존 프로필은 수치를 그대로 불러오며 프리셋을 다시 누른 경우에만 덮어쓴다. 고급 설정 범위는 24–60 FPS, 640–2560 px, JPEG 40–95다. 화질 변경은 중지 후 다음 시작에 적용한다.
- 화면 목록은 0부터 저장하고 사용자에게는 1부터 보여준다. 좌표와 크기는 논리 단위이며 Retina의 인코딩 크기와 구분한다. [네이티브 캡처](../src/video/macos_vt.m)가 원점으로 화면을 찾는 부분을 점검한다. 같은 원점, 미러링, 외부 화면 교체에서 잘못된 화면으로 연결되지 않도록 디스플레이 ID를 캡처까지 전달하고 재확인한다.
- [identity::default_dir](../src/identity.rs)의 `$XDG_DATA_HOME/strokespan` 또는 `~/.local/share/strokespan`을 유지한다. `profile.json`은 비밀이 없는 설정만 보관한다. `identity.bin`과 [usb-pairings.bin](../src/usb_pairing_store.rs)은 기존 Keychain 키와 암호화 경로를 사용한다. CLI의 별도 데이터 디렉터리를 자동으로 가져오지 않는다. 작업 트리 아래에 사용자 정보를 쓰지 않는다.
- 센터 기본 주소는 `https://strokespan.pyochang.online`이다. GUI에서는 CLI와 동일하게 HTTPS origin만 허용한다. Profile 검증만 호출하면 HTTP도 허용되므로 별도 확인한다. IP는 기존 검사기를 사용하고 loopback은 이 Mac 전용임을 표시한다. 실제 IP와 포트는 설정 화면에서만 확인한다.

## 4. 작업 순서와 인수 기준

단일 개발자 기준의 초안이다. 기존 엔진 변경 범위와 서명 검증 결과에 따라 조정한다. 기간에는 배포 심사나 외부 장비 대기 시간을 포함하지 않았다.

| 단계 | 작업 | 완료를 판단할 증거 | 예상 |
|---|---|---|---|
| M0 · 기술 검증 | SwiftUI 창, Rust 정적 링크, 실제 번들에서 권한 검사와 화면 목록, 메뉴 종료 | Finder 무인자 실행 시 Terminal 0개, CLI 도움말 유지, 권한을 준 앱에서 캡처 1장 확인 | 1–2일 |
| M1 · 공통 제어 | backend 분리, 단일 세션 제어기, 명령·이벤트 수명, 가짜 backend 테스트 | 중복 시작, 준비 중 취소, 늦은 이벤트, 반복 시작·중지 검증과 3개 OS 회귀 통과 | 2–3일 |
| M2 · USB 실사용 | 권한 안내, 디스플레이·프리셋, USB V2 등록·재개, 중지, 메뉴 막대 | 로그인 없이 실제 iPad에 첫 화면 표시, 드래그 중 분리해도 눌림 해제, 앱 재시작 뒤 코드 없이 재개 | 2–3일 |
| M3 · 계정 Wi-Fi | 로그인, 명시적 장치 선택, 코드 만료·갱신, 자동 IP, 재시도와 인증 철회 | 처음 승인·기존 장치·일시 오프라인·실제 철회 시나리오 통과. USB와 동시 실행 0건 | 2–3일 |
| M4 · 공개 베타 준비 | 오류 복구, 진단, 접근성, DMG·CI, 설치 및 업그레이드 문서 | 아래 필수 검증 완료, 동일 커밋 릴리스 패키지 검증과 롤백 연습 | 2–3일 |
| M5 · 후속 | 수동 LAN, 개별 등록 해제, 측정값과 빠른 전환 | 링크 폐기, 계정과 수동 모드 격리, 전환 취소 시 기존 세션 유지 | 2–4일 |

**첫 USB 확인까지 5–8일, 공개 베타 준비까지 누적 9–14일**로 추정한다. M0에서 권한을 부여한 앱으로 실제 화면이 잡히지 않으면 패키징과 링크 방식을 먼저 재검토한다. M2에서 USB와 입력을 확인하기 전에는 계정 기능을 병행 확장하지 않는다.

### 필수 검증 목록

- [ ] **회귀** — [CI](../.github/workflows/ci.yml)의 fmt, clippy, workspace 테스트와 iPad Swift 검사, Rust↔Swift USB 상호 운용 검사를 실행한다. [host_runtime](../tests/host_runtime.rs), [usb_runtime](../tests/usb_runtime.rs), [profile](../tests/profile.rs), [session](../tests/session.rs), [video](../tests/video.rs)에 GUI용 제어기 테스트를 추가한다. Keychain 검사는 격리된 CI에서 한다.
- [ ] **권한과 화면** — 권한 4개 조합, 거부 후 재시작, Retina와 외부 화면의 음수 좌표·재배치·분리, 잠자기 복귀를 확인한다. 선택하지 않은 화면 전송은 0건이어야 한다.
- [ ] **USB** — 기기 0·1·2대, 앞자리 0, 잘못된 코드와 만료, iPad 등록 삭제, 연결 중 케이블 분리, 연결·중지 10회 뒤 입력과 자원 해제를 확인한다.
- [ ] **Wi-Fi** — 신규 등록, 기존 장치 인계 취소, 승인 갱신, 고정·자동 IP 전환, 포트 충돌, 센터 장애와 인증 철회, 재시작 후 기존 등록 복원을 검증한다.
- [ ] **영상과 입력** — 동일 Mac·iPad·화면·설정에서 CLI와 GUI를 각각 비교한다. H.264, HEVC 단독 협상, `STROKESPAN_DISABLE_HW_VIDEO=1`의 JPEG 복귀를 확인한다. 30분 움직이는 화면에서 첫 프레임 시간, FPS, 입력 지연, CPU·메모리, 끊김을 기록한다. 정지 화면은 따로 측정한다.
- [ ] **앱 사용성** — 밝은/어두운 모드, 긴 장치명, 키보드만으로 시작·취소·종료, VoiceOver로 상태와 코드 방향 구분, 중복 실행, 창 닫기와 메뉴 막대 복원, 진단 사본의 비밀값 누락을 확인한다.
- [ ] **패키지** — [verify-release.py](../scripts/verify-release.py)는 현재 DMG 크기만 확인한다. macOS 작업에서 DMG를 마운트해 앱 서명, 버전, GUI 실행 파일, CLI 실행 파일을 추가 검증한다. 0.4.0에서 업그레이드 후 기존 등록을 확인한다. 실패 시 기존 CLI 번들로 돌아갈 수 있도록 저장 형식 변경을 피한다. [배포 정책](RELEASE-POLICY.md)에 따라 develop 베타 검증 후 main으로 통합한다.
