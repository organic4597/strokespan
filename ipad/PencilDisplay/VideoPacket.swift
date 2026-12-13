import Foundation

enum VideoCodec: String {
    case h264, hevc
}

struct VideoPacket {
    let seq: UInt32
    let ptsUS: UInt64
    let flags: UInt8
    let nals: [Data]

    init?(_ data: Data, codec: VideoCodec) {
        guard data.count <= 8 * 1024 * 1024, data.count >= 17 else { return nil }
        let bytes = [UInt8](data)
        guard Array(bytes[0..<4]) == [0x56, 0x49, 0x44, 0x31],
              bytes[4] & 0xf0 == 0, !(codec == .h264 && bytes[4] & 8 != 0) else { return nil }
        flags = bytes[4]
        seq = (0..<4).reduce(UInt32(0)) { $0 | UInt32(bytes[5 + $1]) << ($1 * 8) }
        ptsUS = (0..<8).reduce(UInt64(0)) { $0 | UInt64(bytes[9 + $1]) << ($1 * 8) }

        func startCode(_ i: Int) -> Int {
            guard i + 3 <= bytes.count, bytes[i] == 0, bytes[i + 1] == 0 else { return 0 }
            if bytes[i + 2] == 1 { return 3 }
            if i + 4 <= bytes.count && bytes[i + 2] == 0 && bytes[i + 3] == 1 { return 4 }
            return 0
        }
        var pos = 17
        var units: [Data] = []
        while pos < bytes.count {
            let prefix = startCode(pos)
            guard prefix != 0 else { return nil }
            let start = pos + prefix
            pos = start
            while pos < bytes.count && startCode(pos) == 0 { pos += 1 }
            guard pos - start >= (codec == .hevc ? 2 : 1), units.count < 256 else { return nil }
            units.append(Data(bytes[start..<pos]))
        }
        guard !units.isEmpty else { return nil }
        nals = units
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
