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

/// One atomic replacement of the desktop ink overlay. Used after edits that
/// change or remove existing strokes, so large drawings do not flood the
/// per-point queue.
struct OverlaySnapshot: Encodable {
    struct Stroke: Encodable {
        let style: PenSample.InkStyle?
        /// Flat normalized x, y, pressure triples quantized to 0...65535.
        let points: [UInt16]
    }

    let overlay = "replace"
    let strokes: [Stroke]

    func encoded() async throws -> Data {
        try await Task.detached(priority: .userInitiated) { try JSONEncoder().encode(self) }.value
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

enum Outgoing {
    case sample(PenSample)
    case snapshot(OverlaySnapshot)
}

struct PenQueue {
    private let capacity: Int
    private var items: ArraySlice<Outgoing> = []
    private var desktopCount = 0

    init(capacity: Int = 128) {
        precondition(capacity > 0)
        self.capacity = capacity
    }

    private var lastSample: PenSample? {
        if case .sample(let sample) = items.last { return sample }
        return nil
    }

    // Desktop clicks stay bounded; overlay updates are never silently discarded.
    mutating func enqueue(_ sample: PenSample) -> Bool {
        if let command = sample.overlay {
            if command == .clear || command == .hide {
                items.removeAll {
                    switch $0 {
                    case .snapshot: return true
                    case .sample(let pending): return pending.overlay != nil
                    }
                }
            }
            guard items.count - desktopCount < 65_536 else { return false }
            items.append(.sample(sample))
            return true
        }
        if sample.phase == .move, let last = lastSample,
           last.phase == .move, last.click == sample.click, last.overlay == nil,
           last.style == sample.style {
            if sample.click == .scroll, let a = last.scroll_y, let b = sample.scroll_y {
                var merged = sample
                merged.scroll_y = max(-18, min(18, a + b))
                items[items.endIndex - 1] = .sample(merged)
                return true
            }
            if sample.click == .drag || sample.click == .hover {
                items[items.endIndex - 1] = .sample(sample)
                return true
            }
        }
        if desktopCount == capacity {
            guard let index = items.firstIndex(where: {
                guard case .sample(let pending) = $0 else { return false }
                return pending.overlay == nil && pending.phase == .move
            }) else {
                return sample.phase == .move
            }
            items.remove(at: index)
        } else {
            desktopCount += 1
        }
        items.append(.sample(sample))
        return true
    }

    // The newest complete drawing supersedes older pending overlay output.
    mutating func enqueue(snapshot: OverlaySnapshot) -> Bool {
        items.removeAll {
            switch $0 {
            case .snapshot: return true
            case .sample(let pending): return pending.overlay != nil
            }
        }
        items.append(.snapshot(snapshot))
        return true
    }

    mutating func popOutgoing() -> Outgoing? {
        guard let item = items.popFirst() else { return nil }
        if case .sample(let sample) = item, sample.overlay == nil { desktopCount -= 1 }
        if items.isEmpty { items = [] }
        return item
    }

    mutating func pop() -> PenSample? {
        while let item = popOutgoing() {
            if case .sample(let sample) = item { return sample }
        }
        return nil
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

// PCM1 follows any old inline audio on the ordered video socket.
struct AudioRoute {
    private var split = false
    private var resumed = false

    mutating func accept(dedicated: Bool) -> Bool {
        if dedicated && !resumed { split = true }
        return dedicated == split
    }

    mutating func resumePCM() {
        resumed = true
        split = false
    }
}

struct AudioPacketHeader {
    static let size = 12
    let sampleRate: Double
    let channels: UInt32
    let frames: UInt32
    let isOpus: Bool

    static func matches(_ packet: Data) -> Bool {
        packet.count >= size && (packet.starts(with: "AUD1".utf8) || packet.starts(with: "AUD2".utf8))
    }

    init?(_ packet: Data) {
        guard Self.matches(packet) else { return nil }
        let start = packet.startIndex
        func word(_ offset: Int) -> UInt32 {
            UInt32(packet[start + offset]) | (UInt32(packet[start + offset + 1]) << 8)
        }
        sampleRate = Double(word(4) | (word(6) << 16))
        channels = word(8)
        guard (1...2).contains(channels) else { return nil }
        isOpus = packet[start + 3] == 0x32
        let bytes = packet.count - Self.size
        if isOpus {
            guard word(10) == 2, sampleRate == 48_000, (1...1275).contains(bytes) else { return nil }
            frames = 960
        } else {
            let stride = Int(channels) * 2
            guard word(10) == 1, (8000...192000).contains(sampleRate), bytes > 0,
                  bytes.isMultiple(of: stride), bytes / stride <= Int(sampleRate) / 10 else { return nil }
            frames = UInt32(bytes / stride)
        }
    }
}

struct AudioQueuePolicy {
    private(set) var generation: UInt64 = 0
    private(set) var count = 0
    private var wifi = false
    private var minimum: Int { wifi ? 7 : 3 }
    private var startThreshold = 3
    private var stablePackets = 0

    var shouldStart: Bool { count >= startThreshold }

    mutating func enqueue() -> Bool {
        // Keep room for early arrivals during Wi-Fi recovery (20 ms per packet).
        guard count < (wifi ? 10 : 8) else { return false }
        count += 1
        return true
    }

    mutating func completed(generation: UInt64) {
        guard generation == self.generation, count > 0 else { return }
        count -= 1
        if count == 0 {
            startThreshold = stablePackets >= 100 ? minimum : minimum + 1
            stablePackets = 0
        } else {
            stablePackets = min(100, stablePackets + 1)
            if stablePackets == 100 { startThreshold = minimum }
        }
    }

    mutating func reset(wifi: Bool? = nil) {
        if let wifi { self.wifi = wifi }
        generation &+= 1
        count = 0
        stablePackets = 0
        startThreshold = minimum
    }
}
