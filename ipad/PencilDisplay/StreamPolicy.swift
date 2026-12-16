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

/// Keeps ordinary pen input from drawing on the PC. Only an explicitly
/// activated writing mode may emit live overlay strokes.
struct WritingModePolicy {
    var active = false
    var acceptsPenInput: Bool { active }
    var overlay: PenSample.OverlayCommand? { active ? .stroke : nil }
}

struct PenQueue {
    private let capacity: Int
    private var samples: [PenSample] = []

    init(capacity: Int = 128) {
        precondition(capacity > 0)
        self.capacity = capacity
    }

    // False means even the stroke boundaries and clicks no longer fit.
    mutating func enqueue(_ sample: PenSample) -> Bool {
        if sample.phase == .move, let last = samples.last,
           last.phase == .move, last.click == sample.click, last.overlay == sample.overlay,
           last.style == sample.style {
            if sample.click == .scroll, let a = last.scroll_y, let b = sample.scroll_y {
                var merged = sample
                merged.scroll_y = max(-18, min(18, a + b))
                samples[samples.count - 1] = merged
                return true
            }
            if sample.click == .drag || sample.click == .hover {
                samples[samples.count - 1] = sample
                return true
            }
        }
        if samples.count == capacity {
            guard let index = samples.firstIndex(where: { $0.phase == .move }) else {
                return sample.phase == .move
            }
            samples.remove(at: index)
        }
        samples.append(sample)
        return true
    }

    mutating func pop() -> PenSample? {
        samples.isEmpty ? nil : samples.removeFirst()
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
