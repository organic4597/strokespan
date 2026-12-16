import Foundation

@main
struct StreamPolicyChecks {
    static func sample(_ x: Double, _ phase: PenSample.Phase = .move,
                       _ click: PenSample.Click? = nil) -> PenSample {
        PenSample(phase: phase, x: x, y: 0, pressure: x, tilt_x: 0, tilt_y: 0, click: click)
    }

    @MainActor
    static func main() async {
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

        var policy = WritingModePolicy()
        precondition(!policy.acceptsPenInput && policy.overlay == nil)
        policy.active = true
        precondition(policy.acceptsPenInput && policy.overlay == .stroke)
        policy.active = false
        precondition(!policy.acceptsPenInput && policy.overlay == nil)

        func encoded(_ sample: PenSample) -> [String: Any] {
            let data = try! JSONEncoder().encode(sample)
            return try! JSONSerialization.jsonObject(with: data) as! [String: Any]
        }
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

        var audio = AudioQueuePolicy()
        let first = audio.generation
        precondition(!audio.shouldStart)
        for _ in 0..<2 { precondition(audio.enqueue() && !audio.shouldStart) }
        precondition(audio.enqueue() && audio.shouldStart)
        for _ in 0..<2 { precondition(audio.enqueue()) }
        precondition(!audio.enqueue() && audio.count == 5)
        for _ in 0..<5 { audio.completed(generation: first) }
        precondition(audio.count == 0 && !audio.shouldStart)
        for _ in 0..<3 { precondition(audio.enqueue() && !audio.shouldStart) }
        precondition(audio.enqueue() && audio.shouldStart)
        audio.reset()
        let current = audio.generation
        precondition(current != first && audio.count == 0)
        precondition(audio.enqueue())
        audio.completed(generation: first)
        precondition(audio.count == 1)
        audio.completed(generation: current)
        precondition(audio.count == 0)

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
