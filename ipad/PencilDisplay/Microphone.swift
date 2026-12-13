import AVFoundation
import Combine
import UIKit

@MainActor
final class Microphone: ObservableObject {
    @Published private(set) var available = false
    @Published private(set) var active = false
    @Published private(set) var pending = false
    @Published private(set) var issue: String?
    private let policy = MicrophonePolicy()
    private var peer: String?
    private(set) var generation = UUID()
    private var send: ((Data, @escaping () -> Void) -> Void)?
    private var engine: AVAudioEngine?
    private var sending = false
    private var pendingPackets: [Data] = []
    private static let maxPendingPackets = 15 // 300ms bounded FIFO
    var allowed: Bool { policy.allowed }

    func connect(_ identity: String, send: @escaping (Data, @escaping () -> Void) -> Void) {
        disconnect()
        peer = identity
        policy.connect(peer: identity)
        self.send = send
        available = true
    }

    func disconnect() {
        stop()
        issue = nil
        peer = nil
        send = nil
        policy.connect(peer: nil)
        available = false
    }

    func revoke(_ identity: String? = nil) {
        guard let id = identity ?? peer else { return }
        if id == peer { stop() }
        policy.revoke(peer: id)
        objectWillChange.send()
    }

    func stop() {
        generation = UUID()
        policy.stop()
        pending = false
        active = false
        sending = false
        pendingPackets.removeAll()
        if let engine {
            engine.inputNode.removeTap(onBus: 0)
            engine.stop()
            self.engine = nil
            try? AVAudioSession.sharedInstance().setCategory(.playback, options: [.mixWithOthers])
        }
    }

    func turnOn(remember: Bool = false) {
        guard available, !active, !pending else { return }
        if remember { policy.allow() }
        guard policy.allowed else { return }
        generation = UUID()
        let token = generation
        pending = true
        issue = nil
        AVAudioSession.sharedInstance().requestRecordPermission { [weak self] granted in
            Task { @MainActor in
                guard let self, self.generation == token else { return }
                self.pending = false
                guard granted else { self.issue = "Allow microphone access in iPad Settings."; return }
                guard UIApplication.shared.applicationState == .active else { return }
                self.policy.activate(osGranted: true)
                guard self.policy.enabled else { return }
                do { try self.start(token) } catch {
                    self.stop()
                    try? AVAudioSession.sharedInstance().setCategory(.playback, options: [.mixWithOthers])
                    self.issue = "Could not start the microphone. Check your audio device and retry."
                }
            }
        }
    }

    private func enqueue(_ batch: [Data], token: UUID) {
        guard generation == token, policy.enabled, active, !batch.isEmpty else { return }
        pendingPackets.append(contentsOf: batch)
        if pendingPackets.count > Self.maxPendingPackets {
            pendingPackets.removeFirst(pendingPackets.count - Self.maxPendingPackets)
        }
        drainPending(token)
    }

    private func drainPending(_ token: UUID) {
        guard generation == token, policy.enabled, active, !sending,
              !pendingPackets.isEmpty, let send = self.send else { return }
        let packet = pendingPackets.removeFirst()
        sending = true
        send(packet) { [weak self] in
            Task { @MainActor in
                guard let self, self.generation == token else { return }
                self.sending = false
                self.drainPending(token)
            }
        }
    }

    private func start(_ token: UUID) throws {
        let session = AVAudioSession.sharedInstance()
        try session.setCategory(.playAndRecord, mode: .voiceChat, options: [.defaultToSpeaker, .allowBluetooth])
        try session.setPreferredSampleRate(48_000)
        try? session.setPreferredIOBufferDuration(0.02)
        try session.setActive(true)
        let engine = AVAudioEngine()
        let input = engine.inputNode
        try input.setVoiceProcessingEnabled(true)
        let format = input.outputFormat(forBus: 0)
        guard format.sampleRate == 48_000, format.channelCount > 0, format.commonFormat == .pcmFormatFloat32 else {
            throw CocoaError(.featureUnsupported)
        }
        let packer = PCMPacker()
        input.installTap(onBus: 0, bufferSize: 960, format: format) { [weak self] buffer, _ in
            var batch: [Data] = []
            packer.consume(buffer) { packet in
                batch.append(packet)
            }
            guard !batch.isEmpty else { return }
            Task { @MainActor [weak self] in
                self?.enqueue(batch, token: token)
            }
        }
        self.engine = engine
        try engine.start()
        active = true
    }
}

private final class PCMPacker {
    private var bytes = Data(capacity: 1920)
    func consume(_ buffer: AVAudioPCMBuffer, emit: (Data) -> Void) {
        guard let channel = buffer.floatChannelData?[0] else { return }
        for i in 0..<Int(buffer.frameLength) {
            let sample = channel[i * buffer.stride]
            let value = UInt16(bitPattern: Int16(max(-1, min(1, sample.isFinite ? sample : 0)) * 32767))
            bytes.append(UInt8(truncatingIfNeeded: value))
            bytes.append(UInt8(value >> 8))
            if bytes.count == 1920 {
                if let packet = MicrophonePacket.encode(pcm: bytes) { emit(packet) }
                bytes.removeAll(keepingCapacity: true)
            }
        }
    }
}
