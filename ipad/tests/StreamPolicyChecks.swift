import Foundation

@main
struct StreamPolicyChecks {
    static func sample(_ x: Double, _ phase: PenSample.Phase = .move,
                       _ click: PenSample.Click? = nil) -> PenSample {
        PenSample(phase: phase, x: x, y: 0, pressure: x, tilt_x: 0, tilt_y: 0, click: click)
    }

    @MainActor
    static func main() async {
        var route = AudioRoute()
        precondition(route.accept(dedicated: false))
        precondition(route.accept(dedicated: true))
        precondition(!route.accept(dedicated: false))
        route.resumePCM()
        precondition(!route.accept(dedicated: true))
        precondition(route.accept(dedicated: false))
        for click: PenSample.Click? in [nil, .smart] {
            var queue = PenQueue(capacity: 4)
            precondition(queue.enqueue(sample(0, .down, click)))
            for x in [0.1, 0.2, 0.3] { precondition(queue.enqueue(sample(x, .move, click))) }
            precondition(queue.pop()?.phase == .down)
            for x in [0.1, 0.2, 0.3] { precondition(queue.pop()?.pressure == x) }
            precondition(queue.pop() == nil)
        }
        var queue = PenQueue(capacity: 3)
        precondition(queue.enqueue(sample(0, .down)))
        for n in 1...100 { precondition(queue.enqueue(sample(Double(n) / 100))) }
        precondition(queue.enqueue(sample(1, .up)))
        precondition(queue.pop()?.phase == .down)
        precondition(queue.pop()?.x == 1)
        precondition(queue.pop()?.phase == .up)
        precondition(queue.pop() == nil)
        for _ in 0..<3 { precondition(queue.enqueue(sample(0, .down, .left))) }
        precondition(queue.enqueue(sample(0.2)))
        precondition(!queue.enqueue(sample(0, .down, .right)))
        for _ in 0..<3 { precondition(queue.pop()?.click == .left) }
        var wheel = sample(0, .move, .scroll)
        wheel.scroll_y = 10
        precondition(queue.enqueue(wheel) && queue.enqueue(wheel))
        precondition(queue.pop()?.scroll_y == 18 && queue.pop() == nil)

        let inkStyle = PenSample.InkStyle(color: 0xFF0000, width: 0.01, opacity: 1, tool: .pen)
        func ink(_ phase: PenSample.Phase, _ x: Double) -> PenSample {
            PenSample(phase: phase, x: x, y: 0.5, pressure: 0.5,
                      tilt_x: 0, tilt_y: 0, overlay: .stroke, style: inkStyle)
        }
        var burst = PenQueue()
        let burstMoves = 10_000
        precondition(burst.enqueue(ink(.down, 0)))
        for n in 1...burstMoves { precondition(burst.enqueue(ink(.move, Double(n) / Double(burstMoves)))) }
        precondition(burst.enqueue(ink(.up, 1)))
        precondition(burst.pop()?.phase == .down)
        for n in 1...burstMoves {
            let item = burst.pop()
            precondition(item?.overlay == .stroke && item?.phase == .move)
            precondition(item?.x == Double(n) / Double(burstMoves))
        }
        precondition(burst.pop()?.phase == .up && burst.pop() == nil)
        precondition(burst.enqueue(ink(.down, 0)))
        precondition(burst.enqueue(sample(0, .down, .left)))
        precondition(burst.enqueue(ink(.move, 1)))
        precondition(burst.enqueue(.command(.clear)))
        precondition(burst.pop()?.click == .left)
        precondition(burst.pop()?.overlay == .clear && burst.pop() == nil)

        var snapshotStyle = inkStyle
        snapshotStyle.stroke_id = 7
        let snapshot = OverlaySnapshot(strokes: [
            .init(style: snapshotStyle, points: [6554, 13107, 19661, 58982, 52428, 26214]),
        ])
        var superseded = PenQueue(capacity: 2)
        precondition(superseded.enqueue(sample(0, .down, .left)))
        precondition(superseded.enqueue(ink(.down, 0)))
        precondition(superseded.enqueue(snapshot: snapshot))
        guard case .sample(let click) = superseded.popOutgoing() else { fatalError() }
        precondition(click.click == .left)
        guard case .snapshot(let replaced) = superseded.popOutgoing() else { fatalError() }
        precondition(replaced.strokes.count == 1 && replaced.strokes[0].points.count == 6)
        precondition(replaced.strokes[0].style?.stroke_id == 7)
        precondition(superseded.popOutgoing() == nil)
        let large = OverlaySnapshot(strokes: [.init(style: snapshotStyle, points: Array(repeating: 32768, count: 65_537 * 3))])
        let largeData = try! await large.encoded()
        precondition(largeData.count > 1932 && largeData.count < 8 * 1024 * 1024)
        let snapshotData = try! await snapshot.encoded()
        let encodedSnapshot = try! JSONSerialization.jsonObject(with: snapshotData) as! [String: Any]
        precondition(encodedSnapshot["overlay"] as? String == "replace")
        let encodedStrokes = encodedSnapshot["strokes"] as? [[String: Any]]
        let encodedPoints = encodedStrokes?[0]["points"] as? [NSNumber]
        precondition(encodedPoints?.count == 6 && encodedPoints?[0].intValue == 6554)
        let encodedInk = encodedStrokes?[0]["style"] as? [String: Any]
        precondition((encodedInk?["stroke_id"] as? NSNumber)?.intValue == 7)

        precondition(DesktopInput.enabled(writing: false, connected: true))
        precondition(!DesktopInput.enabled(writing: true, connected: true))
        precondition(!DesktopInput.enabled(writing: false, connected: false))
        precondition(!DesktopInput.enabled(writing: true, connected: false))
        var mouse = PencilMouse()
        let start = sample(0, .down, .drag)
        mouse.begin(start)
        precondition(mouse.update(sample(0.002, .move, .drag), width: 1000, height: 600).isEmpty)
        let tap = mouse.update(sample(0.001, .up, .drag), width: 1000, height: 600)
        precondition(tap.count == 1 && tap[0].click == .left && tap[0].phase == .down && tap[0].x == 0)
        precondition(mouse.cancel() == nil && mouse.hold() == nil)
        mouse.begin(start)
        precondition(mouse.cancel() == nil)
        precondition(mouse.update(sample(0, .up, .drag), width: 1000, height: 600).isEmpty)
        mouse.begin(start)
        let drag = mouse.update(sample(0.01, .move, .drag), width: 1000, height: 600)
        precondition(drag.map(\.phase) == [.down, .move] && drag.allSatisfy { $0.click == .drag })
        precondition(mouse.hold() == nil)
        let release = mouse.cancel()
        precondition(release?.phase == .up && release?.x == 0.01 && mouse.cancel() == nil)
        mouse.begin(start)
        precondition(mouse.hold()?.phase == .down)
        let end = mouse.update(sample(0, .up, .drag), width: 1000, height: 600)
        precondition(end.count == 1 && end[0].phase == .up && end[0].click == .drag)
        mouse.begin(start)
        let fast = mouse.update(sample(0.1, .up, .drag), width: 1000, height: 600)
        precondition(fast.map(\.phase) == [.down, .up] && mouse.cancel() == nil)

        func encoded(_ sample: PenSample) -> [String: Any] {
            let data = try! JSONEncoder().encode(sample)
            return try! JSONSerialization.jsonObject(with: data) as! [String: Any]
        }
        precondition(encoded(tap[0])["click"] as? String == "left")
        precondition(encoded(tap[0])["overlay"] == nil)
        precondition(encoded(sample(0.5, .down))["overlay"] == nil)
        let style = PenSample.InkStyle(color: 0xFF0000, width: 0.01, opacity: 1, tool: .marker)
        let overlay = PenSample(phase: .down, x: 0.5, y: 0.5, pressure: 0.5,
                                tilt_x: 0, tilt_y: 0, overlay: .stroke, style: style)
        precondition(encoded(overlay)["overlay"] as? String == "stroke")
        let encodedStyle = encoded(overlay)["style"] as? [String: Any]
        precondition((encodedStyle?["color"] as? NSNumber)?.intValue == 0xFF0000)
        precondition((encodedStyle?["width"] as? NSNumber)?.doubleValue == 0.01)
        precondition((encodedStyle?["opacity"] as? NSNumber)?.doubleValue == 1)
        precondition(encodedStyle?["tool"] as? String == "marker")
        precondition(encoded(.command(.clear))["overlay"] as? String == "clear")
        precondition(encoded(.command(.hide))["overlay"] as? String == "hide")
        var retry = RetryPolicy()
        precondition(retry.target == nil)
        retry.select(.manual("unsaved"))
        let old = retry.generation
        guard case .manual("unsaved") = retry.target else { fatalError() }
        retry.select(.authorized { "fresh" })
        precondition(!retry.accepts(old))
        guard case .authorized(let renew) = retry.target else { fatalError() }
        let link = try! await renew()
        precondition(link == "fresh")
        let authorized = retry.generation
        precondition(retry.accepts(authorized))
        retry.select(nil)
        precondition(!retry.accepts(authorized) && retry.target == nil)

        let opus = Data([65, 85, 68, 50, 128, 187, 0, 0, 2, 0, 2, 0, 252, 255, 254])
        precondition(AudioPacketHeader(opus)?.frames == 960)
        precondition(AudioPacketHeader(opus)?.isOpus == true)
        precondition(AudioPacketHeader(opus.prefix(12)) == nil)
        precondition(AudioPacketHeader(opus + Data(count: 1273)) == nil)
        for index in [3, 4, 8, 10] {
            var invalid = opus
            invalid[index] = 0
            precondition(AudioPacketHeader(invalid) == nil)
        }
        let pcm = Data([65, 85, 68, 49, 68, 172, 0, 0, 1, 0, 1, 0, 42, 0])
        precondition(AudioPacketHeader(pcm)?.frames == 1)
        precondition(AudioPacketHeader(pcm)?.sampleRate == 44_100)
        precondition(AudioPacketHeader(pcm.dropLast()) == nil)
        precondition(AudioPacketHeader((Data([0]) + pcm).dropFirst())?.channels == 1)

        // Start exactly when the player does. A shared Wi-Fi stall delays six packets.
        var startup = AudioQueuePolicy()
        startup.reset(wifi: true)
        while !startup.shouldStart { precondition(startup.enqueue()) }
        for _ in 0..<6 { startup.completed(generation: startup.generation) }
        precondition(startup.count > 0, "120 ms stall drained the playback queue")
        for _ in 0..<7 { precondition(startup.enqueue()) }

        var audio = AudioQueuePolicy()
        audio.reset(wifi: false)
        for _ in 0..<3 { precondition(audio.enqueue()) }
        precondition(audio.shouldStart)
        audio.reset(wifi: true)
        let first = audio.generation
        precondition(!audio.shouldStart)
        for _ in 0..<6 { precondition(audio.enqueue() && !audio.shouldStart) }
        precondition(audio.enqueue() && audio.shouldStart)
        precondition(audio.enqueue())
        // Two packets can arrive early while the render callback is pending.
        precondition(audio.enqueue() && audio.enqueue())
        precondition(!audio.enqueue() && audio.count == 10)
        for _ in 0..<10 { audio.completed(generation: first) }
        precondition(audio.count == 0 && !audio.shouldStart)
        for _ in 0..<7 { precondition(audio.enqueue() && !audio.shouldStart) }
        precondition(audio.enqueue() && audio.shouldStart)
        for _ in 0..<100 {
            audio.completed(generation: first)
            precondition(audio.enqueue())
        }
        audio.completed(generation: first)
        precondition(audio.shouldStart)
        audio.reset()
        let current = audio.generation
        precondition(current != first && audio.count == 0)
        precondition(audio.enqueue())
        audio.completed(generation: first)
        precondition(audio.count == 1)
        audio.completed(generation: current)
        precondition(audio.count == 0)

        // Thirty minutes at 50 Hz: stalls up to 120 ms, then catch-up bursts.
        audio.reset()
        while !audio.shouldStart { precondition(audio.enqueue()) }
        let arrivals = [1, 0, 0, 0, 0, 0, 0, 7, 0, 2]
        for tick in 0..<90_000 {
            for _ in 0..<arrivals[tick % arrivals.count] { precondition(audio.enqueue()) }
            audio.completed(generation: audio.generation)
            precondition((1...7).contains(audio.count))
        }
        precondition(audio.count == 7)

        var delivered: [Int] = []
        let decoder = LatestFrameDecoder<Int>(decode: { Int($0[0]) }) { value, ms in
            precondition(ms >= 0)
            delivered.append(value)
        }
        decoder.submit(Data([1]))
        decoder.submit(Data([2]))
        decoder.submit(Data([3]))
        await decoder.finish()
        precondition(delivered.last == 3 && delivered.count <= 2)
        print("Stream policy checks passed")
    }
}
