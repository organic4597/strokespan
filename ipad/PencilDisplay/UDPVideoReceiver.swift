import CryptoKit
import Foundation
import Network

struct UDPOffer {
    let port: UInt16
    let maxFECParity: UInt8
    let epoch: UInt32
    let key: SymmetricKey
    let nonceSalt: UInt32

    static func decode(_ data: Data) -> UDPOffer? {
        guard data.count == 47, data.starts(with: "UOK1".utf8) else { return nil }
        let s = data.startIndex
        let port = UInt16(data[s + 4]) | (UInt16(data[s + 5]) << 8)
        let maxFEC = data[s + 6]
        let epoch = UInt32(data[s + 7]) | (UInt32(data[s + 8]) << 8)
            | (UInt32(data[s + 9]) << 16) | (UInt32(data[s + 10]) << 24)
        let keyData = data[(s + 11)..<(s + 43)]
        let salt = UInt32(data[s + 43]) | (UInt32(data[s + 44]) << 8)
            | (UInt32(data[s + 45]) << 16) | (UInt32(data[s + 46]) << 24)
        guard port > 0 else { return nil }
        return UDPOffer(
            port: port,
            maxFECParity: maxFEC,
            epoch: epoch,
            key: SymmetricKey(data: keyData),
            nonceSalt: salt
        )
    }
}

struct ReplayWindow64 {
    private var initialized = false
    private var highest: UInt32 = 0
    private var mask: UInt64 = 0

    mutating func checkAndRecord(_ seq: UInt32) -> (accepted: Bool, outOfOrder: Bool) {
        if !initialized {
            initialized = true
            highest = seq
            mask = 1
            return (true, false)
        }
        let diff = Int32(bitPattern: seq &- highest)
        if diff > 0 {
            let shift = UInt32(diff)
            mask = shift >= 64 ? 1 : (mask << shift) | 1
            highest = seq
            return (true, false)
        }
        let back = UInt32(-diff)
        guard back < 64 else { return (false, false) }
        let bit = UInt64(1) << back
        if (mask & bit) != 0 { return (false, false) }
        mask |= bit
        return (true, true)
    }
}

struct UDPDiagnosticsSnapshot {
    var active = false
    var stateLabel = "NO-OFFER"
    var port: UInt16 = 0
    var epoch: UInt32 = 0
    var rxPackets: UInt64 = 0
    var rxFrames: UInt64 = 0
    var oooPackets: UInt64 = 0
    var dupPackets: UInt64 = 0
    var aeadFail: UInt64 = 0
    var dropFrames: UInt64 = 0
    var idrRequests: UInt64 = 0
    var lossPermille: Int = 0
    var jitterMS: Int = 0
    var rxFPS: Int = 0

    var summaryLine: String {
        let mode = active ? "UDP:\(port)" : stateLabel
        return "\(mode) e\(epoch) \(rxFPS)fps loss:\(String(format: "%.1f", Double(lossPermille) / 10.0))% jit:\(jitterMS)ms ooo:\(oooPackets) dup:\(dupPackets) drop:\(dropFrames) aead:\(aeadFail)"
    }
}

final class UDPVideoReceiver {
    private static let outerLen = 12
    private static let innerLen = 24
    private static let tagLen = 16
    private static let maxDatagram = 1200
    private static let maxChunk = maxDatagram - outerLen - innerLen - tagLen
    private static let maxFragments = 512
    private static let maxPendingFrames = 4
    private static let frameDeadline: TimeInterval = 0.025
    private static let idrCooldown: TimeInterval = 0.15

    private struct PendingFrame {
        let frameSeq: UInt32
        let ptsUS: UInt64
        let flags: UInt8
        let fragCount: Int
        let createdAt: TimeInterval
        var chunks: [Data?]
        var received: Int
    }

    private let offer: UDPOffer
    private let host: String
    private let queue = DispatchQueue(label: "strokespan.udp.video", qos: .userInteractive)
    private let onFrame: (Data) -> Void
    private let onControl: (String) -> Void
    private let onStats: (UDPDiagnosticsSnapshot) -> Void
    private var connection: NWConnection?
    private var replay = ReplayWindow64()
    private var currentEpoch: UInt32
    private var pending: [UInt32: PendingFrame] = [:]
    private var probeSeq: UInt32 = 0
    private var stopped = false
    private var activated = false
    private var lastIDR: TimeInterval = 0
    private var lastStatsSent: TimeInterval = 0
    private var statsWindowStart: TimeInterval = 0
    private var windowFrames: Int = 0
    private var windowReceivedPkts: Int = 0
    private var windowDroppedPkts: Int = 0
    private var diag = UDPDiagnosticsSnapshot()

    init(
        offer: UDPOffer,
        host: String,
        onFrame: @escaping (Data) -> Void,
        onControl: @escaping (String) -> Void,
        onStats: @escaping (UDPDiagnosticsSnapshot) -> Void
    ) {
        self.offer = offer
        self.host = host
        self.currentEpoch = offer.epoch
        self.onFrame = onFrame
        self.onControl = onControl
        self.onStats = onStats
        self.diag.port = offer.port
        self.diag.epoch = offer.epoch
    }

    func start() {
        queue.async { [weak self] in
            guard let self, !self.stopped else { return }
            guard let nwPort = NWEndpoint.Port(rawValue: self.offer.port) else { return }
            let conn = NWConnection(host: NWEndpoint.Host(self.host), port: nwPort, using: .udp)
            self.connection = conn
            conn.stateUpdateHandler = { [weak self] state in
                guard let self else { return }
                switch state {
                case .ready:
                    self.diag.stateLabel = "PROBING:\(self.offer.port)"
                    self.onStats(self.diag)
                    self.sendProbes()
                    self.receiveLoop(conn)
                case .failed:
                    self.diag.stateLabel = "UDP-FAIL"
                    self.onControl("video:tcp")
                    self.stopInternal()
                default:
                    break
                }
            }
            conn.start(queue: self.queue)
        }
    }

    func setActive(_ active: Bool) {
        queue.async { [weak self] in
            guard let self else { return }
            self.activated = active
            self.diag.active = active
            self.diag.stateLabel = active ? "UDP:\(self.offer.port)" : "TCP-FB"
            if active {
                self.statsWindowStart = ProcessInfo.processInfo.systemUptime
            }
            self.onStats(self.diag)
        }
    }

    func stop() {
        queue.async { [weak self] in
            self?.stopInternal()
        }
    }

    private func stopInternal() {
        guard !stopped else { return }
        stopped = true
        activated = false
        diag.active = false
        pending.removeAll()
        connection?.cancel()
        connection = nil
        onStats(diag)
    }

    private func makeNonce(salt: UInt32, epoch: UInt32, pktSeq: UInt32) -> ChaChaPoly.Nonce? {
        var bytes = [UInt8](repeating: 0, count: 12)
        bytes[0] = UInt8(truncatingIfNeeded: salt)
        bytes[1] = UInt8(truncatingIfNeeded: salt >> 8)
        bytes[2] = UInt8(truncatingIfNeeded: salt >> 16)
        bytes[3] = UInt8(truncatingIfNeeded: salt >> 24)
        bytes[4] = UInt8(truncatingIfNeeded: epoch)
        bytes[5] = UInt8(truncatingIfNeeded: epoch >> 8)
        bytes[6] = UInt8(truncatingIfNeeded: epoch >> 16)
        bytes[7] = UInt8(truncatingIfNeeded: epoch >> 24)
        bytes[8] = UInt8(truncatingIfNeeded: pktSeq)
        bytes[9] = UInt8(truncatingIfNeeded: pktSeq >> 8)
        bytes[10] = UInt8(truncatingIfNeeded: pktSeq >> 16)
        bytes[11] = UInt8(truncatingIfNeeded: pktSeq >> 24)
        return try? ChaChaPoly.Nonce(data: bytes)
    }

    private func sendProbes() {
        for delay in [0.0, 0.1, 0.25, 0.6, 1.2, 2.0] {
            queue.asyncAfter(deadline: .now() + delay) { [weak self] in
                guard let self, !self.stopped, !self.activated, let conn = self.connection else { return }
                let seq = self.probeSeq
                self.probeSeq &+= 1
                var outer = Data("UPRB".utf8)
                outer.append(contentsOf: withUnsafeBytes(of: self.offer.epoch.littleEndian) { Array($0) })
                outer.append(contentsOf: withUnsafeBytes(of: seq.littleEndian) { Array($0) })
                guard let nonce = self.makeNonce(
                    salt: self.offer.nonceSalt ^ 0xFFFF_FFFF,
                    epoch: self.offer.epoch,
                    pktSeq: seq
                ), let sealed = try? ChaChaPoly.seal(
                    Data("UPRB".utf8),
                    using: self.offer.key,
                    nonce: nonce,
                    authenticating: outer
                ) else { return }
                var packet = outer
                packet.append(sealed.ciphertext)
                packet.append(sealed.tag)
                conn.send(content: packet, completion: .contentProcessed { _ in })
            }
        }
    }

    private func receiveLoop(_ conn: NWConnection) {
        conn.receiveMessage { [weak self] data, _, _, error in
            guard let self, !self.stopped else { return }
            if let data {
                self.handlePacket(data)
            }
            if error == nil {
                self.receiveLoop(conn)
            }
        }
    }

    private func handlePacket(_ packet: Data) {
        guard packet.count >= Self.outerLen + Self.innerLen + Self.tagLen,
              packet.count <= Self.maxDatagram,
              packet.starts(with: "SVU1".utf8) else { return }
        let s = packet.startIndex
        let epoch = readU32(packet, s + 4)
        let pktSeq = readU32(packet, s + 8)
        let aad = packet[s..<(s + Self.outerLen)]
        let cipherStart = s + Self.outerLen
        let tagStart = packet.endIndex - Self.tagLen
        let ciphertext = packet[cipherStart..<tagStart]
        let tag = packet[tagStart..<packet.endIndex]

        guard let nonce = makeNonce(salt: offer.nonceSalt, epoch: epoch, pktSeq: pktSeq),
              let box = try? ChaChaPoly.SealedBox(nonce: nonce, ciphertext: ciphertext, tag: tag),
              let plain = try? ChaChaPoly.open(box, using: offer.key, authenticating: aad),
              plain.count >= Self.innerLen else {
            diag.aeadFail &+= 1
            return
        }

        if epoch < currentEpoch { return }
        if epoch > currentEpoch {
            currentEpoch = epoch
            diag.epoch = epoch
            pending.removeAll()
            replay = ReplayWindow64()
        }

        let r = replay.checkAndRecord(pktSeq)
        if !r.accepted {
            diag.dupPackets &+= 1
            return
        }
        if r.outOfOrder { diag.oooPackets &+= 1 }
        diag.rxPackets &+= 1
        windowReceivedPkts += 1

        let ps = plain.startIndex
        let frameSeq = readU32(plain, ps)
        let ptsUS = readU64(plain, ps + 4)
        let fragIdx = Int(readU16(plain, ps + 12))
        let fragCount = Int(readU16(plain, ps + 14))
        let flags = plain[ps + 16]
        let payloadLen = Int(readU16(plain, ps + 18))

        guard fragCount >= 1, fragCount <= Self.maxFragments,
              fragIdx < fragCount,
              payloadLen <= Self.maxChunk,
              Self.innerLen + payloadLen == plain.count else { return }

        let now = ProcessInfo.processInfo.systemUptime
        evictExpired(now: now)

        // Skip-to-IDR: newer IDR immediately drops older incomplete frames.
        if (flags & 1) != 0 {
            pending = pending.filter { $0.key >= frameSeq }
        }

        if pending[frameSeq] == nil {
            if pending.count >= Self.maxPendingFrames,
               let oldest = pending.min(by: { $0.value.createdAt < $1.value.createdAt })?.key {
                windowDroppedPkts += max(1, pending[oldest]!.fragCount - pending[oldest]!.received)
                pending.removeValue(forKey: oldest)
                diag.dropFrames &+= 1
                requestIDR(now: now)
            }
            pending[frameSeq] = PendingFrame(
                frameSeq: frameSeq,
                ptsUS: ptsUS,
                flags: flags,
                fragCount: fragCount,
                createdAt: now,
                chunks: Array(repeating: nil, count: fragCount),
                received: 0
            )
        }

        guard var frame = pending[frameSeq], frame.fragCount == fragCount else { return }
        if frame.chunks[fragIdx] == nil {
            frame.chunks[fragIdx] = plain[(ps + Self.innerLen)..<(ps + Self.innerLen + payloadLen)]
            frame.received += 1
        }

        if frame.received == frame.fragCount {
            pending.removeValue(forKey: frameSeq)
            var vid1 = Data(capacity: 17 + frame.chunks.reduce(0) { $0 + ($1?.count ?? 0) })
            vid1.append(contentsOf: "VID1".utf8)
            vid1.append(frame.flags)
            vid1.append(contentsOf: withUnsafeBytes(of: frame.frameSeq.littleEndian) { Array($0) })
            vid1.append(contentsOf: withUnsafeBytes(of: frame.ptsUS.littleEndian) { Array($0) })
            for chunk in frame.chunks {
                if let chunk { vid1.append(chunk) }
            }
            diag.rxFrames &+= 1
            windowFrames += 1
            onFrame(vid1)
        } else {
            pending[frameSeq] = frame
        }

        maybeReportStats(now: now)
    }

    private func evictExpired(now: TimeInterval) {
        let expired = pending.filter { now - $0.value.createdAt > Self.frameDeadline }.map(\.key)
        guard !expired.isEmpty else { return }
        for key in expired {
            if let dropped = pending.removeValue(forKey: key) {
                windowDroppedPkts += max(1, dropped.fragCount - dropped.received)
            }
            diag.dropFrames &+= 1
        }
        requestIDR(now: now)
    }

    private func requestIDR(now: TimeInterval) {
        guard now - lastIDR >= Self.idrCooldown else { return }
        lastIDR = now
        diag.idrRequests &+= 1
        onControl("video:idr")
    }

    private func maybeReportStats(now: TimeInterval) {
        guard activated, now - lastStatsSent >= 0.5 else { return }
        let elapsed = max(0.05, now - statsWindowStart)
        let total = windowReceivedPkts + windowDroppedPkts
        diag.lossPermille = total > 0 ? min(1000, windowDroppedPkts * 1000 / total) : 0
        diag.rxFPS = Int((Double(windowFrames) / elapsed).rounded())
        lastStatsSent = now
        statsWindowStart = now
        windowFrames = 0
        windowReceivedPkts = 0
        windowDroppedPkts = 0
        onStats(diag)
        onControl("video:udp:stats:\(diag.lossPermille):\(diag.jitterMS):\(diag.rxFPS)")
    }

    private func readU16(_ d: Data, _ i: Data.Index) -> UInt16 {
        UInt16(d[i]) | (UInt16(d[i + 1]) << 8)
    }

    private func readU32(_ d: Data, _ i: Data.Index) -> UInt32 {
        UInt32(d[i]) | (UInt32(d[i + 1]) << 8) | (UInt32(d[i + 2]) << 16) | (UInt32(d[i + 3]) << 24)
    }

    private func readU64(_ d: Data, _ i: Data.Index) -> UInt64 {
        UInt64(readU32(d, i)) | (UInt64(readU32(d, i + 4)) << 32)
    }
}
