# StrokeSpan Wiki

<img src="https://raw.githubusercontent.com/organic4597/strokespan/main/assets/github-banner.jpg" alt="StrokeSpan Banner" width="100%">

**StrokeSpan**은 **iPad + Apple Pencil**과 **Windows / macOS 컴퓨터**를 Wi-Fi(LAN) 및 USB로 1:1 직결하는 초저지연 스트로크 미러링 도구이자, **AI 시대의 실시간 시각-음성 인터랙티브 캔버스**입니다.

---

## 주요 문서 안내

1. **[[Quick-Start-and-Installation|설치 및 빠른 시작 (Quick Start)]]**
   - 공식 다운로드 센터(`strokespan.pyochang.online`), Windows 네이티브 GUI 더블클릭 연결, iPad TrollStore 설치, macOS CLI 사용법
2. **[[Architecture-and-Protocol|3-티어 아키텍처 및 직접 스트리밍 프로토콜]]**
   - 미디어 서버 비경유 구조, Ed25519 일회용 연결 티켓, DPAPI/Keychain 영속 신원, 240Hz 백프레셔 펜 안정화 설계
3. **[[Roadmap-and-AI-Canvas-Vision|개발 로드맵 & AI 멀티모달 캔버스 비전]]**
   - `v0.2.0` 정식 승격부터 USB 유선 GUI(`v0.3.0`), macOS 메뉴바 `.app`(`v0.4.0`), Dirty-Rect 저지연(`v0.5.0`), 그리고 **양방향 실시간 필기 패드 및 AI 대화 연동 화면 마킹(`v1.0+`)**까지의 로드맵
4. **[[Server-Operations-and-Release-Policy|운영 서버(`/home1/strokespan`) 및 브랜치·릴리스 정책]]**
   - `main`(정식) / `develop`(개발·베타) 2계층 브랜치 전략, 무재빌드 해시 검증 배포, WD NAS 백업 규약
