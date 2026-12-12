# 02　시스템 구조도와 상태 전이

![Windows와 iPad 연결 구조 요약](architecture.png)

## 1. 현재 코드의 경계

```mermaid
flowchart TB
    UI["Windows · StrokeSpanApp / egui"] -->|동작 요청| CTRL["시작 · 중지 · 설정 · 전환"]
    CTRL -->|읽기 / 저장| P["profile.rs · 비밀이 없는 설정"]
    CTRL -->|Tokio 작업| U["usb.rs · 탐색과 연결"]
    CTRL -->|Tokio 작업| H["host_runtime.rs · RunningHost"]
    U --> M["Windows usbmux · 127.0.0.1:27015"]
    M -->|USB 터널| I["iPad USBConnection.swift · 127.0.0.1:45903"]
    U -->|연결된 스트림| R["usb_runtime.rs · RunningUsbSession"]
    H -->|등록 · 승인 · heartbeat| C["센터 / registration / identity"]
    H --> L["PC 내부 IPv4 · TCP 기본 45902"]
    L -->|무선 연결| D["iPad DisplayConnection.swift"]
    R --> S["session.rs · 화면 캡처 / 펜 입력"]
    H --> S
    S --> B["desktop · 선택한 모니터"]
    H -->|HostSnapshot| UI
    R -->|WorkerEvent| UI
    U -->|UsbProbed| UI
```

화면은 실제 런타임의 결과를 관찰한다. USB 탐색이 곧 앱 대기나 인증 성공을 뜻하지 않는다. USB 프레임과 무선 프레임은 같은 캡처·펜 경로를 사용하므로 동시에 소유하지 않도록 제어한다. 프로브와 무선 실행은 공존할 수 있다.

|실제 파일|기존 연결점|이번 변경 경계|
|---|---|---|
|`src/gui.rs`|StrokeSpanApp, UsbPanel, SetupView, WorkerEvent, poll_events, start_usb, restart_with_settings|표시·입력·상태 조합·종료 보장. 로컬 초안의 usb_card, network, account, settings 재사용 가능|
|`src/usb.rs`|UsbDevice, UsbProbe, probe_devices, connect_device|장치 탐색과 서비스 판별. 앱에서 별도 PowerShell 서비스 이름 검사 금지|
|`src/usb_runtime.rs`|UsbPhase, valid_token, RunningUsbSession, wait_or_stop|V1 메시지 호환 유지. 사용자 취소와 실제 실패 구분에 필요한 최소 변경만 검토|
|`src/host_runtime.rs`|RunningHost, HostSnapshot, AppliedSettings, resolve_listen_addr|현재 리스너 주소와 적용 설정의 기준|
|`src/profile.rs`|Profile, HostPhase, validate_listen_ip, normalize_origin|기본값과 범위 재사용. 화면용 설정 구조를 파일 포맷에 추가하지 않음|
|`src/identity.rs`, `src/registration.rs`|Windows 신원과 센터 등록|USB 신원과 계정 승인을 분리. 기존 파일 자동 초기화 금지|
|`src/session.rs`, `src/desktop/`|캡처, 펜, 모니터|화면 개편으로 전송·주입 경로를 교체하지 않음|
|`ipad/PencilDisplay/USBConnection.swift`|start, accept, receive, send, stop|V1 확인 대상. V2에서만 인증 협상과 자격 저장 추가|
|`ipad/PencilDisplay/DisplayConnection.swift`, `CenterSession.swift`|무선 세션과 센터|무선 회귀 확인. 외부 주소 자동 탐색 기능은 범위 밖|

## 2. 목표 UI 내부 구조

```mermaid
flowchart TB
    A["egui · 기기 연결 / 설정 / 트레이"] --> B["사용자 의도 · 선택, 시작, 취소, 저장"]
    B --> C{"현재 조건 재검증"}
    C -->|불가| D["해당 영역에 이유 표시"]
    C -->|가능| E["한 번만 소유권 이전 / 작업 번호 부여"]
    E --> F["Tokio 작업 · 기존 런타임 사용"]
    F --> G["WorkerEvent + HostSnapshot"]
    G --> H{"현재 작업 번호와 일치"}
    H -->|예| I["상태 반영 · 적용값과 안내 갱신"]
    H -->|아니오| J["이전 작업 정리 · 화면 변경 없음"]
    D --> A
    I --> A
```

제안하는 분리 단위는 다음과 같다. 작은 순수 함수부터 시작하고 기존 구조가 충분하면 파일을 늘리지 않는다.

|데이터|수명과 소유자|금지할 상태|
|---|---|---|
|탐색 결과, 선택 키|UsbPanel. 탐색 결과 순서와 무관하게 현재 접속 식별자를 대조|다른 기기에 이전 입력값 재사용|
|연결 작업 번호, 작업 핸들, 취소 송신기|연결 시도 시작부터 종료 이벤트까지 하나의 작업이 소유|취소 요청 직후 새 작업 시작, 늦은 성공으로 취소된 연결 복원|
|저장 설정, 편집 초안, 실행 스냅샷|각각 마지막 저장 성공값, 폼 내부, 런타임|포트만 바꿨는데 실행 주소도 바뀌어 보이는 상태|
|현재 이동 경로|선택 탭, SetupView, 모달, 포커스 복귀 대상|로그인 결과가 USB 시작 후 갑자기 모달을 여는 상태|
|알림|USB 오류, 무선 오류, 일시적인 복사 피드백 별도|비밀번호, USB 토큰, 전체 시리얼, 무가공 서버 응답 출력|

### 이벤트 처리 계약

1. UI 프레임 초기에 이벤트를 비우고 현재 스냅샷을 읽는다. 렌더링 시 연결 함수가 반복 호출되지 않도록 클릭과 Enter를 같은 단일 명령으로 합친다.
2. `UsbProbed`는 탐색 목록만 변경한다. 연결 중인 대상은 시작 시 복제해 고정한다. 일시적으로 탐색 결과가 비어도 활성 스트림 종료 판정은 런타임이 한다.
3. `Started` / `Stopped`는 무선 핸들 수명과 일치해야 한다. 취소된 이전 시작 작업이 살아 있는 호스트를 반환하면 해당 핸들을 명시적으로 중지한다.
4. `UsbStreaming`은 현재 작업이며 취소되지 않았을 때만 표시한다. `UsbEnded`를 처리한 뒤에만 작업 핸들, 취소 상태, 잠금을 해제한다. 작업 패닉·채널 닫힘에서도 영구 잠금이 남지 않도록 종료 경로를 둔다.
5. `LoggedIn` / `ApprovalRenewed`는 현재 로그인·호스트 대상과 일치하는지 확인한다. 설정이나 계정을 전환한 뒤 늦게 수신한 이전 승인 번호를 표시하지 않는다.
6. 창 닫기, 메뉴 종료, 트레이 토글에도 동일한 명령 허용 조건을 적용한다. 숨기기는 세션 보존, 종료는 신규 요청 차단 → 취소·중지 → 작업 정리 → 트레이 해제 → 창 닫기 순서다. GUI 스레드에서 동기 네트워크 대기를 하지 않는다.

## 3. USB V1 전이

```mermaid
stateDiagram-v2
    [*] --> Scan
    Scan --> NoDevice: 0대
    Scan --> ServiceIssue: 실패
    NoDevice --> Scan: 다음 탐색
    ServiceIssue --> Scan: 다음 탐색
    Scan --> Choose: 복수
    Scan --> Input: 한 대
    Choose --> Input: 직접 선택
    Input --> Scan: 선택 기기 분리
    Input --> Confirm: 무선 실행 중 제출
    Confirm --> Input: 취소
    Confirm --> Switching: 확인
    Switching --> Connecting: 무선 종료 완료
    Input --> Connecting: 무선 중지 상태에서 제출
    Connecting --> Streaming: ready
    Connecting --> Stopping: 취소
    Streaming --> Stopping: 수동 해제
    Connecting --> Failed: 거절 또는 시간 초과
    Streaming --> Failed: 예상하지 못한 종료
    Failed --> Scan: 다시 탐색
    Stopping --> Scan: 종료 처리 완료
```

|조건|기존 값 또는 목표 정책|
|---|---|
|탐색|GUI 2.5초 간격, 누락된 틱은 건너뜀. probe_devices 제한 3초. 중복 탐색을 쌓지 않음|
|USB 접속|connect_device 제한 10초. 무선 중지 시간과 별도|
|인증|5초 제한. ASCII 16진수 정확히 32자, 소문자 변환 후 기존 usb_token 사용. ready 수신이 성공 기준|
|유지|현재 USB 런타임의 heartbeat 5초, 쓰기 4초, 읽기 20초 제한 보존. GUI에서 별도 타이머로 임의 종료 금지|
|취소|중지 요청은 한 번. 종료 중 버튼 잠금. 사용자 취소는 오류 토스트를 만들지 않음|
|실패|전환 후 USB 실패 시 무선이 중지되어 있음을 표시하고 명시적인 무선 시작 제공|

### 무선에서 USB로 전환

```mermaid
sequenceDiagram
    actor User as 사용자
    participant UI as Windows GUI
    participant H as RunningHost
    participant U as USB 작업
    participant P as iPad
    User->>UI: USB로 연결
    UI->>UI: 선택, 코드, 모니터, 작업 잠금 확인
    UI-->>User: 무선 중단 영향과 대상 표시
    alt 취소
        User->>UI: 취소
        UI-->>User: 무선 보존, 입력 화면 복귀
    else 확인
        User->>UI: 중지하고 USB 연결
        UI->>UI: 대상 재검증, 전환 잠금
        UI->>H: stop
        H-->>UI: 종료 완료
        UI->>U: 취소 여부 확인 후 시작
        U->>P: usbmux 스트림으로 기존 인증
        alt 인증 성공
            P-->>U: ready
            U-->>UI: UsbStreaming
        else 거절 또는 실패
            U-->>UI: UsbEnded
            UI-->>User: 재시도 또는 무선 시작
        end
    end
```

확인창을 닫기 전에는 `running.take()`를 하지 않는다. 확인 후 중지 대기 중 취소해도 이미 시작한 무선 정리는 완료하고 USB는 시작하지 않는다. 전환이 완료되기 직전에 선택 기기가 바뀌면 새 기기로 요청을 돌리지 않는다.

## 4. 주소 선택과 포트 의미

```mermaid
flowchart TD
    R{"실행 중이며 현재 호스트의 주소가 유효한가"}
    R -->|예| L["사용 중 · 스냅샷의 IP와 포트"]
    R -->|아니오| P{"시작 중 또는 주소 확인 중인가"}
    P -->|예| W["확인 중 · 복사 잠금"]
    P -->|아니오| S{"저장된 수동 IPv4가 유효한가"}
    S -->|예| C["설정값 · 저장 IP와 저장 포트"]
    S -->|자동 설정| A{"자동 감지 성공"}
    S -->|잘못된 수동값| X["미설정 · 포트만 표시"]
    A -->|예| T["자동 감지 · 감지 IP와 저장 포트"]
    A -->|아니오| X
    L --> K["동일한 값으로 표시와 복사"]
    C --> K
    T --> K
```

- 화면 표시용 값에는 출처, IPv4, TCP 포트, 복사 가능 여부를 함께 둔다. 실행 주소는 `server.address() → HostSnapshot.listen_addr`가 원천이다. IPv4 소켓 주소로 파싱하고 유효성 확인 후 한 쌍으로 사용한다. 실행 중 주소가 사라지거나 잘못된 경우 ‘주소 확인 필요’와 복사 잠금을 유지한다.
- 중지 상태의 유효한 설정값은 복사할 수 있으나 리스너가 실행 중이라는 표현을 피한다. USB 사용 중에도 ‘무선 연결 · 중지됨’ 아래 유지한다. 연결 종료 직후 남은 스냅샷은 사용하지 않는다.
- Profile의 기본 포트는 TCP 45902다. 45903은 iPad의 USB 전용 리스너, 27015는 Windows 로컬 Apple 서비스다. 후자 두 값을 공유기용 주소 행에 넣지 않는다. 사용자가 실제 무선 호스트의 포트를 변경했다면 그 실행값을 따른다.
- 예시로 실행 `192.168.0.24:45902`, 초안 `192.168.0.90:51000`이면 적용 전에는 첫 쌍만 복사한다. 재시작 성공 이후에만 새 실행 쌍으로 교체한다. 실패하면 ‘저장됨 · 시작 실패’로 표시하고 다음 시작에 쓸 설정값을 구분한다.
- 프로필은 사설 주소 외에 루프백, 링크 로컬, 100.64.0.0/10도 허용한다. 루프백은 ‘이 PC 전용’, 링크 로컬은 ‘같은 링크 전용’, 100.64/10은 ‘공유 주소 대역 · 네트워크 확인’으로 보조 안내를 교체한다. 사설 주소라도 VPN일 수 있으므로 공유기의 내부 대상과 일치하는지 확인하도록 한다.
- 복사 문자열은 공백, 줄바꿈, URL 접두사, 계정, 토큰이 없는 `IPv4:포트`다. 주소 복사와 승인 코드 복사의 이벤트를 분리한다. 자동 감지는 시작·재감지·명시적 재시작 시 수행하고 그리기 루프에서 반복하지 않는다.
- 외부 포트와 공인 IP는 PC 리스너만으로 결정할 수 없다. 앱이 외부 접속을 지원하거나 포트포워딩이 완료되었다고 표시하지 않는다. 공유기, 방화벽, 서버의 주소 정책을 변경하지 않는다.

## 5. 무선 상태와 설정 저장

|HostPhase|표시|사용자 동작|
|---|---|---|
|Stopped|중지됨|저장 신원이 있으면 시작, 없으면 로그인|
|Preparing|준비 중|중복 시작 금지, 스냅샷 확인 전 복사 잠금|
|PendingApproval|승인 대기|PC 승인 번호, 남은 시간, 갱신, 중지|
|WaitingForIpad|iPad 연결 대기|복사, 중지|
|Connected|연결됨|복사, 중지, 전환 확인|
|RetryingNetwork|네트워크 재시도|센터 상태와 실제 리스너를 구분, 중지 허용|
|ReauthRequired|다시 로그인 필요|현재 호스트 정리 후 로그인|
|Error|오류|원인 확인 후 다시 시작 또는 설정 이동|

저장 순서는 폼 복제 → 값 파싱 → Profile 검증 → 선택 모니터 존재 확인 → 실행 중이면 사용자 확인 → 파일 저장 → 저장 상태 반영 → 필요 시 기존 호스트 중지 → 새 호스트 시작 → 스냅샷 확인이다. 로컬 초안은 `self.profile` 직접 편집 및 `running.take()` 뒤 모니터 확인 경로가 있으므로 우선 교정한다. 저장 실패 시 기존 호스트와 설정은 유지한다. 재기동 실패 시 디스크의 새 값과 중지 상태를 정확히 표시한다. 손상된 profile.json 또는 identity.bin을 초기값으로 덮어쓰지 않는다.

## 6. V2 별도 작업의 의사결정

```mermaid
flowchart TD
    D["USB 탐색 완료"] --> N{"현재 기기 수"}
    N -->|0| W["대기 및 등록 기기 오프라인 표시"]
    N -->|여러 대| M["카드 직접 선택"]
    N -->|한 대| G{"마지막 등록 기기이며 자동 연결 허용"}
    G -->|아니오| M
    G -->|예| R["저장된 자격으로 상대 검증"]
    M --> K{"등록 자격 존재"}
    K -->|있음| R
    K -->|없음| P["iPad에서 최초 코드 표시"]
    P --> A["Windows 6자리 입력 및 양쪽 등록"]
    A -->|성공| R
    R -->|성공| S["화면 공유"]
    R -->|자격 거절| F["자동 시도 중단 · 재등록 안내"]
    S -->|수동 종료| B["수동 연결까지 자동 연결 금지"]
    S -->|케이블 분리| W
```

- 실행 조건은 앱 실행 중, USB 대기 허용, 마지막 수동 연결 기기와 일치, 현재 한 대, 무선·로그인·전환·다른 USB 작업 없음, 사용자의 중단 기록 없음이다. 무선 실행 중 자동으로 끊지 않는다. 목록에 두 번째 기기가 나타나면 아직 완료되지 않은 자동 시도만 취소한다.
- 사용자 해제는 케이블을 다시 꽂아도 유지하는 쪽으로 기존 계획의 상충 문구를 정리했다. 제안은 앱 재시작 후에도 억제를 유지하고 명시적 수동 연결 성공 때 해제하는 것이다. 자동 재시도는 일시적인 대기 실패만 대상으로 1·2·4초 후 최대 3회로 제안한다. 탐색 틱마다 횟수를 초기화하지 않는다.
- 최초 번호는 iPad가 발급하고 Windows가 입력한다. PC 승인 번호와 반대 방향이다. 예시 정책은 120초 만료, 실패 3회 시 폐기 및 지연이다. 발급 측이 만료와 실패를 관리한다. 실제 프로토콜 합의 전 카운트다운이나 성공을 임의로 만들지 않는다.
- 6자리 숫자를 기존 usb_token 필드에 넣어 길이 검사를 완화하면 안 된다. 저엔트로피 코드에 맞춘 검증된 인증 방식 선택, 양방향 상대 확인, 재사용 방지, 버전 협상, 중간 실패 복구를 별도 설계·검토한다. V1 지원 단말은 기존 흐름 유지, V2 인증 거절 시 자동으로 이전 방식으로 강등하지 않는다.
- 장기 자격은 Windows DPAPI와 iPad Keychain에 각각 저장한다. 기존 센터 신원과 별도 네임스페이스를 사용한다. 한쪽 저장만 성공한 경우 등록 완료로 표시하지 않는다. 기기 ID와 시리얼은 탐색용 힌트다. 이름·시리얼 일치만으로 인증하지 않는다.
- 등록 해제 시 대상 확인 → 자동 재연결 취소 → 세션 종료 → 로컬 자격 폐기 → 가능한 경우 상대 삭제 확인. 다른 쪽에서 삭제를 확인하지 못하면 ‘이 PC에서 등록 해제됨’까지만 표시한다. 앱 재설치·자격 손실·철회 시 재등록 동선을 제공한다.
