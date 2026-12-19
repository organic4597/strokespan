import Foundation

@main
struct VideoChecks {
    static func packet(_ seq: UInt32, _ flags: UInt8 = 0, _ payload: [UInt8] = [0, 0, 1, 0x41,0x80]) -> Data {
        Data([0x56, 0x49, 0x44, 0x31, flags] + (0..<4).map { UInt8(truncatingIfNeeded: seq >> ($0 * 8)) } + [UInt8](repeating: 0, count: 8) + payload)
    }

    static func main() async {
        let vector: [UInt8] = [0x56,0x49,0x44,0x31,1,0x78,0x56,0x34,0x12,8,7,6,5,4,3,2,1,0,0,0,1,0x65,0x80]
        let v = VideoPacket(Data(vector), codec: .h264)!
        precondition(v.seq == 0x12345678 && v.ptsUS == 0x0102030405060708 && v.flags == 1 && v.nals == [Data([0x65, 0x80])])
        precondition(VideoPacket(packet(0, 1), codec: .h264) == nil)
        precondition(VideoPacket(packet(0, 0, [0,0,1,0x41]), codec: .h264) == nil)
        precondition(VideoPacket(packet(0, 0, [0,0,1,0x81,1]), codec: .h264) == nil)
        precondition(VideoPacket(packet(0, 8, [0,0,1,0x40,0,1]), codec: .hevc) == nil)
        let mixed = packet(0, 6, [0,0,1,0x67,2,0,0,0,1,0x68,3])
        precondition(VideoPacket(mixed, codec: .h264)?.parameterSets == [7: Data([0x67,2]), 8: Data([0x68,3])])
        precondition(VideoPacket(packet(0, 8), codec: .h264) == nil)
        precondition(VideoPacket(packet(0, 16), codec: .hevc) == nil)
        precondition(VideoPacket(packet(0, 0, [0,0,1,0x26]), codec: .hevc) == nil)
        precondition(VideoPacket(packet(0, 8, [0,0,1,0x40,1,0x80]), codec: .hevc) != nil)
        precondition(VideoPacket(packet(0, 0, []), codec: .h264) == nil)
        precondition(VideoPacket(packet(0, 0, [0,0,1]), codec: .h264) == nil)
        precondition(VideoPacket(packet(0, 0, [2,0,0,1,0x65]), codec: .h264) == nil)
        precondition(VideoPacket(Data(vector.prefix(16)), codec: .h264) == nil)
        var wrapped = Data([0xff, 0xff])
        wrapped.append(packet(42, 0, [0,0,1,0x41,2,0,0,0,1,0x41,3,4]))
        let sliced = VideoPacket(wrapped.dropFirst(2), codec: .h264)!
        wrapped.removeAll()
        precondition(sliced.seq == 42 && sliced.nals.first?.first == 0x41)
        var sample = Data(count: 13)
        sample.withUnsafeMutableBytes { sliced.writeSample(to: $0) }
        precondition(sample == Data([0,0,0,2,0x41,2,0,0,0,3,0x41,3,4]))
        let hevc = VideoPacket(packet(1, 15, [0,0,1,64,1,2, 0,0,1,66,1,3,
            0,0,1,68,1,4, 0,0,1,38,1,5]), codec: .hevc)!
        precondition(hevc.sampleSize == 7)
        var key = Data(count: hevc.sampleSize)
        key.withUnsafeMutableBytes { hevc.writeSample(to: $0) }
        precondition(key == Data([0,0,0,3,38,1,5]))
        let pending = LatestDecodedFrame<Int>()
        precondition(pending.offer(1))
        for i in 2...100 { precondition(!pending.offer(i)) }
        precondition(pending.take() == 100 && pending.take() == nil)
        precondition(pending.offer(101) && pending.take() == 101)
        var bad = vector; bad[0] = 0
        precondition(VideoPacket(Data(bad), codec: .h264) == nil)
        let nal = [UInt8]([0,0,1,0x41,0x80])
        precondition(VideoPacket(packet(0, 0, Array(repeating: nal, count: 256).flatMap { $0 }), codec: .h264)?.nals.count == 256)
        precondition(VideoPacket(packet(0, 0, Array(repeating: nal, count: 257).flatMap { $0 }), codec: .h264) == nil)
        precondition(VideoPacket(packet(0, 0, [0,0,1,0x41] + [UInt8](repeating: 2, count: 8 * 1024 * 1024)), codec: .h264) == nil)
        func p(_ seq: UInt32, _ idr: Bool = false) -> VideoPacket { VideoPacket(packet(seq, idr ? 1 : 0, [0,0,1,idr ? 0x65 : 0x41,0x80]), codec: .h264)! }
        var sequence = VideoSequence()
        precondition(!sequence.accept(p(0)))
        precondition(sequence.accept(p(UInt32.max, true)))
        precondition(sequence.accept(p(0)))
        precondition(!sequence.accept(p(2)))
        precondition(!sequence.accept(p(3)))
        precondition(sequence.accept(p(5, true)))
        precondition(sequence.accept(p(6)))
        precondition(sequence.accept(p(8, true)))
        // One receiver awaits admission while another frame remains in flight.
        let slots = WiFiDecodeSlots(window: 5)
        let worker = DispatchQueue(label: "test.decode")
        let gate = DispatchSemaphore(value: 0)
        let received = DispatchSemaphore(value: 0)
        let burst = (0..<8).map { p(UInt32($0), $0 == 0) }
        let receiver = Task.detached {
            var sequence = VideoSequence()
            for packet in burst {
                let admitted = await slots.acquire()
                precondition(admitted && sequence.accept(packet), "lost a reference during burst")
                received.signal()
                gate.wait()
                slots.release()
            }
        }
        for _ in 0..<8 {
            received.wait()
            worker.asyncAfter(deadline: .now() + .milliseconds(5)) { gate.signal() }
        }
        await receiver.value
        let stalled = WiFiDecodeSlots(window: 0.1)
        for _ in 0..<3 {
            let accepted = await stalled.acquire()
            precondition(accepted)
        }
        // The shared socket must be free to receive PCM before a hung decode completes.
        worker.asyncAfter(deadline: .now() + .milliseconds(220)) { stalled.release() }
        let blocked = await stalled.acquire()
        precondition(!blocked, "stalled video held the shared audio receiver")
        stalled.release()
        let resumed = await stalled.acquire()
        precondition(resumed)
        stalled.release()
        print("Video checks passed")
    }
}
