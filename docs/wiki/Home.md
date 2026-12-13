# StrokeSpan 사용 가이드

[설치 및 연결](Quick-Start-and-Installation.md) · [전송 구조](Architecture-and-Protocol.md) · [로드맵](Roadmap-and-AI-Canvas-Vision.md) · [운영과 배포](Server-Operations-and-Release-Policy.md)

처음 사용하는 경우 [다운로드 센터](https://strokespan.pyochang.online/) 또는 [GitHub Releases](https://github.com/organic4597/strokespan/releases)에서 같은 버전의 PC 호스트와 iPad 앱을 받으세요. 이 가이드는 **`v0.4.0` (`iPad 0.4.0 (20)`)** 기준입니다.

- 케이블이 있으면 **USB**: iPad에 나온 여섯 자리를 PC에 입력합니다.
- 같은 네트워크에서 계정을 쓰면 **Wi-Fi**: PC에 나온 여섯 자리를 iPad에 입력합니다.
- 계정 없이 **Manual LAN**을 쓰면 PC가 출력한 링크 전체를 iPad에 붙여넣습니다.

## 영상·오디오·마이크

- **영상**: 지원 GPU에서는 하드웨어 H.264 / HEVC(`VID1`)로 저지연 스트리밍하며, 미지원 환경이나 오류 시 DXGI + 병렬 JPEG로 자동 복귀합니다.
- **PC → iPad 오디오**: 별도 드라이버 없이 Windows 시스템 소리를 iPad로 전달합니다.
- **iPad → PC 마이크 (선택)**: PC에 무료 VB-CABLE을 설치하면 별도 커널 드라이버 없이 iPad 마이크를 PC 입력 장치(`CABLE Output`)로 쓸 수 있습니다. 연결 후 iPad 앱 내부 **⚙️ → `iPad microphone` → `Send microphone audio to this PC`** 에서 켭니다.

## 입력과 주석

Apple Pencil로 Windows 그림 앱에 그릴 때는 Pen, 일반 마우스 드래그는 Mouse, 자동 선택은 Smart를 사용합니다. 두 손가락으로 스크롤하고 Apple Pencil 더블 탭으로 모드를 전환할 수 있습니다.

연필 아이콘으로 현재 화면을 고정하면 iPad에만 주석을 남길 수 있습니다. 도구 팔레트에서 펜·형광펜·올가미를 선택하고, 공유 버튼으로 화면과 필기를 합친 PNG를 저장합니다. 주석을 닫고 버리면 복원할 수 없습니다. PC에 직접 그리려면 주석을 닫으세요.
