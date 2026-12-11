# 설치 및 빠른 시작 (Quick Start & Installation)

## 1. 다운로드
- **다운로드 센터:** <https://strokespan.pyochang.online/>
- **GitHub Releases:** <https://github.com/organic4597/strokespan/releases>

| 플랫폼 | 파일명 | 설치 방법 |
| --- | --- | --- |
| **iPadOS 16.0+** | `StrokeSpan-iPad.ipa` | TrollStore 2.1+에서 열기 (`TrollStore로 바로 열기` 버튼 지원) |
| **Windows 10/11 x64** | `strokespan-windows-x64.zip` | 압축 해제 후 `pencil-display.exe` **더블클릭** (명령어 불필요) |
| **macOS (Apple Silicon)** | `strokespan-macos-arm64.tar.gz` | 압축 해제 후 터미널 실행 (`v0.4.0`에서 `.app` 메뉴바 지원 예정) |
| **macOS (Intel)** | `strokespan-macos-x64.tar.gz` | 압축 해제 후 터미널 실행 |

---

## 2. Windows GUI 최초 연결 (1회 승인 후 영구 재접속)
1. `pencil-display.exe`를 더블클릭해 실행합니다.
2. 로그인 화면에서 **센터 주소**(`https://strokespan.pyochang.online`), **계정**, **비밀번호**, **PC 이름**을 입력하고 로그인합니다.
3. 기존에 등록했던 구버전 기기가 있으면 **이어받기**를 고르거나 **새 PC로 등록**을 선택합니다.
4. 화면에 표시된 **6자리 승인 코드**를 iPad 앱 하단 **Approve a new PC**에 입력하고 **Approve & Connect**를 탭합니다.
5. 이후부터는 PC를 재부팅하거나 내부 IP가 바뀌어도 코드 입력 없이 iPad의 **PC 카드 탭 한 번**으로 연결됩니다.
6. 창을 닫으면 **우측 하단 시스템 트레이**에 상주하며, `PC 및 화면 설정`에서 언제든 **PC 이름·모니터·FPS·해상도·JPEG 품질**을 변경할 수 있습니다.

---

## 3. 문제 해결 (Troubleshooting)
- **클릭이 안 될 때:** iPad 상단 바에서 입력 모드를 `Pen`(필기 전용, 손바닥 무시)에서 `Tap`(손가락 클릭 허용)으로 전환하세요.
- **관리자 권한 창 위에서 입력이 안 될 때:** Windows 보안 정책(UIPI)상 일반 권한 프로세스의 입력은 관리자 권한 창에 전달되지 않습니다(추후 선택형 헬퍼 지원 예정).
- **macOS 검은 화면 / 입력 무반응:** `시스템 설정 → 개인정보 보호 및 보안`에서 **화면 기록(Screen Recording)**과 **손쉬운 사용(Accessibility)** 권한을 허용해야 합니다.
