import Foundation

struct PenSample: Encodable {
    enum Phase: String, Encodable { case down, move, up }
    enum Click: String, Encodable { case left, right, drag, smart, scroll, hover, eraser }
    enum OverlayCommand: String, Encodable { case stroke, clear, hide }
    enum InkTool: String, Encodable { case pen, pencil, marker }

    struct InkStyle: Encodable, Equatable {
        var color: UInt32
        var width: Double
        var opacity: Double
        var tool: InkTool
        var stroke_id: UInt64? = nil
    }

    var phase: Phase
    let x: Double
    let y: Double
    var pressure: Double
    let tilt_x: Double
    let tilt_y: Double
    /// Present for clicks, drag, smart auto-switch strokes, or wheel scroll.
    var click: Click? = nil
    /// Vertical wheel scroll notches (+ up, - down) for `.scroll`.
    var scroll_y: Double? = nil
    /// Live writing-mode command. Omitted for ordinary mouse/pen input.
    var overlay: OverlayCommand? = nil
    /// Live writing ink appearance. Omitted for legacy blue strokes.
    var style: InkStyle? = nil

    static func command(_ overlay: OverlayCommand) -> PenSample {
        PenSample(phase: .up, x: 0, y: 0, pressure: 0, tilt_x: 0, tilt_y: 0, overlay: overlay)
    }
}

/// PencilKit owns Write contacts. Only the live desktop accepts routed input.
enum DesktopInput {
    static func enabled(writing: Bool, connected: Bool) -> Bool {
        connected && !writing
    }
}

/// Mouse mode only. Keep small Pencil movements from turning a button tap
/// into a selection or drag, especially on a high-resolution desktop.
struct PencilMouse {
    private var pending: PenSample?
    private var dragging: PenSample?

    mutating func begin(_ point: PenSample) {
        pending = point
    }

    mutating func hold() -> PenSample? {
        guard let start = pending else { return nil }
        pending = nil
        dragging = start
        return start
    }

    mutating func update(_ point: PenSample, width: Double, height: Double) -> [PenSample] {
        var output = [PenSample]()
        if var start = pending {
            let distance = hypot((point.x - start.x) * width, (point.y - start.y) * height)
            if distance < 4 {
                guard point.phase == .up else { return [] }
                pending = nil
                start.click = .left
                return [start]
            }
            if let down = hold() { output.append(down) }
        }
        guard dragging != nil else { return [] }
        dragging = point.phase == .up ? nil : point
        output.append(point)
        return output
    }

    mutating func cancel() -> PenSample? {
        pending = nil
        guard var last = dragging else { return nil }
        dragging = nil
        last.phase = .up
        return last
    }
}

struct PenQueue {
    private let capacity: Int
    private var samples: ArraySlice<PenSample> = []
    private var desktopCount = 0

    init(capacity: Int = 128) {
        precondition(capacity > 0)
        self.capacity = capacity
    }

    // A clear supersedes pending ink, but must never cancel a desktop click or release.
    mutating func enqueue(_ sample: PenSample) -> Bool {
        if let command = sample.overlay {
            if command == .clear || command == .hide {
                samples.removeAll { $0.overlay != nil }
            }
            // Bound stalled connections without silently discarding part of a drawing.
            guard samples.count - desktopCount < 65_536 else { return false }
            samples.append(sample)
            return true
        }
        if sample.phase == .move, let last = samples.last,
           last.phase == .move, last.click == sample.click, last.overlay == sample.overlay,
           last.style == sample.style {
            if sample.click == .scroll, let a = last.scroll_y, let b = sample.scroll_y {
                var merged = sample
                merged.scroll_y = max(-18, min(18, a + b))
                samples[samples.endIndex - 1] = merged
                return true
            }
            if sample.click == .drag || sample.click == .hover {
                samples[samples.endIndex - 1] = sample
                return true
            }
        }
        if desktopCount == capacity {
            guard let index = samples.firstIndex(where: { $0.overlay == nil && $0.phase == .move }) else {
                return sample.phase == .move
            }
            samples.remove(at: index)
        } else {
            desktopCount += 1
        }
        samples.append(sample)
        return true
    }

    mutating func pop() -> PenSample? {
        guard let sample = samples.popFirst() else { return nil }
        if sample.overlay == nil { desktopCount -= 1 }
        if samples.isEmpty { samples = [] }
        return sample
    }
}

struct RetryPolicy {
    enum Target {
        case manual(String)
        case authorized(@MainActor () async throws -> String)
    }

    private(set) var generation: UInt64 = 0
    private(set) var target: Target?

    mutating func select(_ target: Target?) {
        generation &+= 1
        self.target = target
    }

    func accepts(_ generation: UInt64) -> Bool {
        self.generation == generation && !Task.isCancelled
    }
}

// One decode in flight and one replaceable compressed frame. Await delivery so
// a slow main thread cannot accumulate a second queue of expanded images.
final class LatestFrameDecoder<Output: Sendable> {
    private let input: AsyncStream<Data>.Continuation
    private let worker: Task<Void, Never>

    init(decode: @escaping @Sendable (Data) -> Output,
         deliver: @escaping @MainActor @Sendable (Output, Int) -> Void) {
        let (frames, continuation) = AsyncStream<Data>.makeStream(bufferingPolicy: .bufferingNewest(1))
        input = continuation
        worker = Task.detached(priority: .userInitiated) {
            for await data in frames {
                guard !Task.isCancelled else { return }
                let start = ProcessInfo.processInfo.systemUptime
                let output = decode(data)
                let ms = Int(((ProcessInfo.processInfo.systemUptime - start) * 1000).rounded())
                guard !Task.isCancelled else { return }
                await deliver(output, ms)
            }
        }
    }

    func submit(_ frame: Data) { input.yield(frame) }

    func finish() async {
        input.finish()
        await worker.value
    }

    deinit {
        input.finish()
        worker.cancel()
    }
}

struct AudioQueuePolicy {
    private(set) var generation: UInt64 = 0
    private(set) var count = 0
    private var startThreshold = 3

    var shouldStart: Bool { count >= startThreshold }

    mutating func enqueue() -> Bool {
        guard count < 5 else { return false }
        count += 1
        return true
    }

    mutating func completed(generation: UInt64) {
        guard generation == self.generation, count > 0 else { return }
        count -= 1
        if count == 0 { startThreshold = 4 }
    }

    mutating func reset() {
        generation &+= 1
        count = 0
        startThreshold = 3
    }
}
