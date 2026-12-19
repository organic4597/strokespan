import Foundation

enum VideoCodec: String {
    case h264, hevc
}

struct VideoPacket {
    let seq: UInt32
    let ptsUS: UInt64
    let flags: UInt8
    let nals: [Data]
    let parameterSets: [UInt8: Data]
    let sampleSize: Int

    init?(_ data: Data, codec: VideoCodec) {
        guard data.count <= 8 * 1024 * 1024, data.count >= 17 else { return nil }
        guard data.starts(with: "VID1".utf8) else { return nil }
        let base = data.startIndex
        let flags = data[base + 4]
        guard flags & 0xf0 == 0, !(codec == .h264 && flags & 8 != 0) else { return nil }
        self.flags = flags
        seq = data.withUnsafeBytes { UInt32(littleEndian: $0.loadUnaligned(fromByteOffset: 5, as: UInt32.self)) }
        ptsUS = data.withUnsafeBytes { UInt64(littleEndian: $0.loadUnaligned(fromByteOffset: 9, as: UInt64.self)) }
        var units = [Data]()
        var sets = [UInt8: Data]()
        var size = 0
        let valid = data.withUnsafeBytes { (bytes: UnsafeRawBufferPointer) -> Bool in
            func startCode(_ i: Int) -> Int {
                guard i + 3 <= bytes.count, bytes[i] == 0, bytes[i + 1] == 0 else { return 0 }
                if bytes[i + 2] == 1 { return 3 }
                if i + 4 <= bytes.count && bytes[i + 2] == 0 && bytes[i + 3] == 1 { return 4 }
                return 0
            }
            var pos = 17
            var unitCount = 0
            var actual: UInt8 = 0
            while pos < bytes.count {
                let prefix = startCode(pos)
                guard prefix != 0 else { return false }
                let start = pos + prefix
                pos = start
                while pos < bytes.count && startCode(pos) == 0 { pos += 1 }
                guard pos - start >= (codec == .hevc ? 3 : 2), unitCount < 256,
                      bytes[start] & 128 == 0 else { return false }
                unitCount += 1
                let type = codec == .h264 ? bytes[start] & 31 : (bytes[start] >> 1) & 63
                if codec == .hevc && bytes[start + 1] & 7 == 0 { return false }
                let nal = data[(base + start)..<(base + pos)]
                switch (codec, type) {
                case (.h264, 7), (.hevc, 33): actual |= 2
                case (.h264, 8), (.hevc, 34): actual |= 4
                case (.hevc, 32): actual |= 8
                default:
                    if codec == .h264 ? type == 5 : (type == 19 || type == 20) { actual |= 1 }
                    units.append(nal)
                    size += 4 + nal.count
                    continue
                }
                sets[type] = nal
            }
            return unitCount > 0 && actual == flags
        }
        guard valid else { return nil }
        nals = units
        parameterSets = sets
        sampleSize = size
    }

    func writeSample(to destination: UnsafeMutableRawBufferPointer) {
        precondition(destination.count == sampleSize)
        var offset = 0
        for nal in nals {
            destination.storeBytes(of: UInt32(nal.count).bigEndian, toByteOffset: offset, as: UInt32.self)
            offset += 4
            let target = UnsafeMutableRawBufferPointer(rebasing: destination[offset..<(offset + nal.count)])
            nal.withUnsafeBytes { target.copyMemory(from: $0) }
            offset += nal.count
        }
    }
}

// Only the transition from empty to occupied needs a main-queue callback.
final class LatestDecodedFrame<Frame> {
    private let lock = NSLock()
    private var pending: Frame?

    func offer(_ frame: Frame) -> Bool {
        lock.lock()
        defer { lock.unlock() }
        let wasEmpty = pending == nil
        pending = frame
        return wasEmpty
    }

    func take() -> Frame? {
        lock.lock()
        defer { lock.unlock() }
        let frame = pending
        pending = nil
        return frame
    }
}

struct VideoSequence {
    private var next: UInt32?

    mutating func accept(_ packet: VideoPacket) -> Bool {
        if next != packet.seq {
            next = nil
            guard packet.flags & 1 != 0 else { return false }
        }
        next = packet.seq &+ 1
        return true
    }
}

// One serial Wi-Fi receiver can suspend on the fourth frame. The decoder hands
// its freed slot directly to that receiver, preserving the reference chain.
final class WiFiDecodeSlots: @unchecked Sendable {
    private let lock = NSLock()
    private var available: Int
    private let window: TimeInterval
    private var waiter: CheckedContinuation<Bool, Never>?
    private var ticket: UInt64 = 0

    init(capacity: Int = 3, window: TimeInterval = 0.032) {
        available = capacity
        self.window = window
    }

    func acquire() async -> Bool {
        let admitted: Bool = await withCheckedContinuation { continuation in
            lock.lock()
            if available > 0 {
                available -= 1
                lock.unlock()
                continuation.resume(returning: true)
            } else {
                precondition(waiter == nil)
                waiter = continuation
                ticket &+= 1
                let current = ticket
                lock.unlock()
                // Inline PCM and control messages share this receiver during fallback.
                DispatchQueue.global(qos: .userInitiated).asyncAfter(deadline: .now() + window) {
                    self.expire(current)
                }
            }
        }
        guard admitted else { return false }
        if Task.isCancelled { release(); return false }
        return true
    }

    private func expire(_ current: UInt64) {
        lock.lock()
        guard ticket == current else { lock.unlock(); return }
        let pending = waiter
        waiter = nil
        lock.unlock()
        pending?.resume(returning: false)
    }

    func release() {
        lock.lock()
        let pending = waiter
        waiter = nil
        if pending == nil { available += 1 }
        lock.unlock()
        pending?.resume(returning: true)
    }
}
