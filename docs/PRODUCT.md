# Product

<!-- impeccable:product-schema 1 -->

## Platform

adaptive

iPadOS 앱과 Windows/macOS 데스크톱 프로그램이 한 쌍으로 동작한다. 두 표면의 디자인 언어는 각 OS의 관습을 따르되, 상태 표시와 모드 개념은 공유한다.

## Users

Windows PC에서 그림을 그리는 사람이 iPad와 Apple Pencil로 그 PC 화면을 직접 조작한다. 현재 확인된 사용자는 개발자 본인 1명이며, 실사용 환경은 Windows 11 데스크톱(모니터 3대)과 iPadOS 16.5(빌드 20F66) iPad다. 사용 장면은 책상에 앉아 PC 모니터와 iPad를 나란히 두고 펜으로 그리는 상황이다.

## Product Purpose

Windows 그림 프로그램의 화면을 iPad에 띄우고, Apple Pencil의 필압과 기울기를 Windows 입력으로 전달한다. 별도 Mac이나 유료 원격 필기 솔루션 없이, iPad를 Windows용 액정 타블렛처럼 쓰게 하는 것이 목적이다. 성공은 "Photoshop이나 Krita에서 필압이 살아 있는 선이 그어진다"로 판정한다.

## Positioning

Apple 생태계 없이 Windows와 iPad를 조합해 필압·기울기 입력을 Windows 앱에 직접 전달한다. 일반 원격 데스크톱은 마우스 입력만 전달하므로 필압이 사라지고, 상용 필기 솔루션은 별도 드라이버와 라이선스가 필요하다. 이 제품은 자체 WSS 프로토콜과 `InjectSyntheticPointerInput`으로 그 간극을 메운다.

## Operating Context

- Windows 11 x64, 모니터 3대(주 2560×1440, 보조 1920×1080 음수 좌표, 보조 2560×1440). PC는 유선 이더넷 192.168.1.18, iPad는 같은 서브넷의 Wi-Fi.
- iPad는 TrollStore로 ad-hoc 서명 `.ipa`를 설치해 쓴다. Apple 개발자 계정, 프로비저닝 프로파일, AltStore는 사용하지 않는다.
- iPadOS 업데이트는 금지 사항이다. TrollStore 2.1.1 지원 범위가 16.6.1에서 끝나므로 16.7 이상으로 올라가면 앱을 설치할 수 없다.
- 빌드는 Windows에서 이뤄진다. Xcode 없이 WindowsIPABuilder로 크로스 컴파일한다.

## Capabilities and Constraints

확인된 기능:

- Wi-Fi 연결(WSS + TLS 인증서 핀닝 + Bearer 토큰), 한 번에 한 클라이언트
- 기존 모니터 화면을 GDI로 캡처해 JPEG로 전송, 픽셀이 바뀔 때만 전송
- Apple Pencil 위치·필압·기울기 전달, Windows에 `InjectSyntheticPointerInput`으로 주입
- 손바닥 거부(펜 타입 터치만 처리)
- 좌·우 마우스 클릭 주입(`SendInput`, 가상 데스크톱 절대 좌표)
- 다중 모니터 선택, PC 이름, FPS·해상도·품질을 Windows 네이티브 GUI(시스템 트레이 상주) 및 실행 인자로 지정
- DPAPI 영속 기기 신원 및 iPad 단일 Keychain 세션(최초 1회 6자리 코드 승인 후 무코드 원탭 재접속)

제약:

- 화면 확장(가상 모니터)은 없다. 기존 모니터 복제만 가능하다.
- Apple USB 터널을 쓰는 유선 모드는 구현했지만 iPadOS 16.5 실기기 검증 전이다. 기본 경로는 여전히 LAN이다.
- 계정 로그인은 선택이다. 로그인 센터는 인증과 일회용 티켓 발급만 하고 화면·펜 데이터는 중계하지 않는다.
- 펜 주입은 `WM_POINTER`를 처리하는 앱에만 도달하며, 관리자 권한 앱에는 UIPI 때문에 전달되지 않는다.
- Windows와 iPad는 영속 신원·세션 복원을 지원한다(`v0.2.0-beta.3`). macOS Keychain 영속화 및 메뉴바 GUI는 `v0.4.0`에서 포팅한다.
- iPad 앱이 백그라운드로 가면 연결이 끊긴다.

미확정:

- 실제 Apple Pencil의 필압이 드로잉 앱에서 의도한 곡선으로 반영되는지의 정도
- iPad 모델과 Apple Pencil 세대(더블탭 지원 여부)

## Brand Commitments

제품 이름은 StrokeSpan(스트로크스팬)이다. 펜의 획(stroke)이 기기 사이를 건넌다는 뜻이다. 기능 비교 기준은 Windows용 EasyCanvas2025다.

## Evidence on Hand

- 자동 테스트 20개: 프로토콜 4, WSS 세션 6, GDI 캡처 1, 펜 주입 1, 펜 드래그 1, 모니터 캡처 1, 마우스 클릭 1, 인증 2, 로그인 센터 흐름 2, usbmux 프레이밍 1
- 실기기 확인: TrollStore 설치, 페어링, 화면 표시, 드래그 동작
- `pencil-display/ipad/build/PencilDisplay.ipa` (iPadOS 16.0 이상, ad-hoc 서명)
- EasyCanvas2025 설치 파일과 REA 역공학 자료. 다만 EasyCanvas의 UI를 그대로 복제하지는 않는다.

## Product Principles

1. 펜 지연과 필압 충실도가 모든 기능보다 우선한다. 어떤 UI도 입력 경로에 끼어들지 않는다.
2. iPad는 "화면 + 입력 장치"로 물러난다. 그리는 동안 UI는 보이지 않아야 한다.
3. 그리기와 클릭은 모드로 분리한다. 펜이 하는 일과 손가락이 하는 일이 섞이면 사고가 난다.
4. 연결 상태와 모드는 항상 한눈에 보여야 한다. 지금 무엇이 켜져 있는지 모르면 사용자는 펜을 의심한다.
5. 연결은 스스로 복구를 시도한다. 사용자가 링크를 다시 붙여넣는 일은 실패로 취급한다.

## 로그인 센터와 연결 정책

최종 지원 범위는 MacBook ↔ iPad와 Windows PC ↔ iPad에서 각각 유선 케이블과 무선 연결을 제공하는 것이다. 계정과 기기 등록은 운영 서버에서 처리한다. 로컬에서는 화면과 펜 입력을 두 기기가 직접 교환한다. 외부 릴레이는 원격 접속을 허용한 경우에만 쓴다. 구현 순서와 네 가지 실기기 조합의 검증 기준은 [연결·로그인 센터 구현 계획](connection-plan.md)에 둔다.

## 중장기 확장 비전 (Live Stroke Pad & AI Multimodal Canvas)

StrokeSpan의 궁극적인 목표는 책상에 고정된 드로잉 타블렛에 머무르지 않고, **AI 시대에 사람과 컴퓨터·AI가 시각적으로 소통하는 가장 직관적인 실시간 휴대용 진입점**이 되는 것이다.

1. **양방향 실시간 스트로크 미러링 (iPad ↔ PC Live Pad)**
   - 데스크톱 화면을 iPad로 복제하는 것을 넘어, iPad에서 실시간으로 필기·스케치·도식화하는 내용을 컴퓨터 화면에서도 즉시 볼 수 있는 실시간 트레이패드·미러 모드로 확장한다.
2. **휴대용 어디서나 보기 & 프리젠테이션 라이브 마킹**
   - 작업실·회의실·거실 어디서든 iPad를 들고 다니며 컴퓨터 화면을 확인하고, 발표나 리뷰 중 화면 위에 자유롭게 밑줄·화살표·하이라이트·판서를 얹을 수 있게 한다.
3. **AI 실시간 대화 연동 시각 마킹 인터페이스 (North Star)**
   - 사용자가 **AI와 실시간 음성·텍스트로 대화하면서**, 말로만 설명하기 어려운 화면 속 특정 요소나 코드·디자인·문서 영역을 Apple Pencil로 직접 동그라미 치거나 수정 방향을 그리고 강조·정의하여 전달한다.
   - 예: *"지금 펜으로 표시한 이 영역 레이아웃을 이렇게 고쳐줘"*, *"여기 강조한 두 모듈의 연결 구조를 다시 설계해 줘"*처럼 **음성 의도 + 실시간 펜 스트로크 마킹 + 화면 컨텍스트**를 하나로 묶어 AI에게 전달하는 차세대 인터랙션 도구를 지향한다.
