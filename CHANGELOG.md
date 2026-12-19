# 변경 기록

## v0.7.5 · iPad 0.7.5 (49) · 정식 릴리스 (암호화 UDP 안정화 및 카드 간격 UI/UX 개선)

- **실기기 UDP 검증 완료**: `v0.7.4-beta`에서 암호화 UDP(`SVU1`, `45903–45905/UDP`) 연결과 `loss% / ooo / drop = 0`을 확인해 정식 릴리스로 승격했습니다.
- **iPad 카드 UI/UX 개선 (`ipad/PencilDisplay/PencilDisplayApp.swift`)**: `LazyVGrid` 카드 간격을 `12pt → 20pt`, 섹션 간격을 `16pt → 22pt`로 넓히고, 썸네일 `.aspectRatio(16/10, contentMode: .fill)`가 열 경계를 넘어 옆 카드와 붙어 보이던 현상을 `.fit` + `.overlay` + `.clipped()`로 수정했습니다.
- **Windows 카드 UI/UX 개선 (`src/gui.rs`)**: 주요 카드 사이 여백을 `8/12px → 16px`, 상단 배너 하단 여백을 `8px → 14px`로 조정했습니다.
- **Phase 5 Step B 문서화 (`docs/phase5-fec-and-audio-plan.md`)**: 동적 XOR FEC 및 오디오/마이크(`MIC1`) UDP 통합은 실환경 유실/지연 관측 시 착수하도록 보류 기준과 설계 개요를 문서화했습니다.

## v0.7.4-beta · iPad 0.7.4 (48) · UDP 프로브 타임아웃 보완, 회전 반응 단축, 개발자 오버레이 개선

- **UDP 프로브 창 확장 (`src/video/udp_transport.rs`, `UDPVideoReceiver.swift`)**: PC의 `PROBE_TIMEOUT`을 `500ms → 3000ms`로 늘리고 iPad `UPRB` 프로브 재전송을 `0/0.1/0.25/0.6/1.2/2.0초`로 보완해 첫 연결 시 iOS `NWConnection` 초기화 지연으로 TCP 폴백되던 문제를 수정했습니다.
- **개발자 진단 오버레이 개선 (`PencilDisplayApp.swift`, `UDPVideoReceiver.swift`)**: `NO-OFFER` / `PROBING` / `UDP-FAIL` / `UDP:45903` 상태를 정확히 표시하고, TCP 폴백 중에도 실제 `liveFPS`/`rtt`/`decode` 수치를 보여주도록 수정했습니다.
- **회전 반응 속도 개선 (`DisplayConnection.swift`)**: iPad 회전 디바운스를 `350ms → 180ms`로 단축했습니다.

## v0.7.3-beta · iPad 0.7.3 (47) · Phase 5 Step A: 암호화 UDP 영상 채널 + 자동 TCP 폴백 + 개발자 진단 모드

- **PC (`src/video/udp_transport.rs`, `src/session.rs`)**:
  - 후보 포트 **`[45903, 45904, 45905]/UDP`** 순차 바인딩, `UOK1`(47B) 키 교환, `UPRB`/`UACT` 500ms 프로브 및 실패 시 무중단 TCP WebSocket 자동 폴백.
  - `ChaCha20-Poly1305` (`ring::aead`) + 방향별 Nonce 분리(`salt` / `salt ^ 0xFFFF_FFFF`) + 64패킷 Replay 윈도우 + `epoch` 분리 + MTU 1200B 단편화/페이싱 + `pkt_seq` Wrap 방어.
  - 베타 빌드 또는 `STROKESPAN_DEV=1` 시 세션 종료 로그에 `UdpDevStats` 요약 출력.
- **iPad (`ipad/PencilDisplay/UDPVideoReceiver.swift`, `DisplayConnection.swift`, `PencilDisplayApp.swift`)**:
  - `Network.framework` (`NWConnection(.udp)`) + `CryptoKit` (`ChaChaPoly`) 수신기, 4프레임 상한 재조립기, 25ms 마감 폐기, `video:udp:stats` 보고.
  - **개발자 진단 모드**: 설정 → 정보 → 버전 번호 **5회 연속 탭**으로 토글 가능(정식 빌드 기본 숨김). 하단 모서리에 실시간 `UDP/TCP-FB`, `epoch`, `fps`, `loss%`, `ooo`, `dup`, `drop`, `aead` 표시.
- **다음 단계 (`v0.7.4-beta`)**: 실측 `loss%`/`RTT` 로그를 확인한 뒤 같은 `SVU1` 헤더 위에 **동적 XOR FEC** 활성화 예정.

## v0.7.2 · iPad 0.7.2 (46) · Phase 1 성능 최적화 및 KO/EN 상태 레이블 마무리

- **하드웨어 인코더 상한 해제 (`src/video/native.rs`)**: `60fps` 상한을 `120fps`로 확장했습니다.
- **Windows MF 페이싱/Flush 최적화 (`src/video/windows_mf.cpp`)**:
  - 드리프트 없는 고정 프레임 그리드(`next += period`)로 변경하고, 1프레임 이상 밀린 경우에만 재정렬합니다.
  - 매 프레임 동기 `context->Flush()`를 기본 비활성화하고 `STROKESPAN_MF_FLUSH=1` 롤백 스위치를 추가했습니다(시작 로그 `flush=0/1`).
- **macOS VideoToolbox 버스트 제한 (`src/video/macos_vt.m`)**: `kVTCompressionPropertyKey_DataRateLimits`로 1초 피크 전송량을 목표 비트레이트의 125%(bytes/sec) 이내로 제한했습니다.
- **Windows GUI (`src/gui.rs`)**: 연결 상태 배지(`중지됨` / `준비 중` / `승인 대기` / `iPad 연결 대기` / `연결됨` / `오류` 등)의 `한국어 / English` 전환을 완료했습니다.

## v0.7.1 · iPad 0.7.1 (45) · iPad 썸네일 PC 카드, 접이식 아이콘 레일, 센터 디자인 통일

- **iPad (`ipad/PencilDisplay/PencilDisplayApp.swift`)**:
  - 최근 화면을 기기 로컬 캐시(`Caches/host-thumbs/<id>.jpg`, 긴 변 640px · JPEG 0.65)에 비동기로 저장해 `16:10` 썸네일 카드로 표시합니다(스트리밍 중 30초마다 + 연결 해제 시 저장).
  - 왼쪽 트레이(레일)를 **A안(`52pt` 아이콘 레일 ↔ `232pt` 확장 레일)**으로 접고 펼칠 수 있도록 `sidebar.left` 토글과 상태 저장(`@AppStorage("railCollapsed")`)을 추가했습니다.
  - PC 카드의 삭제 버튼을 `•••` 메뉴로 정리해 오터치 삭제를 방지했습니다.
- **인증 센터 웹 (`center/src/web_auth.rs`)**:
  - `DESIGN.md`의 중립 그라파이트 Light/Dark 토큰(`prefers-color-scheme: dark`)으로 통일했습니다.
  - 운영 서버 nginx에서 Authentik SSO를 `/admin` 및 `/v1/admin/*` 전용으로 제한하고, 일반 사용자 `/login`·`/signup`·`/account`·`/api/*`는 SSO에서 분리했습니다.

## v0.7.0 · iPad 0.7.0 (42) · iPad 2패널 스튜디오 셸 리디자인 및 전 플랫폼 레이아웃 재구성

- **iPad (`ipad/PencilDisplay/PencilDisplayApp.swift`)**:
  - 기존 단일 스크롤 마케팅 카드 스택(`largeTitle` + 설명 문구 + `USB/Wi-Fi/수동 LAN` 누적 스크롤)을 완전히 제거했습니다.
  - 가로 화면(`≥760pt`)에서는 좌측 고정 레일(`232pt`, `Wi-Fi` / `USB` / `Manual LAN` + 하단 `KO/EN`·설정) + 우측 단일 작업 공간 구조로 재구성했습니다.
  - 세로 화면에서는 상단 컴팩트 헤더 + 3탭 세그먼트 전환 구조로 분리했습니다.
  - `.thinMaterial` 배지를 제거하고 플랫 `StudioTheme` + `1px` hairline 보더 및 한국어/영어 라벨을 적용했습니다.
- **macOS (`macos/ConnectionView.swift`)**:
  - 과도하게 넓던 좌측 사이드바를 `438px → 300px`로 축소해 우측 작업 공간을 `138px` 확장하고 여백 리듬을 정리했습니다.
- **Windows (`src/gui.rs`)**:
  - `tr()` 헬퍼를 도입해 무선 연결 카드, IP/포트, 복사/방화벽 버튼, 배너 닫기 버튼까지 `한국어 / English` 전환 범위를 확대했습니다.

## v0.6.2 · iPad 0.6.2 (41) · 전 플랫폼 디자인 시스템 통일 및 한국어/영어 전환 추가

- `antislop-ui` · `design-system` 원칙에 따라 공통 토큰 문서(`DESIGN.md`)를 추가하고 Windows · macOS · iPad의 배경/카드/보더/포인트 컬러를 중립 그라파이트 플랫 테마로 통일했습니다.
- **macOS (`macos/ConnectionView.swift`, `macos/SettingsView.swift`)**: 청록/시안 `LinearGradient` 버튼 및 슬레이트 배경을 제거하고 flat `StudioTheme`와 `1px` hairline 보더로 교체했습니다.
- **iPad (`ipad/PencilDisplay/PencilDisplayApp.swift`)**: 카드의 과한 `.regularMaterial` 유리 효과와 큰 라운딩(`16/18pt`)을 제거하고 `10pt` flat surface + `1px` hairline 보더로 통일했습니다.
- **한국어 / 영어 전환**: Windows 상단 바, macOS 설정, iPad 설정에 `한국어 / English` 전환 옵션을 추가했습니다.

## v0.6.1 · iPad 0.6.1 (40) · 정식 릴리스 (UI/UX 개선 및 성능 최적화 통합)

- `v0.6.0-beta.7~9`의 인코더 버퍼 재사용, JPEG 제로카피, CBR/250ms VBV 버스트 제어, RTT 디바운싱 최적화를 정식 릴리스로 통합했습니다.
- **iPad UI/UX 개선**:
  - 상단 상태 캡슐과 접힌 플로팅 버튼에 실시간 연결 상태 표시 점(초록/주황/빨강)을 추가했습니다.
  - Decode/RTT 수치에 고정폭 숫자(`monospacedDigit`)를 적용해 숫자가 바뀔 때 툴바가 흔들리지 않습니다.
  - 드로잉 중 오터치로 세션이 바로 끊어지지 않도록 연결 해제 확인 팝업을 추가했습니다.
- **Windows GUI UI/UX 개선**:
  - 경고·상태 안내 배너에 닫기 버튼을 추가하고 상태 안내를 카드 형태로 정리했습니다.
  - 무선 연결 카드에 `방화벽 허용 복사` 버튼을 추가해 업데이트 후 접속 차단 시 관리자 PowerShell 명령을 한 번에 복사할 수 있습니다.

## v0.6.0-beta.9 · iPad 0.6.0 (39) · MF VBV 버퍼 단위 수정 및 테스트 정합성 보완

- Windows Media Foundation `CODECAPI_AVEncCommonBufferSize` 단위를 bits가 아닌 **bytes** 기준으로 수정했습니다 (`bitrate / 4` 2.0초 → `bitrate / 32` 250ms, 최소 64KB).
- 일부 MFT 드라이버가 `SetOutputType` 시 속도 제어 속성을 덮어쓰는 경우를 대비해 `MaxBitRate`와 `BufferSize`를 `SetOutputType` 이후에도 다시 적용합니다.
- `tests/video.rs`의 테스트 함수명을 실제 40% 하한에 맞게 수정(`congestion_reduces_bitrate_to_forty_percent`)하고, `find_start_code` 경계값 단위 테스트를 추가했습니다.

## v0.6.0-beta.8 · iPad 0.6.0 (38) · Wi-Fi RTT 급등 완화 및 CBR/VBV 버스트 제어

- Windows Media Foundation 인코더에 CBR 모드, 최대 비트레이트(`MaxBitRate`), 짧은 VBV 버퍼(`250ms`)를 설정해 5초 주기 IDR 키프레임·화면 급변 시 전송량 급증을 제한했습니다. 동적 비트레이트 조정 시에도 세 값을 함께 갱신합니다.
- 혼잡 시 비트레이트 하한을 기존 60%에서 40%로 현실화하고(`20Mbps→8Mbps`, `35Mbps→14Mbps`), 비트레이트 제어가 동작할 때는 프레임 간격 강제 지연을 절반으로 줄여 체감 부드러움을 개선했습니다.
- Wi-Fi RTT 기반 혼잡 제어에 연속 2회 확인(70~129ms)과 250ms 조정 쿨다운을 도입해 단일 패킷 지터나 같은 정체 구간의 중복 ACK가 화질을 급락시키지 않도록 했습니다.
- `Windows` 실기기에서 CBR 지원 여부 로그(`cbr=0/1`)와 RTT 스파이크 완화 폭을 확인해야 합니다.

## v0.6.0-beta.7 · iPad 0.6.0 (37) · 인코더·세션·센터 핫패스 최적화

- Windows Media Foundation 인코더가 출력 버퍼를 제공하는 모드가 아닐 때 매 프레임 `IMFSample`/`IMFMediaBuffer`를 새로 만들지 않고 재사용하도록 개선했습니다.
- Annex-B 스타트 코드(`00 00 01`) 탐색에 3바이트 건너뛰기 로직을 적용해 영상 패킷화 스캔 비용을 줄였습니다.
- 병렬 JPEG 인코딩 발행 시 매 프레임 전체 복사(`Bytes::copy_from_slice`)를 제거하고, `queue`/`recycle` 락 중첩을 해제하며, 활성 스트리밍 busy-wait 마진을 `1500µs`에서 `500µs`로 줄였습니다.
- 인증 서버의 Rate Limit 윈도우 정리를 O(1) 리셋으로 바꾸고 `logins(expires)` 인덱스를 추가해 만료 세션 정리 시 풀스캔을 방지합니다.
- Windows MSVC/실기기 빌드와 실사용 지연·CPU 개선 폭은 릴리스 CI 및 실기기에서 확인이 필요합니다.

## v0.6.0-beta.6 · iPad 0.6.0 (36) · ACK 연속성과 JPEG 대체 경로 보완

- 영상 순번을 인코더 재시작 후에도 이어가 이전 연결의 지연 측정이 새 영상에 섞이지 않게 했습니다. 같은 순번의 이전 ACK가 지연 측정값을 덮어쓰지 않도록 처리합니다.
- JPEG 대체 모드에서도 2초 RTT 보고를 계속 보내 자동 화질 조절이 동작합니다.
- iPad ACK 생성을 메인 스레드 밖으로 옮기고 미완료 ACK를 최대 8개로 제한해 화면 갱신과 전송 확인이 서로 방해하지 않게 했습니다.
- PC와 iPad를 함께 업데이트하세요. RTT 급증과 FPS 저하가 남아 있는지 확인이 필요합니다.

## v0.6.0-beta.5 · iPad 0.6.0 (35) · 프레임 도착 확인으로 Wi-Fi 정체에 즉시 대응

- iPad가 받은 영상 프레임마다 도착 확인을 보내 호스트가 실제 전송 지연을 측정합니다. RTT가 70ms를 넘으면 비트레이트와 프레임 전송 간격을 낮추고, 130ms 이상에서는 더 빠르게 낮춥니다.
- RTT 기반 화질 저하를 180프레임 동안 유지해 낮췄다가 바로 되돌리기를 반복하지 않도록 했습니다. 자동 화질 조절을 끄면 이 기능도 꺼집니다.
- 회전 시 인코더 재시작 순서를 수정해 크기 협상과 키프레임 전달이 겹칠 때 발생하던 경합을 막았습니다. 같은 크기로 반복 회전하면 재시작하지 않습니다.
- 구버전 iPad는 2초 RTT 보고 또는 기존 방식으로 동작하며, 새 기능은 협상된 연결에만 사용합니다.
- PC와 iPad를 함께 업데이트하세요. RTT는 정상인데 소리만 끊기는 경우는 별도 확인이 필요합니다.

## v0.6.0-beta.4 · iPad 0.6.0 (34) · 키프레임 급증 완화와 RTT 기반 자동 화질

- Windows와 macOS 인코더의 주기적 키프레임 간격을 2초에서 5초로 늘려 Wi-Fi 전송량 급증을 줄였습니다. 재연결·프레임 유실 시 복구용 키프레임은 즉시 요청합니다.
- 새 iPad 클라이언트는 2초마다 측정한 Wi-Fi 왕복 지연을 호스트에 전달합니다. 자동 화질 조절이 켜져 있으면 70ms 이상에서 비트레이트를 낮추고 130ms 이상에서는 더 빠르게 낮춰 전송 정체를 완화합니다. 자동 조절을 끄면 이 반응은 비활성화됩니다.
- iPad 화면을 회전하면 약 350ms 뒤 새 표시 크기를 호스트에 알려 iPad에 맞는 해상도로 인코더를 다시 시작합니다. 디코더는 같은 코덱의 재시작 표시를 받아도 세션과 화면을 유지합니다.
- 구버전 클라이언트·호스트와는 기능 협상을 하지 않고 기존 방식으로 통신합니다.
- PC와 iPad를 함께 업데이트하세요. 실제 Wi-Fi 환경의 지연·끊김 개선은 실기기 확인이 필요합니다.

## v0.6.0-beta.3 · iPad 0.6.0 (33) · 인증 서버 계정별 오류 로그

- 인증 서버가 계정별 인증 실패, 요청 거절, 요청 제한, 서버 오류, 3초 이상 지연 응답을 SQLite에 기록합니다. 비밀번호·토큰·요청 본문은 저장하지 않습니다.
- 기록은 최초 3일까지만 보관하고 서버 시작·매시간·요청 처리 시 정리합니다. 계정당 최대 1,000건으로 제한합니다.
- 관리자 콘솔의 계정 목록에서 **로그**를 선택하면 해당 계정의 최근 기록을 시간·분류·요청·상태·내용으로 볼 수 있습니다. `/v1/admin/logs`는 관리자만 조회할 수 있습니다.
- 이번 베타는 인증 서버 로그 기능만 추가하며 무선 영상·음성 전송 방식은 beta.2와 같습니다.

## v0.6.0-beta.2 · iPad 0.6.0 (32) · Wi-Fi 프레임 대기와 음성 끊김 완화

- 혼잡 시 영상 전송 간격을 계산할 때 캡처와 인코딩에 이미 쓴 시간을 반영합니다.
- Wi-Fi에서 영상이 한꺼번에 도착하면 iPad가 디코더에 자리가 날 때까지 최대 32ms 기다립니다. 시간 초과 시 키프레임을 요청하고 음성과 제어 메시지를 계속 받습니다.
- Wi-Fi 재생 시작 버퍼를 3개에서 7개로 늘려 짧은 수신 지연에 대비합니다. 음성 시작 지연이 약 80ms 늘어날 수 있습니다. USB 음성 버퍼는 유지합니다.
- PC와 iPad를 함께 업데이트하세요. 실제 Wi-Fi 환경의 FPS와 음성 연속성은 기기에서 확인이 필요합니다.

## v0.6.0-beta.1 · iPad 0.6.0 (31) · 영상 처리와 Wi-Fi 오디오 분리

- Windows에서 비동기 인코더를 기다릴 때 생기는 반복 지연과 압축 영상 복사를 줄였습니다. iPad는 밀린 화면 중 최신 프레임을 표시합니다.
- Wi-Fi 음성은 별도 인증 연결에서 지원 시 48 kHz Opus를 사용합니다. 연결이나 디코딩 실패 시 기존 PCM 경로로 돌아갑니다.
- 연결 시 iPad 창 크기와 호스트 설정에 맞춰 해상도를 제한합니다. iPad 설정의 Automatic Video Quality(기본 켜짐)로 네트워크 자동 조절을 변경합니다.
- 호스트와 iPad를 함께 업데이트하세요. 실제 Wi-Fi 끊김과 장시간 필기 안정성은 실기기 확인이 필요합니다.

## v0.5.0-beta.10 · iPad 0.5.0 (30) · Wi-Fi 영상·음성 지연 완화

- iPad에서 Wi-Fi 수신과 패킷 분류, 필기 교체 메시지 인코딩을 화면 갱신과 분리했습니다.
- 호스트는 영상 송신 대기열이 차면 캡처를 기다리고 밀린 Wi-Fi 음성은 최신 4개 패킷까지 유지합니다. 혼잡 시 인코더가 전송률 변경을 거부하면 캡처 간격을 늘립니다.
- 마이크를 지원하는 iPad에서 1,932바이트보다 큰 그림을 지울 때 Wi-Fi 연결이 종료되던 문제를 수정했습니다. 교체 메시지 한도는 8 MiB입니다.
- 호스트와 iPad를 함께 업데이트하세요. 실제 무선 환경과 장시간 필기 중 앱 종료 여부는 실기기 확인이 필요합니다.

## v0.5.0-beta.9 · iPad 0.5.0 (29) · 대량 필기·지우개 안정화

- Write에서 화면 전체 획을 매 입력마다 다시 변환하지 않고, 바뀌지 않은 획은 재사용합니다. 글자가 많아질수록 느려지거나 앱이 멈추던 문제를 줄였습니다.
- 지우개·올가미·실행 취소 뒤에는 남은 그림을 한 번의 `replace` 메시지로 보냅니다. 점을 낱개 메시지로 대량 전송하던 65,536개 한도와 연결 끊김을 없앴습니다.
- PC는 이 교체 메시지를 받아 기존 선을 지우고 새 그림으로 다시 그립니다. 새 기능을 쓰려면 iPad와 Windows 앱을 모두 업데이트하세요.

## v0.5.0-beta.8 · iPad 0.5.0 (28) · Write 획 분리

- iPad가 Write의 각 점에 획 번호를 보냅니다. Windows는 번호가 다른 획을 직선으로 잇지 않으며, 이전 획의 늦은 종료 신호를 무시합니다.
- 이 기능을 사용하려면 iPad와 Windows 앱을 모두 업데이트하세요.

## v0.5.0-beta.7 · iPad 0.5.0 (27) · Write 필기 누락 완화

- USB와 Wi-Fi 전송이 밀릴 때 iPad와 PC에서 Write 획의 중간 점을 보존하도록 수정했습니다.
- Build 24·25에서 일반 펜 입력이 차단된 경우 iPad 앱도 업데이트해 주세요. Write를 끈 상태에서 Mouse 모드로 PC 버튼을 누를 수 있습니다.

## v0.5.0-beta.6 · iPad 0.5.0 (26) · Pencil 입력 모드와 Write 분리

- **Write 모드를 꺼도 Apple Pencil로 PC를 조작할 수 있도록 입력 모드를 분리했습니다.** Write가 꺼져 있으면 선택한 Mouse/Pen/Smart 모드에 따라 Apple Pencil 접촉을 PC 입력으로 전달하고, Write를 켜면 기존 PencilKit 도구 팔레트로 라이브 PC 화면에 필기합니다.
- Mouse 모드에서 Apple Pencil과 손가락으로 PC 버튼을 클릭·드래그하고 두 손가락으로 스크롤합니다. 처음 사용할 때 기본 모드는 Mouse이며 기존에 선택한 모드는 유지됩니다.
- Write가 꺼진 상태에서 지원하는 Apple Pencil 몸체를 두 번 탭하면 Mouse와 Pen이 전환되고, Smart에서는 Mouse로 전환됩니다.
- Write 필기 중에는 별도 wet ink·로컬 획 레이어 대신 PencilKit 캔버스와 PC 오버레이 미러링으로 입력을 통일했습니다.

## v0.5.0-beta.5 · iPad 0.5.0 (25) · 필기 팔레트와 펜 입력 안정화

- **Write 필기 모드에 기존 PencilKit 도구 팔레트를 연결했습니다.** 펜·연필·마커, 색상, 굵기, 지우개 등 기존 팔레트의 도구로 라이브 PC 화면에 쓰고, 같은 색·굵기·도구 스타일을 PC 오버레이에 실시간 반영합니다.
- 지우개·올가미·실행 취소처럼 기존 획을 바꾸는 동작은 PC 오버레이를 남은 획 기준으로 다시 맞춥니다.
- **Apple Pencil 입력이 간헐적으로 먹통이 되던 문제를 수정했습니다.** 필기 모드의 PencilKit 입력 경로를 정리하고, 앱 전환·알림창 뒤 캔버스와 도구 팔레트의 응답 상태를 복구하며, 이전 펜 접촉 상태가 남아 새 입력을 막지 않게 했습니다.

## v0.5.0-beta.4 · iPad 0.5.0 (24) · 필기 모드 PC 오버레이

- **일반 모드에서 Apple Pencil 입력을 PC로 보내지 않습니다.** 일반 모드에서는 펜 샘플과 wet ink를 만들지 않으며, 손가락 마우스·스크롤만 유지합니다.
- 툴바에 **Write** 필기 모드 토글을 추가했습니다. 기본은 꺼짐이며, 켠 동안에만 라이브 PC 화면 위에 iPad 로컬 잉크로 그리고 같은 획을 PC 모니터에 실시간 표시합니다.
- Windows는 선택한 모니터를 덮는 Win32 레이어드·최상위·클릭 통과·캡처 제외 오버레이를 사용하고, macOS GUI는 AppKit 투명 창을 사용합니다. 활성 앱에 펜을 주입하지 않으므로 바탕화면이나 일반 앱 위에서도 동작합니다.
- 필기 모드를 끄면 iPad 로컬 잉크와 PC 오버레이를 모두 지웁니다.
- 고정 화면 주석의 **PC 미러링**도 활성 앱 펜 입력 대신 같은 투명 오버레이를 사용합니다. 미러링 끄기·주석 닫기·전체 지우기 시 오버레이를 정리합니다.
- Windows GUI의 하드코딩된 `v0.3`/`v0.4` 표기를 제거하고 실제 Cargo 패키지 버전과 일치시켰습니다.

## v0.5.0-beta.3 · iPad 0.5.0 (23) · 미러링 토글 수정

- 주석 화면의 **PC 미러링** 토글이 SwiftUI 갱신 때 이전 `Binding` 값을 다시 읽어 반복해서 꺼지던 문제를 수정했습니다. 이제 갱신마다 현재 바인딩으로 교체하고 현재 값으로 동기화합니다.
- 미러링을 켜면 새 주석 획이 PC 활성 앱에 전송되고, 끈 상태가 프레임 갱신 후에도 유지됩니다.

## v0.5.0-beta.2 · iPad 0.5.0 (22) · 주석 PC 미러링

- 주석 화면에서 **PC 미러링**을 켜면 새로 그린 획을 StrokeSpan이 캡처하도록 선택한 모니터의 최대화된 활성 앱에 펜 입력으로 재생합니다. 기본은 꺼짐이며 창 모드·다른 모니터·해상도 변경은 지원하지 않습니다.
- 실행 취소·다시 실행·지우개·전체 지우기는 iPad 로컬에만 적용하고, 미러링을 끄거나 주석을 닫을 때 눌림 상태를 정리합니다.
- 일반 펜 모드에 로컬 wet ink와 예측 터치를 추가하고 iPadOS 18에서는 저지연 업데이트를 요청합니다. 예측 좌표는 PC로 보내지 않습니다.
- HEVC를 실제 스트리밍 경로에서 우선 협상하고 미지원 환경은 H.264/JPEG로 대체합니다. 혼잡 시 하드웨어 비트레이트를 100%에서 60%까지, 프레임률을 최대 절반까지 낮추고 여유가 생기면 복구합니다.
- macOS 하드웨어 인코더의 저지연 모드를 요청합니다.

## v0.4.1-beta.2 · macOS 로그인 및 권한 수정

- 로그인 직후 보안 저장소에 세션을 저장하여 앱을 다시 열어도 로그인 상태를 유지합니다.
- 화면 기록 및 손쉬운 사용 권한을 대기 중에도 다시 확인하고, 화면 기록 허용 후 재시작을 안내합니다.
- 베타 설치본에서 후속 베타 업데이트를 감지합니다.

## v0.4.1-beta.1 · iPad 0.4.1 (21) · macOS GUI

- Apple Silicon과 macOS 13 이상에서 네이티브 연결 창, 설정 및 메뉴 막대를 지원합니다. iPad 앱 아이콘과 기기 그림을 적용했습니다.
- 처음 실행하면 로그인 화면이 열립니다. 계정 Wi-Fi에서 처음 연결할 때는 Mac의 승인 코드를 iPad에 입력하세요. **로그인 없이 계속**을 선택하면 USB와 수동 Wi-Fi를 쓸 수 있습니다.
- USB에서는 iPad의 **Listen over USB**를 누르고 Mac에 여섯 자리를 입력하세요. 저장된 연결을 다시 사용할 수 있습니다.
- 화면 기록 권한을 허용하고 디스플레이, 화질, FPS, 하드웨어 인코딩을 선택하세요. 기본값은 보기 전용입니다. Mac 조작을 켜면 손쉬운 사용 권한도 필요합니다.
- 새 정식판을 감지하면 다운로드, 나중에 알림, 해당 버전 건너뛰기를 선택할 수 있습니다. 크기와 SHA-256을 확인한 DMG를 Finder에서 열어 직접 설치합니다.
- Mac 앱은 임시 서명 상태로 Apple 공증을 받지 않았습니다. iPad IPA는 TrollStore 테스트용이며 이번 변경은 버전과 빌드 번호에 한정됩니다. 실제 iPad의 화면 수신, 재연결 및 Pencil 동작은 추가 확인이 필요합니다.

## v0.4.0 · iPad 0.4.0 (20) · 무드라이버 하드웨어 H.264/HEVC + VB-CABLE 마이크

### 하드웨어 영상 스트리밍 & 성능
- **하드웨어 H.264 / HEVC 스트리밍 (`VID1`)**: Windows(D3D11 + Media Foundation NVENC/QSV/AMF), macOS(ScreenCaptureKit + VideoToolbox), iPadOS(VideoToolbox) 하드웨어 인코딩·디코딩을 추가했습니다. 미지원 환경이나 오류 시 JPEG 경로로 자동 복귀합니다.
- **Windows Media Foundation 안정화 (GPU 리셋/지연 수정)**:
  - DXGI Desktop Duplication 표면을 자체 `bgra_copy` 텍스처로 복사하고 리소스를 해제한 뒤 `ReleaseFrame()`을 호출하도록 분리해 GPU 리셋(`nvlddmkm` Event ID `153`) 원인을 제거했습니다.
  - 4-슬롯 NV12 링 버퍼·뷰 재사용, `IMFDXGIDeviceManager::LockDevice` + `context->Flush()`, 디스플레이 어댑터 벤더 일치 MFT 선택, `MF_LOW_LATENCY` 및 하드웨어 스트림 구간 `HighResTimerGuard`(`timeBeginPeriod(1)`)를 적용했습니다.
  - A/B 기준선 비교 및 문제 분리를 위한 `STROKESPAN_DISABLE_HW_VIDEO=1` 환경 변수와 단계별 `HRESULT` 진단 로그를 추가했습니다.
- **JPEG & 오디오 파이프라인 개선 (beta.19 반영)**:
  - DXGI 프레임 축소를 4스레드 JPEG 워커 풀로 이관하고 출력 순서 역전을 차단했습니다.
  - iPad `AudioMirrorPlayer` 큐 정책(3→최대 5→언더런 후 4)과 Wi-Fi 쓰기 지연 백프레셔(`VideoBudget`)를 개선했습니다.

### iPad → PC 마이크 입력 (VB-CABLE 연동 · 무드라이버)
- **VB-CABLE WASAPI 출력기**: 커널 드라이버·EV 서명 없이 무료 VB-CABLE(`CABLE Input`)을 자동 감지해 iPad `MIC1`(48kHz mono PCM16, 20ms) 음성을 저지연으로 재생합니다. Discord·Zoom·OBS·Windows 녹음기에서 `CABLE Output`을 마이크 입력으로 사용할 수 있습니다.
- **에코 방지 & 안정성**: 일반 스피커 자동 출력을 금지하고, `CABLE Input`이 Windows 기본 출력 장치로 잡혀 있을 때 WASAPI 루프백과의 무한 에코를 막기 위해 자동 차단·경고합니다. 300ms 링 버퍼(60ms 프리버퍼·350ms 무응답 무음·44.1kHz 리샘플링·`default_output_config` F32 우선 선택)를 적용했습니다.
- **iPad 마이크 패킷 손실 수정**: iOS `AVAudioEngine` 100ms 버스트 콜백 시 5청크 중 4청크가 버려지던 문제를 유한 FIFO 전송 큐(`pendingPackets`)와 `setPreferredIOBufferDuration(0.02)`로 수정했습니다.
- **호스트 설정 UI / CLI**: Windows GUI 설정에 **iPad 마이크 입력 (VB-CABLE)** 상태 표시·장치 선택·새로고침을 추가하고, CLI에 `--mic-device` / `--no-mic` 옵션을 추가했습니다.

### 브랜치 & 웹 배포 정리
- 0.5 커스텀 Windows 가상 드라이버(IDD/WaveRT/VHF) 및 브로커 작업물은 `feat/drivers-v05` · `feat/streaming-v05` 브랜치에 보존하고, `develop`을 무드라이버 단일 실행판(`0.4.0`)으로 정리했습니다.
- 다운로드 센터 웹 페이지(`center/src/releases.rs`) 설명을 `v0.4.0` 기능에 맞게 갱신했습니다.

## v0.3.0-beta.10 · iPad 0.3.0 (14) · USB V2

- Windows와 macOS CLI가 GUI와 같은 여섯 자리 USB 인증을 사용합니다. 재등록 도중 취소하거나 최종 확인이 실패해도 PC의 이전 페어링을 유지합니다.
- 펜 입력 성공 후에만 상태를 반영합니다. 버튼 해제 실패 시 재시도하고, 호스트 인증이 거절되면 연결을 정리합니다.
- iPad는 연결을 재시도할 때 원래 PC를 대상으로 합니다. Pencil의 중간 샘플을 수집하고 JPEG 디코딩 대기는 최신 한 장으로 제한합니다.
- 정지 화면에서는 캡처 빈도를 줄입니다. iPad에 디코딩 시간과 Wi-Fi 왕복 시간을 표시합니다.
- 고정 화면에 PencilKit으로 주석을 달고 PNG로 공유할 수 있습니다.
- Mac의 호스트 신원과 USB 페어링 저장 파일은 Keychain 키로 암호화합니다. 이전 프로그램으로 돌아갈 때 새 파일을 읽지 못할 수 있습니다.
- 센터 배포본에 파일 스트리밍과 매니페스트 캐시를 추가했습니다. 운영 센터 적용은 별도입니다.
- 배포 과정은 같은 커밋의 IPA를 새로 빌드하고 이전 IPA를 가져오지 않습니다. 앱은 설치된 버전과 빌드 번호를 비교합니다.

## 이전 버전

[이전 릴리스 전체 보기](https://github.com/organic4597/strokespan/releases)
