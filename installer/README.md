# StrokeSpan Driver Lab (Windows 11 x64)

이 패키지는 스냅샷으로 복구할 수 있고 테스트 서명 장치를 허용하도록 미리 준비된 격리 VM용이다. MSI가 부팅 정책이나 인증서 신뢰 저장소를 변경하지 않는다. 공개 릴리스로 배포하지 않는다.

- `drivers/build.ps1`은 VS 2022 개발자 셸, WDK VS 구성 요소, NuGet, Python 3, Git, PowerShell 7.4 이상을 사용한다. `drivers/packages.config`로 SDK/WDK를 고정한다. `drivers/display`와 `drivers/microphone`은 각각 동봉된 MS-PL의 Microsoft Windows-driver-samples `bc620750290b6bd463a8168ade5e54255ab9cac7`을 사용한다. 원본 스냅샷에서 빌드 시점에 프로젝트를 생성하므로 빌드 진입점은 단일 `.sln` 대신 `drivers/build.ps1 -Stage <새 디렉터리>`이다.
- 수동 Windows driver lab 워크플로는 위 단계를 실행하고 동일 커밋의 `pencil-display.exe`를 포함한다. 일회용 테스트 키로 드라이버, 카탈로그 및 MSI를 서명한다. 인증서 유효기간은 14일, 작업 산출물은 7일이다. 개인 키는 보관하지 않는다. 작업 SHA와 MSI 서명자 지문을 제공된 공개 인증서와 대조한다.
- 설치 전 기존 `StrokeSpanBroker` 서비스, 동일 이름 설치 폴더, 장치·드라이버 저장소 기준 목록을 확인한다. 별도 설치와 충돌하면 중단한다. VM에는 이 패키지의 인증서가 사전에 신뢰되어 있어야 한다.

기본 설치는 호스트만 설치한다. 원하는 기능만 `ADDLOCAL`에 지정한다. 아래 예시는 세 장치를 모두 선택한다.

```powershell
msiexec /i StrokeSpan-Test.msi ADDLOCAL=Core,Display,Mic,Pen /l*v install.log
& "$env:ProgramFiles\StrokeSpan Driver Lab\pencil-display.exe"
```

- `Display`: 설치한 호스트가 로컬 IPC 연결을 유지하는 동안에만 IDD를 만든다. Windows 화면 설정에서 **확장**을 선택한 뒤 앱에서 해당 모니터를 선택한다. 이전 디스플레이 구성을 기록한다.
- `Mic`: 브로커 실행 중에만 장치를 유지한다. Windows 녹음 입력으로 StrokeSpan Microphone을 고른다. iPad에서 PC별 허용 후 연결마다 다시 켠다. 중단·철회·재연결 뒤 무음을 검사한다.
- `Pen`: 브로커 실행 중에만 장치를 유지한다. Windows에서 태블릿 대상 화면을 선택하고 iPad의 Pen 모드에서 좌표·호버·지우개를 확인한다. Smart/마우스는 기존 경로를 쓴다.

```powershell
msiexec /x StrokeSpan-Test.msi /l*v uninstall.log
```

서비스 종료 시 소유한 소프트웨어 장치 핸들이 닫힌다. Windows가 저장소에 스테이징한 드라이버 패키지는 남을 수 있다. 동일 하드웨어 ID나 공급자 이름으로 패키지를 일괄 삭제하지 않는다. 설치 실패 주입, 재부팅, 제거 전후 비교는 [시험표](../docs/testing/streaming-v05.md)에 기록하고 VM 스냅샷을 복원한다.
