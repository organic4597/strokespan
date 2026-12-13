# 설치와 연결 문제 해결

[다운로드 센터](https://strokespan.pyochang.online/) 또는 [릴리스](https://github.com/organic4597/strokespan/releases)에서 같은 태그의 파일을 받습니다. `SHA256SUMS.txt`에는 네 파일의 SHA-256이 포함됩니다.

- **Windows x64**: `strokespan-windows-x64.zip`을 풀고 `pencil-display.exe`를 실행합니다. 트레이에서 창을 다시 열 수 있습니다.
- **iPad**: TrollStore가 동작하는 iPadOS 16 이상에서 `StrokeSpan-iPad.ipa`를 엽니다. iPadOS 버전만으로 설치 호환성이 결정되지는 않습니다. 로컬 네트워크 접근을 허용합니다.
- **Apple Silicon**: `strokespan-macos-arm64.dmg`의 앱을 응용 프로그램으로 복사합니다. 시스템 설정의 개인정보 보호 및 보안에서 화면 기록과 손쉬운 사용 권한을 확인합니다. 정식 공증 앱이 아닌 베타 빌드입니다.

## USB

1. 데이터 케이블로 연결하고 iPad를 잠금 해제합니다. 신뢰 요청을 수락합니다. Windows에서는 Apple Devices에서 기기가 보이는지 확인합니다.
2. iPad에서 **Listen over USB**를 선택합니다. Windows 호스트 USB 탭에서 해당 iPad를 선택하고 여섯 자리를 입력합니다. 코드는 3분간 유효하며 맨 앞의 0도 포함합니다.
3. 재연결 때는 저장된 페어링을 사용합니다. iPad에서 등록을 삭제했다면 새 코드를 발급합니다.

macOS 터미널 예시:

```sh
HOST=/Applications/StrokeSpan.app/Contents/MacOS/pencil-display
"$HOST" --list-monitors
"$HOST" --usb
```

Windows CLI에서는 `pencil-display.exe --usb`를 사용합니다. 기기가 여러 대면 `--usb-device <serial>`로 지정합니다.

## Wi-Fi

1. Windows에서 센터 계정으로 로그인하고 PC 이름과 모니터를 선택합니다. 이전 등록을 이어받을 때는 대상 PC가 맞는지 확인합니다.
2. iPad에서 같은 계정으로 로그인하고 **Approve & Connect**에 PC의 승인 코드를 입력합니다. 다음에는 등록된 PC 카드를 선택합니다.
3. 수동 연결은 CLI에서 `--listen <PC의 LAN IPv4>:45902`를 사용합니다. 링크의 `#` 뒤까지 복사하세요. 호스트를 재시작하면 새 링크가 필요합니다. 수동 링크는 계정의 장치 삭제와 별개입니다.

## 증상별 확인

| 증상 | 확인할 항목 |
|---|---|
| 온라인인데 접속 실패 | 온라인은 최근 센터 통신을 뜻합니다. 같은 LAN인지, 게스트 격리·방화벽·수동 IP가 맞는지 확인합니다. |
| USB 기기가 보이지 않음 | 허브 대신 본체 포트와 데이터 케이블을 사용합니다. Apple Devices 인식 후 iPad의 Listen 상태를 확인합니다. |
| PC 선택 후 재연결 실패 | Retry는 방금 선택한 대상을 사용합니다. 승인이 취소됐다면 PC에서 다시 승인합니다. |
| 필압이 적용되지 않음 | Windows에서 Pen 모드를 고정하고 그리기 앱의 Windows Ink 설정을 확인합니다. 관리자 권한 창은 일반 권한 호스트의 입력을 받지 않을 수 있습니다. |
| 화면이 멈춘 것처럼 보임 | 정지 화면에서는 중복 프레임을 보내지 않습니다. PC 창을 움직이고 JPEG 시간과 Wi-Fi RTT를 구분해 확인합니다. |
| Mac에서 암호화 파일 읽기 실패 | 로그인 Keychain의 잠금과 접근 허용 여부를 확인합니다. 기존 파일을 먼저 지우지 마세요. |
