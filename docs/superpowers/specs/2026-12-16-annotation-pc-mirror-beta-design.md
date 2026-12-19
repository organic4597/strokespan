# StrokeSpan v0.5.0-beta.2 설계: iPad 주석의 PC 미러링과 저지연 개선

기준일: 2026-12-16
대상 브랜치: `feat/annotation-pc-mirror` → `develop`
목표 태그: `v0.5.0-beta.2` (GitHub Pre-release)

## 1. 의도와 배경

StrokeSpan의 iPad 주석은 현재 `AnnotationCanvas.swift`에서 PencilKit으로 그린 뒤 PNG로 공유하는 로컬 기능이다. `docs/wiki/Architecture-and-Protocol.md`도 주석 획을 PC로 보내지 않는다고 명시한다. 사용자는 iPad에서 그린 내용이 접속 중인 PC 화면에서도 보이기를 원한다.

이번 베타는 이 요구를 **A 방식: 주석 획을 PC의 활성 애플리케이션에 펜 입력으로 재생**으로 해결한다. 동시에 이전 조사에서 확인한 저지연 개선 중 위험이 낮고 효과가 명확한 항목을 함께 적용한다.

## 2. 목표와 비목표

### 목표

- iPad 주석 캔버스에 "PC 미러링" 토글을 추가하고, 켠 뒤 새로 그린 획을 Wi-Fi/USB의 기존 `PenSample` 경로로 PC에 전송한다.
- PC의 현재 활성 앱이 펜 입력을 지원하면, iPad에서 그린 궤적·필압이 PC 화면에 그려지게 한다.
- 일반 펜 모드에 로컬 wet ink와 예측 터치를 적용해 체감 지연을 줄인다.
- HEVC를 우선 협상하고, macOS 하드웨어 인코더의 저지연 모드를 사용한다.
- 혼잡 시 하드웨어 영상의 비트레이트와 프레임률, JPEG의 품질과 프레임률을 자동으로 낮춘다.
- `develop`에서 자동 테스트와 3-OS/iPad 빌드를 통과시키고 GitHub Pre-release로 배포한다.

### 비목표

- PencilKit의 색상·굵기·브러시를 PC 화면 위에 정확히 재현하는 오버레이(B 방식)는 이번 베타에서 구현하지 않는다.
- 주석의 실행 취소·지우개·올가미 이동을 PC에 동기화하지 않는다. 이들은 iPad 로컬에만 적용된다.
- 기존 주석을 PC로 일괄 전송하지 않는다. 미러링을 켠 뒤 새로 그린 획만 전송한다.
- 창 모드 앱의 위치를 추적하거나 다른 모니터의 활성 앱을 따라가는 기능은 넣지 않는다.
- 타일 캐시/ROI, WebRTC/QUIC, AV1 SCC, 신경망 압축, 추측 렌더링은 후속 과제로 둔다.
- 에이전트가 실물 iPad/PC를 조작하는 검증은 수행하지 않는다. 이번 산출물은 실기기 검증용 베타다.

## 3. 제약과 안전장치

- 개발과 빌드는 168(`/home1/strokespan-develop`)에서 수행하고, 101 운영 소스를 직접 수정하지 않는다.
- 기존 `PenSample` JSON을 그대로 사용하므로 프로토콜 필드를 추가하지 않는다. 각 메시지는 기존 512바이트 입력 제한 안에 들어간다.
- 주석 좌표는 StrokeSpan이 캡처하도록 선택한 PC 모니터의 정규화 좌표로 변환된다. PC 앱은 해당 모니터에서 최대화 또는 전체 화면이어야 한다. 창 모드나 다른 모니터의 활성 앱을 자동으로 추적하지 않는다.
- 주석 캔버스는 현재 PC 프레임의 스냅숏이므로 종횡비가 선택 모니터와 같다. 따라서 x/y를 각각 정규화하는 것이 곧 모니터 좌표 매핑이며 별도 letterbox 보정은 하지 않는다. 스냅숏 이후 PC 해상도나 선택 모니터가 바뀌면 오차가 생길 수 있다.
- 미러링은 기본 꺼짐이다. 처음 켤 때 "선택한 PC 모니터의 최대화된 앱에 펜 입력으로 그립니다"라는 확인을 받는다.
- 미러링 중 지우개·실행 취소·전체 지우기는 PC에 반영되지 않음을 UI에 명시한다.
- 미러링을 끄거나 주석을 닫을 때 활성 획이 있으면 `up`을 보내 PC에 눌림 상태가 남지 않게 한다.
- 예측 터치는 로컬 wet ink에만 사용하고 PC로 전송하지 않는다.

## 4. 검토한 접근

### A. 주석 획을 PC 펜 입력으로 재생 — 선택

 PencilKit 획을 정규화 좌표의 `PenSample`로 변환해 기존 Wi-Fi/USB 입력 경로로 보낸다.

- 장점: Windows/macOS 공통, 기존 인증·전송·입력 주입을 재사용, 구현과 검증 범위가 작다.
- 단점: PC의 활성 앱이 펜 입력을 받아야 하며, 최종 모양은 PC 앱의 브러시가 결정한다.

### B. PC 화면 위 투명 오버레이로 벡터 미러링 — 보류

- 장점: PencilKit과 거의 같은 모양을 PC 모니터에 표시할 수 있다.
- 단점: OS별 투명·클릭 통과·항상 위 창, 캡처 제외, 디스플레이 좌표 동기화가 필요해 베타 범위를 크게 넘는다.

### C. 주석을 PNG로 보내 PC에서 열기 — 기각

- 실시간성이 없고 사용자의 "그리는 대로 보이게" 요구를 충족하지 못한다.

## 5. 구현 설계

### 5.1 iPad 주석 미러링

- `AnnotationMirror.swift`를 추가한다. PencilKit과 분리된 순수 상태 머신으로, 획 배열과 캔버스 크기를 받아 전송할 `PenSample` 배열을 만든다.
- `AnnotationController`가 `PKCanvasViewDelegate`를 구현하고, `canvasViewDrawingDidChange`/`canvasViewDidEndUsingTool`에서 새 획과 새 점을 `AnnotationMirror`에 전달한다.
- 획은 `PKStrokePath.interpolatedPoints(by: .distance(2))`로 샘플링하고 `stroke.transform`을 적용한다. 캔버스 좌표를 `0...1`로 정규화한다.
- 캔버스는 현재 PC 프레임의 스냅숏이므로 정규화 좌표가 선택 모니터의 좌표와 일치한다. 예를 들어 1600×900 스냅숏의 `(800, 450)`은 `0.5, 0.5`로 전송되고, 기존 `PenSample::to_pixels`가 선택 모니터의 중앙으로 매핑한다. PC 앱은 그 모니터에서 최대화되어 있어야 한다.
- 첫 점은 `down`, 이후 점은 `move`, 도구 종료 시 `up`을 보낸다. 새 획이 시작되면 이전 획의 `up`을 먼저 보낸다.
- 필압은 `PKStrokePoint.force`를 `force / 2.0`으로 정규화해 `0...1`로 제한한다. 평균 필압 1.0이 0.5가 되도록 한 근사값이며, 기울기는 0으로 둔다.
- 실행 취소·전체 지우기·지우개로 획 수가 줄면 미러 상태를 초기화하고 PC에는 추가 입력을 보내지 않는다.
- `DisplayScreen`은 `@AppStorage("annotationMirrorToPC")`로 토글을 보관하고, `AnnotationCanvas`에 기존 `usb.send`/`connection.send` 클로저를 전달한다.

### 5.2 일반 펜 모드의 로컬 wet ink

- `PencilView`에 별도 `CAShapeLayer`를 추가한다. 실제 coalesced touch와 predicted touch를 로컬 경로에만 그린다.
- 펜을 뗀 뒤 다음 원격 프레임이 도착하면 로컬 획을 지운다. 원격 프레임이 오지 않으면 500ms 후 자동 제거한다.
- `touchesCancelled`, 모드 변경, 연결 해제 시 즉시 제거한다.
- iPadOS 18 이상에서는 `UIUpdateLink.wantsLowLatencyEventDispatch`를 켠다. 하위 버전은 기존 경로를 유지한다.
- 마우스 모드(`.tap`)와 지우개 상태에서는 wet ink를 표시하지 않는다.

### 5.3 코덱 협상과 적응형 전송

- `video::select`의 우선순서를 `HEVC → H.264`로 바꾼다. 상대가 HEVC를 지원하지 않으면 기존대로 H.264를 사용한다.
- `VideoBudget`의 reduction 값을 하드웨어 영상 경로와 공유한다. 현재 하드웨어 패킷은 `video` 플래그가 false라 예산 기록에서 빠지므로, Wi-Fi/USB 모두 압축 영상 패킷도 기록하도록 수정한다.
- `Control::stream`에 reduction과 기본 프레임 간격을 전달한다. reduction이 바뀌면 `Encoder::set_congestion`을 호출하고, 혼잡 시 `encoder.next` 호출 주기를 최대 2배까지 늘린다.
- `Encoder`에 `set_congestion(reduction)` 기본 메서드를 추가한다. 네이티브 인코더는 reduction 0~20을 기본 비트레이트의 100%~60%로 매핑한다.
- Windows는 `CODECAPI_AVEncCommonMeanBitRate`, macOS는 `kVTCompressionPropertyKey_AverageBitRate`로 런타임 비트레이트를 낮춘다. 실패해도 스트림을 중단하지 않는다.
- JPEG 경로의 `capture_frames`는 reduction에 따라 품질과 함께 캡처 주기를 최대 2배까지 늘린다.

### 5.4 버전과 릴리스

- `Cargo.toml`을 `0.5.0-beta.2`, iPad `CFBundleVersion`을 20으로 올린다.
- `CHANGELOG.md`에 주석 미러링, wet ink, HEVC/적응형 전송을 기록한다.
- `.github/workflows/release.yml`의 publish 조건을 모든 `v*` 태그로 넓히고, 하이픈이 있는 태그는 `prerelease: true`로 게시한다.
- `develop` 병합 후 `v0.5.0-beta.2` 태그를 푸시한다. CI가 만든 검증済み 아티팩트와 `SHA256SUMS.txt`를 GitHub Pre-release에 첨부한다.

## 6. 검증 계획

### 자동 검증

- 168에서 `cargo fmt --all -- --check`, `cargo clippy --locked --workspace --all-targets -- -D warnings`, `cargo test --locked --workspace -- --test-threads=1`을 실행한다.
- Swift 순수 로직 검사를 추가한다: `AnnotationMirror`의 좌표 정규화, down/move/up 순서, 새 획 전환, 실행 취소 후 중복 전송 방지, 필압 제한.
- 기존 Swift 검사(`StreamPolicy`, `VideoPacket`, `USBPairingProtocol` 등)를 유지한다.
- GitHub Actions에서 Ubuntu/Windows/macOS Rust 검사와 iPad Xcode 빌드를 통과시킨다.
- 태그 빌드에서 `scripts/verify-release.py`와 `SHA256SUMS.txt` 검증을 통과시킨다.

### 실기기 베타 체크리스트

- PC 그림 앱을 StrokeSpan이 캡처하도록 선택한 모니터에서 최대화한 뒤, Wi-Fi/USB 각각에서 주석 미러링을 켜고 획이 그려지는지 확인한다.
- 미러링을 끄면 추가 획이 PC로 가지 않는지, 주석을 닫아도 눌림 상태가 남지 않는지 확인한다.
- 스냅숏과 같은 종횡비의 모니터에서 좌표가 어긋나지 않는지 확인한다. 창 모드·다른 모니터·해상도 변경은 이번 베타의 지원 범위가 아니다.
- 일반 펜 모드에서 wet ink가 먼저 보이고 원격 프레임 도착 후 사라지는지 확인한다.
- HEVC 지원 PC/iPad 조합에서 HEVC가 선택되고, 미지원 조합은 H.264/JPEG로 복구되는지 확인한다.
- 인위적 대역폭 제한에서 비트레이트·FPS가 낮아지고 회복 시 복원되는지 확인한다.

## 7. 배포와 롤백

- GitHub Pre-release 게시 후 101의 기존 release-sync가 배포 카탈로그를 갱신한다. 센터 바이너리 교체는 이번 요청 범위에 포함하지 않는다.
- 문제가 있으면 이전 정식/베타 릴리스 자산으로 코드만 되돌린다. DB·계정·세션·서명 키는 건드리지 않는다.
- 주석 미러링은 기존 입력 프로토콜을 사용하므로 구형 호스트와도 동작하지만, 미러링을 켜면 구형 호스트의 활성 앱에도 펜 입력이 들어간다. 베타 안내에 명시한다.

## 8. 주요 위험

- PC 활성 앱이 그림 앱이 아니거나 선택 모니터에서 최대화되지 않았으면 주석이 엉뚱한 위치에 입력될 수 있다. 토글 기본 꺼짐, 확인 창, UI의 최대화 안내로 완화한다.
- 주석 캔버스는 스냅숏 시점의 화면·해상도·모니터를 기준으로 한다. 이후 PC 해상도나 캡처 모니터가 바뀌면 좌표가 어긋날 수 있다.
- PencilKit 보간점과 PC 앱의 보간 방식이 달라 궤적이 완전히 같지 않을 수 있다.
- `force` 정규화는 근사값이며 PC 앱마다 필압 곡선이 다르다.
- 런타임 비트레이트 변경은 하드웨어/MFT 구현에 따라 무시될 수 있다. 이 경우에도 스트림은 유지한다.
- 실기기 검증 전이므로 이번 태그는 정식이 아닌 Pre-release로만 제공한다.