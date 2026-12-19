# Annotation PC Mirroring + Adaptive Streaming Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** iPad 주석을 PC 활성 앱의 펜 입력으로 미러링하고, wet ink·HEVC·적응형 전송으로 체감 지연과 혼잡 시 대역폭을 줄인 `v0.5.0-beta.2`를 만든다.

**Architecture:** 주석은 PencilKit 획을 정규화 `PenSample`로 바꿔 기존 Wi-Fi/USB 입력 경로에 태운다. 일반 펜은 로컬 wet ink로 즉시 표시한다. 영상은 HEVC를 우선 협상하고, 기존 `VideoBudget` reduction을 하드웨어 인코더까지 공유해 비트레이트와 프레임률을 낮춘다.

**Tech Stack:** Rust 2024, Swift/SwiftUI/PencilKit/UIKit, Media Foundation, VideoToolbox/ScreenCaptureKit, GitHub Actions.

**Spec:** `docs/superpowers/specs/2026-12-16-annotation-pc-mirror-beta-design.md`

## Global Constraints

- 개발·빌드는 168(`/home1/strokespan-develop`)에서만 한다. 101 운영 소스를 직접 수정하지 않는다.
- iPad 배포 대상은 iPadOS 16이며, `UIUpdateLink`는 `if #available(iOS 18.0, *)`로 감싼다.
- 주석 미러링은 기본 꺼짐이고, 켠 뒤 새로 그린 획만 보낸다. 실행 취소·다시 실행·지우개·전체 지우기는 PC에 반영하지 않는다.
- 주석 좌표는 StrokeSpan이 캡처하도록 선택한 PC 모니터의 정규화 좌표다. PC 앱은 해당 모니터에서 최대화/전체 화면이어야 하며 창 모드·다른 모니터는 지원하지 않는다.
- 주석 캔버스는 현재 PC 프레임의 스냅숏이라 종횡비가 선택 모니터와 같다. x/y 독립 정규화를 사용하고 별도 letterbox 보정은 하지 않는다.
- 주석은 기존 `PenSample` JSON을 사용한다. 새 프로토콜 필드를 추가하지 않고 각 메시지를 512바이트 이하로 유지한다.
- 예측 터치는 로컬 wet ink에만 사용하고 PC로 전송하지 않는다.
- 모든 Rust 변경은 `cargo fmt --all -- --check`, `cargo clippy --locked --workspace --all-targets -- -D warnings`, `cargo test --locked --workspace -- --test-threads=1`을 통과해야 한다.
- 버전은 `0.5.0-beta.2`, iPad `CFBundleVersion`은 `20`이다.

## Review Focus

- 미러링 도중 획을 지우거나 되돌린 뒤 새 획을 그려도 PC에 중복·누락·눌림 잔류가 없어야 한다.
- 주석 스냅숏과 같은 종횡비의 선택 모니터에서 좌표가 정확히 매핑돼야 하며, 창 모드·다른 모니터는 지원하지 않는다는 안내가 UI에 있어야 한다.
- 미러링을 끄거나 주석을 닫을 때 활성 획의 `up`이 반드시 전송돼야 한다.
- 예측 터치가 `send` 클로저로 전달되면 안 된다.
- 혼잡 시 하드웨어 영상에서 참조가 깨진 P-frame을 임의 폐기하면 안 된다. 비트레이트/프레임률만 낮춘다.
- HEVC 미지원 피어와 구형 호스트는 기존 H.264/JPEG 경로로 계속 동작해야 한다.

---

### Task 1: 순수 Swift 주석 미러 상태 머신

**Files:**
- Create: `ipad/PencilDisplay/AnnotationMirror.swift`
- Create: `ipad/tests/AnnotationChecks.swift`
- Modify: `.github/workflows/ci.yml` (macOS Swift 검사 목록에 추가)

**Interfaces:**
- Consumes: `PenSample` (`ipad/PencilDisplay/StreamPolicy.swift`)
- Produces:
  - `AnnotationMirrorPoint(x: Double, y: Double, force: Double)`
  - `AnnotationStroke(id: UUID, points: [AnnotationMirrorPoint])`
  - `AnnotationMirror.seed(strokes: [AnnotationStroke])`
  - `AnnotationMirror.update(strokes: [AnnotationStroke], canvasWidth: Double, canvasHeight: Double) -> [PenSample]`
  - `AnnotationMirror.finish(canvasWidth: Double, canvasHeight: Double) -> [PenSample]`
  - `AnnotationMirror.reset()`

- [ ] **Step 1: 실패하는 Swift 검사 작성**

`ipad/tests/AnnotationChecks.swift`에 `@main struct AnnotationChecks`를 만들고 다음을 검증한다.

```swift
let first = AnnotationStroke(id: UUID(), points: [
    AnnotationMirrorPoint(x: 0, y: 0, force: 1),
    AnnotationMirrorPoint(x: 100, y: 50, force: 1),
    AnnotationMirrorPoint(x: 200, y: 100, force: 1),
])
var mirror = AnnotationMirror()
mirror.seed(strokes: [])
let downMoves = mirror.update(strokes: [first], canvasWidth: 200, canvasHeight: 100)
precondition(downMoves.map(\.phase) == [.down, .move, .move])
precondition(downMoves[0].x == 0 && downMoves[0].y == 0)
precondition(downMoves[1].x == 0.5 && downMoves[1].y == 0.5)
precondition(downMoves[2].x == 1 && downMoves[2].y == 1)
precondition(downMoves.allSatisfy { $0.pressure == 0.5 })
let up = mirror.finish(canvasWidth: 200, canvasHeight: 100)
precondition(up.map(\.phase) == [.up] && up[0].pressure == 0)

let wide = AnnotationStroke(id: UUID(), points: [
    AnnotationMirrorPoint(x: 800, y: 450, force: 1),
    AnnotationMirrorPoint(x: 1600, y: 900, force: 1),
])
var wideMirror = AnnotationMirror()
wideMirror.seed(strokes: [])
let wideSamples = wideMirror.update(strokes: [wide], canvasWidth: 1600, canvasHeight: 900)
precondition(wideSamples[0].x == 0.5 && wideSamples[0].y == 0.5)
precondition(wideSamples[1].x == 1 && wideSamples[1].y == 1)
```

추가 검사:

- `seed(strokes: [first])` 후 같은 획을 `update`하면 아무 샘플도 나오지 않는다.
- 첫 획 뒤 둘째 획을 추가하면 `up`이 새 획의 `down`보다 먼저 나온다.
- 획을 제거한 뒤 `update`하면 기존 획을 다시 보내지 않고, 이후 새 UUID 획은 정상 전송한다.
- 제거했던 같은 UUID 획을 다시 넣으면 재전송하지 않는다.
- 캔버스 밖 좌표와 `force: 10`은 `0...1`로 제한한다.

- [ ] **Step 2: 검사가 실패하는지 확인**

macOS에서 실행:

```sh
swiftc -parse-as-library ipad/PencilDisplay/StreamPolicy.swift \
  ipad/PencilDisplay/AnnotationMirror.swift \
  ipad/tests/AnnotationChecks.swift -o /tmp/annotation-checks
/tmp/annotation-checks
```

Expected: `AnnotationMirror`가 없어 컴파일 실패.

- [ ] **Step 3: 최소 구현 작성**

`AnnotationMirror.swift`는 Foundation만 사용한다. `CGPoint`/`CGSize` 대신 `Double` 좌표를 써 Linux Swift에서도 검사할 수 있게 한다.

핵심 상태:

```swift
private var knownIDs: [UUID] = []
private var seenIDs = Set<UUID>()
private var activeID: UUID?
private var pointCount = 0
private var lastPoint: AnnotationMirrorPoint?
```

동작 규칙:

- `seed`는 현재 획 ID를 `knownIDs`와 `seenIDs`에 넣고 활성 상태를 초기화한다.
- `update`는 마지막 획이 기존 ID이고 새 점만 늘었으면 새 점만 `move`로 낸다.
- 새 UUID가 정확히 하나 append되면 이전 활성 획의 `up`을 낸 뒤 새 획의 `down`/`move`를 낸다.
- 획 제거·순서 변경·다시 실행은 활성 `up`만 내고 상태를 재설정하며 기존 획을 재전송하지 않는다.
- `finish`는 활성 획의 마지막 점으로 `up`을 내고 활성 상태만 끝낸다.

- [ ] **Step 4: 검사 통과 확인**

Step 2와 같은 명령을 실행한다. Expected: `Annotation checks passed`.

- [ ] **Step 5: CI에 검사 추가 및 커밋**

`.github/workflows/ci.yml`의 macOS Swift 검사에 다음을 추가한다.

```sh
swiftc -parse-as-library ipad/PencilDisplay/StreamPolicy.swift \
  ipad/PencilDisplay/AnnotationMirror.swift \
  ipad/tests/AnnotationChecks.swift -o "$RUNNER_TEMP/annotation-checks"
"$RUNNER_TEMP/annotation-checks"
```

```sh
git add ipad/PencilDisplay/AnnotationMirror.swift ipad/tests/AnnotationChecks.swift .github/workflows/ci.yml
git commit -m "feat(ipad): add annotation mirror state machine"
```

### Task 2: 주석 캔버스와 PC 미러링 토글 연결

**Files:**
- Modify: `ipad/PencilDisplay/AnnotationCanvas.swift`
- Modify: `ipad/PencilDisplay/PencilDisplayApp.swift` (`DisplayScreen`의 `@AppStorage`, `AnnotationCanvas` 호출부)

**Interfaces:**
- Consumes: Task 1의 `AnnotationMirror`, `AnnotationStroke`, `AnnotationMirrorPoint`; 기존 `DisplayConnection.send(_:)`, `USBConnection.send(_:)`.
- Produces: `AnnotationCanvas(frame:send:mirrorToPC:onClose:)`, `send: (PenSample) -> Void`, `mirrorToPC: Binding<Bool>`.

- [ ] **Step 1: `AnnotationCanvas` 인터페이스 변경**

```swift
struct AnnotationCanvas: UIViewControllerRepresentable {
    let frame: UIImage
    let send: (PenSample) -> Void
    @Binding var mirrorToPC: Bool
    let onClose: () -> Void
    // ...
}
```

`AnnotationController`에 `send`, `mirrorToPC`, `mirror = AnnotationMirror()`를 추가하고 `updateUIViewController`에서 갱신한다.

- [ ] **Step 2: 주석 툴바에 미러링 토글 추가**

`AnnotationController`의 툴바에 `PC 미러링: 꺼짐/켜짐` 버튼을 추가한다. 상태를 바꾸면:

- 켤 때: `선택한 PC 모니터의 최대화된 앱에 펜 입력으로 그립니다. 창 모드/다른 모니터는 지원하지 않습니다.`라는 확인 alert를 표시하고, 승인하면 `mirror.seed(strokes: currentStrokes())` 후 `mirrorToPC = true`.
- 거부하면 토글을 되돌린다.
- 끌 때: `mirror.finish(...)`로 활성 `up`을 보낸 뒤 `mirror.reset()`.

상태 라벨에는 `PC 미러링 중 · 선택 모니터의 최대화된 앱에 전송 · 실행 취소/지우개는 iPad에만 적용`을 표시한다.

- [ ] **Step 3: `PKCanvasViewDelegate` 구현**

`viewDidLoad`에서 `canvas.delegate = self`를 설정한다.

```swift
func canvasViewDidBeginUsingTool(_ canvasView: PKCanvasView) {
    guard mirrorToPC else { return }
    for sample in mirror.finish(canvasWidth: canvasView.bounds.width,
                                canvasHeight: canvasView.bounds.height) {
        send(sample)
    }
}

func canvasViewDrawingDidChange(_ canvasView: PKCanvasView) {
    guard mirrorToPC else { return }
    for sample in mirror.update(strokes: currentStrokes(),
                                canvasWidth: canvasView.bounds.width,
                                canvasHeight: canvasView.bounds.height) {
        send(sample)
    }
}

func canvasViewDidEndUsingTool(_ canvasView: PKCanvasView) {
    guard mirrorToPC else { return }
    for sample in mirror.finish(canvasWidth: canvasView.bounds.width,
                                canvasHeight: canvasView.bounds.height) {
        send(sample)
    }
}
```

`currentStrokes()`는 `canvas.drawing.strokes`를 `stroke.path.interpolatedPoints(by: .distance(2))`로 샘플링하고 `point.location.applying(stroke.transform)`를 적용한다. `force`는 `Double(point.force)`로 전달한다.

- [ ] **Step 4: 닫기·토글 해제 시 눌림 정리**

`closeCanvas()`와 `mirrorToPC`가 false로 바뀔 때 `mirror.finish(...)`를 먼저 전송한다. `onClose` 호출 후에는 추가 전송하지 않는다.

- [ ] **Step 5: `DisplayScreen` 연결**

```swift
@AppStorage("annotationMirrorToPC") private var mirrorAnnotations = false
// ...
AnnotationCanvas(
    frame: snapshot,
    send: { sample in
        if usb.active { usb.send(sample) } else { connection.send(sample) }
    },
    mirrorToPC: $mirrorAnnotations
) { self.snapshot = nil }
```

- [ ] **Step 6: 문법·빌드 확인 및 커밋**

macOS에서 `swiftc -frontend -parse`로 두 파일의 문법을 확인하고, iPad Xcode 빌드는 CI에 맡긴다.

```sh
git add ipad/PencilDisplay/AnnotationCanvas.swift ipad/PencilDisplay/PencilDisplayApp.swift
git commit -m "feat(ipad): mirror annotation strokes to PC pen input"
```

### Task 3: 일반 펜 모드 wet ink와 예측 터치

**Files:**
- Create: `ipad/PencilDisplay/WetInk.swift`
- Create: `ipad/tests/WetInkChecks.swift`
- Modify: `ipad/PencilDisplay/PencilSurface.swift`
- Modify: `.github/workflows/ci.yml` (WetInk 검사 추가)

**Interfaces:**
- Produces:

```swift
struct WetInkPoint: Equatable { var x: Double; var y: Double }
struct WetInkState {
    private(set) var actual: [WetInkPoint] = []
    private(set) var predicted: [WetInkPoint] = []
    private(set) var visible = false
    mutating func begin(at point: WetInkPoint)
    mutating func appendActual(_ point: WetInkPoint)
    mutating func setPredicted(_ points: [WetInkPoint])
    mutating func finish()
    mutating func clear()
    var renderedPoints: [WetInkPoint] { get }
}
```

- [ ] **Step 1: 실패하는 WetInk 검사 작성**

검증 항목:

- `begin` 후 `visible == true`, `renderedPoints == [point]`.
- `appendActual`은 predicted를 유지한 채 실제 점만 추가한다.
- `setPredicted`는 `renderedPoints` 끝에 predicted를 붙이지만 `actual`은 바꾸지 않는다.
- `finish`는 predicted를 비우고 actual은 유지한다.
- `clear`는 actual/predicted를 모두 비우고 `visible == false`로 만든다.

- [ ] **Step 2: 실패 확인 후 최소 구현**

Linux/macOS에서:

```sh
swiftc -parse-as-library ipad/PencilDisplay/WetInk.swift ipad/tests/WetInkChecks.swift -o /tmp/wet-ink-checks
/tmp/wet-ink-checks
```

Expected: сначала `WetInkState` 없음으로 실패, 구현 후 `WetInk checks passed`.

- [ ] **Step 3: `PencilView`에 wet ink 레이어 연결**

`PencilSurface.swift`에 다음을 추가한다.

- `wetInk = CAShapeLayer()`: `fillColor = nil`, round cap/join, `isHidden = true`.
- `wetState = WetInkState()`, `wetAwaitingFrame = false`, `wetFadeWorkItem`.
- `init`에서 레이어 추가, `layoutSubviews`에서 `wetInk.frame = bounds`.
- `touchesBegan`: `mode != .tap && !erasing`일 때 `wetState.begin(at:)`, `wetAwaitingFrame = false`, 레이어 표시.
- `touchesMoved`: coalesced 점을 `publish`와 `wetState.appendActual`에 각각 전달한 뒤, `event?.predictedTouches(for: touch)`의 위치로 `setPredicted` 호출. **예측 점은 `publish`에 전달하지 않는다.**
- `touchesEnded`: 실제 점을 추가하고 `wetState.finish()`, `wetAwaitingFrame = true`, 500ms fallback 제거 작업 예약.
- `display(_:)`: `wetAwaitingFrame`이면 wet ink 제거.
- `releasePencil`, `touchesCancelled`, 모드 변경, `erasing` 변경 시 `clearWetInk()`.
- `updateWetPath()`는 `wetState.renderedPoints`로 `UIBezierPath`를 만들고 `wetInk.path`에 넣는다. 선 굵기는 `2 + 4 * lastPressure`로 제한한다.

- [ ] **Step 4: iPadOS 18 저지연 이벤트 요청**

`PencilView`에 `private var updateLink: AnyObject?`를 추가하고 `didMoveToWindow`에서 다음을 수행한다.

```swift
if #available(iOS 18.0, *) {
    if window != nil, updateLink == nil {
        let link = UIUpdateLink(view: self)
        link.wantsLowLatencyEventDispatch = true
        link.isEnabled = true
        updateLink = link
    } else if window == nil {
        (updateLink as? UIUpdateLink)?.isEnabled = false
        updateLink = nil
    }
}
```

- [ ] **Step 5: 검사·문법 확인 및 커밋**

WetInk 검사와 `swiftc -frontend -parse ipad/PencilDisplay/PencilSurface.swift`를 실행한다.

```sh
git add ipad/PencilDisplay/WetInk.swift ipad/tests/WetInkChecks.swift ipad/PencilDisplay/PencilSurface.swift .github/workflows/ci.yml
git commit -m "feat(ipad): add local wet ink and predicted touches"
```

### Task 4: HEVC 우선 협상

**Files:**
- Modify: `src/video/mod.rs`
- Modify: `tests/video.rs`

**Interfaces:**
- Produces: `video::select(peer, local)`가 양쪽이 HEVC를 지원하면 `Some(Codec::Hevc)`를 반환.

- [ ] **Step 1: 실패하는 테스트로 기대값 변경**

`tests/video.rs`의 기존 `select` 기대값을 다음으로 바꾼다.

```rust
assert_eq!(
    select(&[Codec::Hevc, Codec::H264], &[Codec::H264, Codec::Hevc]),
    Some(Codec::Hevc)
);
assert_eq!(select(&[Codec::H264], &[Codec::H264, Codec::Hevc]), Some(Codec::H264));
assert_eq!(select(&[Codec::Hevc], &[Codec::H264]), None);
```

- [ ] **Step 2: 실패 확인**

168에서 `cargo test --locked --test video` 실행. Expected: 기존 H.264 우선 구현 때문에 첫 assert 실패.

- [ ] **Step 3: 우선순위 변경**

```rust
[Codec::Hevc, Codec::H264]
    .into_iter()
    .find(|c| peer.contains(c) && local.contains(c))
```

- [ ] **Step 4: 통과 확인 및 커밋**

`cargo test --locked --test video` 통과 확인.

```sh
git add src/video/mod.rs tests/video.rs
git commit -m "feat(video): prefer HEVC when both peers support it"
```

### Task 5: 혼잡 시 비트레이트·프레임률 적응

**Files:**
- Modify: `src/video/mod.rs`
- Modify: `src/video/native.rs`
- Modify: `src/video/windows_mf.cpp`
- Modify: `src/video/macos_vt.m`
- Modify: `src/session.rs`
- Modify: `src/usb_runtime.rs`
- Modify: `tests/video.rs`
- Modify: `tests/session.rs` 또는 `src/session.rs` 내부 테스트

**Interfaces:**
- Produces:
  - `video::congested_bitrate(base: u32, reduction: u8) -> u32`
  - `session::congested_interval(interval: Duration, pressure: u8) -> Duration`
  - `Encoder::set_congestion(&mut self, reduction: u8) -> Result<()>` (기본 no-op)
  - `Control::stream(&self, encoder, codec, tx, reduction: Arc<AtomicU8>, interval: Duration)`

- [ ] **Step 1: 실패하는 순수 로직 테스트 작성**

`tests/video.rs`:

```rust
use pencil_display::video::congested_bitrate;
#[test]
fn congestion_reduces_bitrate_to_sixty_percent() {
    assert_eq!(congested_bitrate(20_000_000, 0), 20_000_000);
    assert_eq!(congested_bitrate(20_000_000, 5), 18_000_000);
    assert_eq!(congested_bitrate(20_000_000, 20), 12_000_000);
    assert_eq!(congested_bitrate(20_000_000, 255), 12_000_000);
}
```

`src/session.rs` 내부 테스트:

```rust
#[test]
fn congestion_stretches_capture_interval() {
    assert_eq!(congested_interval(Duration::from_millis(20), 0), Duration::from_millis(20));
    assert_eq!(congested_interval(Duration::from_millis(20), 10), Duration::from_millis(30));
    assert_eq!(congested_interval(Duration::from_millis(20), 20), Duration::from_millis(40));
}

#[test]
fn budget_reduction_is_shared() {
    let mut budget = VideoBudget::new(Duration::from_millis(10));
    let reduction = budget.reduction.clone();
    for _ in 0..3 { budget.record(Duration::from_millis(20)); }
    assert_eq!(reduction.load(Ordering::Relaxed), 5);
}
```

- [ ] **Step 2: 실패 확인**

168에서 `cargo test --locked --test video --test session` 실행. Expected: 새 함수/메서드가 없어 컴파일 실패.

- [ ] **Step 3: 순수 함수와 트레이트 구현**

`src/video/mod.rs`:

```rust
pub fn congested_bitrate(base: u32, reduction: u8) -> u32 {
    let reduction = u32::from(reduction.min(20));
    let factor = 100 - reduction * 2;
    (u64::from(base) * u64::from(factor) / 100) as u32
}

pub trait Encoder {
    fn next(&mut self, force_idr: bool) -> Result<Option<Vec<u8>>>;
    fn set_congestion(&mut self, _reduction: u8) -> Result<()> { Ok(()) }
}
```

`src/session.rs`:

```rust
fn congested_interval(interval: Duration, pressure: u8) -> Duration {
    interval * (20 + u32::from(pressure.min(20))) / 20
}
```

- [ ] **Step 4: `Control::stream`에 적응 로직 연결**

`Control::stream` 시그니처에 `reduction: Arc<AtomicU8>`와 `interval: Duration`을 추가한다.

루프마다:

```rust
let level = reduction.load(Ordering::Relaxed);
if level != last_level {
    let _ = encoder.set_congestion(level);
    last_level = level;
}
if level > 0 {
    std::thread::sleep(interval * u32::from(level) / 20);
}
```

`Workers::start`에서 `budget.reduction.clone()`과 `interval`을 `commands.stream(...)`에 전달한다.

- [ ] **Step 5: 네이티브 인코더에 비트레이트 조정 추가**

`src/video/native.rs`:

```rust
struct Native {
    ctx: NonNull<c_void>,
    base_bitrate: u32,
    reduction: u8,
}

impl Encoder for Native {
    // next(...) 기존 유지
    fn set_congestion(&mut self, reduction: u8) -> Result<()> {
        if reduction == self.reduction { return Ok(()); }
        self.reduction = reduction;
        let bitrate = super::congested_bitrate(self.base_bitrate, reduction);
        unsafe { ss_set_bitrate(self.ctx.as_ptr(), bitrate) };
        Ok(())
    }
}
```

FFI에 `fn ss_set_bitrate(ctx: *mut c_void, bitrate: u32);`를 추가한다.

- Windows `windows_mf.cpp`: `ss_set_bitrate`를 추가하고 `CODECAPI_AVEncCommonMeanBitRate`를 설정한다. 실패는 무시한다.
- macOS `macos_vt.m`: `ss_set_bitrate`를 추가하고 `VTSessionSetProperties`로 `AverageBitRate`를 갱신한다.
- macOS `ss_open`은 먼저 `EnableLowLatencyRateControl`을 포함한 사양으로 인코더를 만들고, 실패하면 기존 하드웨어 전용 사양으로 재시도한다.

- [ ] **Step 6: JPEG와 하드웨어 예산 기록 연결**

- `capture_frames`에서 `capture.reduce_quality(pressure)`와 별개로 `congested_interval(interval, pressure)`를 사용한다.
- `stream_until`과 `usb_runtime`의 `Some(packet) = compressed.recv()` 분기에서도 `video = true`로 설정해 하드웨어 영상이 `VideoBudget`에 기록되게 한다.
- USB는 기존 `budget.record(...)`, Wi-Fi는 `budget.record_wifi(...)`를 유지한다.

- [ ] **Step 7: 테스트·포맷·커밋**

```sh
cargo fmt --all
cargo test --locked --test video --test session
```

Expected: 모든 테스트 통과. Windows/macOS 네이티브 코드는 CI에서 컴파일한다.

```sh
git add src/video/mod.rs src/video/native.rs src/video/windows_mf.cpp src/video/macos_vt.m src/session.rs src/usb_runtime.rs tests/video.rs tests/session.rs
git commit -m "feat(video): adapt bitrate and frame rate to congestion"
```

### Task 6: 버전·문서·프리릴리스 워크플로

**Files:**
- Modify: `Cargo.toml`, `Cargo.lock`, `ipad/PencilDisplay/Info.plist`
- Modify: `.github/workflows/release.yml`
- Modify: `CHANGELOG.md`, `README.md`, `docs/wiki/Architecture-and-Protocol.md`

**Interfaces:**
- Produces: `v0.5.0-beta.2` 태그가 GitHub Pre-release를 만들고, 안정 태그는 기존처럼 정식 릴리스를 만든다.

- [ ] **Step 1: 버전 갱신**

- `Cargo.toml`: `version = "0.5.0-beta.2"`
- `ipad/PencilDisplay/Info.plist`: `CFBundleVersion = 20` (`CFBundleShortVersionString`은 `0.5.0` 유지)
- 168에서 `cargo check --locked --workspace`로 `Cargo.lock`의 루트 패키지 버전을 갱신한다.

- [ ] **Step 2: 프리릴리스 게시 조건 수정**

`.github/workflows/release.yml`의 `publish` job:

```yaml
if: startsWith(github.ref, 'refs/tags/v')
```

`softprops/action-gh-release@v2`에 다음을 추가한다.

```yaml
prerelease: ${{ contains(github.ref_name, '-') }}
```

- [ ] **Step 3: 문서 갱신**

- `CHANGELOG.md`: `v0.5.0-beta.2` 항목 추가.
- `README.md`: 베타 버전/빌드 표기를 갱신하고 주석 미러링 설명을 추가.
- `docs/wiki/Architecture-and-Protocol.md`: 하드웨어 H.264/HEVC, 적응형 전송, 주석 미러링의 PC 활성 앱 의존성과 로컬 전용 지우개/실행 취소를 명시.

- [ ] **Step 4: 검증 및 커밋**

```sh
cargo fmt --all -- --check
cargo clippy --locked --workspace --all-targets -- -D warnings
cargo test --locked --workspace -- --test-threads=1
python3 -m py_compile scripts/verify-release.py
```

```sh
git add Cargo.toml Cargo.lock ipad/PencilDisplay/Info.plist .github/workflows/release.yml CHANGELOG.md README.md docs/wiki/Architecture-and-Protocol.md
git commit -m "chore(release): prepare v0.5.0-beta.2"
```

### Task 7: 통합 검증과 베타 릴리스

**Files:**
- 변경 없음. 검증·병합·태그·릴리스만 수행.

- [ ] **Step 1: 브랜치 전체 검증**

168에서 실행:

```sh
cargo fmt --all -- --check
cargo clippy --locked --workspace --all-targets -- -D warnings
cargo test --locked --workspace -- --test-threads=1
```

macOS Swift 순수 검사는 CI 결과로 확인한다. Expected: 모두 통과.

- [ ] **Step 2: 푸시 및 PR 생성**

```sh
git push -u origin feat/annotation-pc-mirror
gh pr create --base develop --head feat/annotation-pc-mirror \
  --title "feat: mirror iPad annotations and adapt streaming" \
  --body "Implements annotation-to-PC pen mirroring, wet ink, HEVC preference, and congestion adaptation."
```

- [ ] **Step 3: CI 통과 후 `develop` 병합**

`gh pr checks --watch`로 Ubuntu/Windows/macOS Rust 검사와 iPad IPA 빌드를 확인한 뒤 병합한다.

```sh
gh pr merge --merge --delete-branch
```

- [ ] **Step 4: 베타 태그 푸시**

168의 `develop`을 최신화하고 태그를 만든다.

```sh
git switch develop
git pull --ff-only origin develop
git tag -a v0.5.0-beta.2 -m "StrokeSpan v0.5.0-beta.2"
git push origin v0.5.0-beta.2
```

- [ ] **Step 5: 프리릴리스와 자산 검증**

`gh run watch`로 Release 워크플로를 확인하고 다음을 검증한다.

```sh
gh release view v0.5.0-beta.2 --json isPrerelease,assets,tagName
mkdir -p /tmp/strokespan-beta2 && cd /tmp/strokespan-beta2
gh release download v0.5.0-beta.2 --pattern '*'
sha256sum -c SHA256SUMS.txt
python3 /home1/strokespan-develop/scripts/verify-release.py .
```

Expected: `isPrerelease: true`, 네 플랫폼 자산과 `SHA256SUMS.txt`가 있고 체크섬·패키지 검증 통과.

실기기 확인 항목:

- PC 그림 앱을 StrokeSpan이 캡처하도록 선택한 모니터에서 최대화한다.
- Wi-Fi/USB 각각에서 주석 미러링을 켜고 획이 그려지는지 확인한다.
- 미러링을 끄면 추가 획이 PC로 가지 않는지, 주석을 닫아도 눌림 상태가 남지 않는지 확인한다.
- 스냅숏과 같은 종횡비의 모니터에서 좌표가 어긋나지 않는지 확인한다. 창 모드·다른 모니터·해상도 변경은 지원하지 않는다.

- [ ] **Step 6: 101 배포 카탈로그 확인**

101에서 읽기 전용으로 release-sync 결과만 확인한다.

```sh
systemctl status strokespan-release-sync.timer --no-pager
journalctl -u strokespan-release-sync.service -n 30 --no-pager
cat /home1/strokespan/data/releases/release.json
```

Expected: 최신 베타가 카탈로그에 반영된다. 센터 바이너리 교체나 서비스 재시작은 하지 않는다.

- [ ] **Step 7: 결과 보고**

릴리스 URL, 태그/커밋, 자산 해시, CI 결과를 보고하고 실기기에서 확인할 항목을 명시한다.