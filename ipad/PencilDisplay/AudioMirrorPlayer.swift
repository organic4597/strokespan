import AVFoundation
import Combine
import Foundation

/// Centralized, persistent app settings for StrokeSpan iPad.
/// All future input, display, audio, and connection settings live here.
@MainActor
final class AppSettings: ObservableObject {
    static let shared = AppSettings()

    @Published var audioEnabled: Bool {
        didSet {
            UserDefaults.standard.set(audioEnabled, forKey: "settings.audioEnabled")
            syncAudio()
        }
    }
    @Published var audioMuted: Bool {
        didSet {
            UserDefaults.standard.set(audioMuted, forKey: "settings.audioMuted")
            syncAudio()
        }
    }
    @Published var audioVolume: Float {
        didSet {
            UserDefaults.standard.set(audioVolume, forKey: "settings.audioVolume")
            syncAudio()
        }
    }
    @Published var naturalScroll: Bool {
        didSet {
            UserDefaults.standard.set(naturalScroll, forKey: "settings.naturalScroll")
        }
    }

    private init() {
        let defaults = UserDefaults.standard
        if defaults.object(forKey: "settings.audioEnabled") == nil {
            self.audioEnabled = true
        } else {
            self.audioEnabled = defaults.bool(forKey: "settings.audioEnabled")
        }
        self.audioMuted = defaults.bool(forKey: "settings.audioMuted")
        if defaults.object(forKey: "settings.audioVolume") == nil {
            self.audioVolume = 1.0
        } else {
            self.audioVolume = max(0, min(1, defaults.float(forKey: "settings.audioVolume")))
        }
        if defaults.object(forKey: "settings.naturalScroll") == nil {
            self.naturalScroll = true
        } else {
            self.naturalScroll = defaults.bool(forKey: "settings.naturalScroll")
        }
        syncAudio()
    }

    func syncAudio() {
        AudioMirrorPlayer.shared.applySettings(
            enabled: audioEnabled,
            muted: audioMuted,
            volume: audioVolume
        )
    }
}

extension Notification.Name {
    static let strokeSpanPCMRequired = Notification.Name("StrokeSpan.PCMRequired")
}

/// Serial playback of legacy PCM16 (AUD1) and negotiated Opus (AUD2).
final class AudioMirrorPlayer {
    static let shared = AudioMirrorPlayer()

    private let queue = DispatchQueue(label: "StrokeSpan.audio.player")
    private let engine = AVAudioEngine()
    private let playerNode = AVAudioPlayerNode()
    private var configuredRate: Double = 0
    private var configuredChannels: AVAudioChannelCount = 0
    private var isEngineAttached = false
    private var isEnabled = true
    private var isMuted = false
    private var volume: Float = 1.0
    private var audioQueue = AudioQueuePolicy()
    private var route = AudioRoute()
    private var wifiSession: UUID?
    private var opusDecoder: AVAudioConverter?
    private var requestedPCM = false

    func beginWiFi(_ id: UUID) {
        queue.async {
            self.route = AudioRoute()
            self.wifiSession = id
            self.requestedPCM = false
            self.opusDecoder = nil
            self.audioQueue.reset(wifi: true)
            self.playerNode.stop()
        }
    }

    static func isAudioPacket(_ data: Data) -> Bool {
        AudioPacketHeader.matches(data)
    }

    func applySettings(enabled: Bool, muted: Bool, volume: Float) {
        queue.async {
            self.isEnabled = enabled
            self.isMuted = muted
            self.volume = max(0, min(1, volume))
            self.playerNode.volume = (enabled && !muted) ? self.volume : 0
            if !enabled {
                self.opusDecoder = nil
                self.audioQueue.reset()
                self.playerNode.stop()
            }
        }
    }

    func resumePCM(session: UUID) {
        queue.async {
            if self.wifiSession == session { self.route.resumePCM() }
        }
    }

    func enqueue(packet: Data, session: UUID? = nil, dedicated: Bool = false) {
        guard Self.isAudioPacket(packet) else { return }
        queue.async {
            if let session {
                guard session == self.wifiSession, self.route.accept(dedicated: dedicated) else { return }
            }
            guard self.isEnabled else { return }
            guard let header = AudioPacketHeader(packet) else {
                if packet.starts(with: "AUD2".utf8) { self.requirePCM(session) }
                return
            }
            if header.isOpus && self.requestedPCM { return }
            guard let format = self.ensureEngine(sampleRate: header.sampleRate, channels: header.channels),
                  let buffer = AVAudioPCMBuffer(pcmFormat: format, frameCapacity: header.frames)
            else { return }

            if header.isOpus {
                guard self.decodeOpus(packet, into: buffer) else {
                    self.requirePCM(session)
                    return
                }
            } else {
                self.opusDecoder = nil
                buffer.frameLength = header.frames
                guard let floatChannels = buffer.floatChannelData else { return }
                packet.withUnsafeBytes { raw in
                    let channels = Int(header.channels)
                    for frame in 0..<Int(header.frames) {
                        for ch in 0..<channels {
                            let offset = AudioPacketHeader.size + (frame * channels + ch) * 2
                            let bits = UInt16(raw[offset]) | (UInt16(raw[offset + 1]) << 8)
                            floatChannels[ch][frame] = Float(Int16(bitPattern: bits)) / 32768
                        }
                    }
                }
            }

            guard self.audioQueue.enqueue() else { return }
            let generation = self.audioQueue.generation
            // Device output latency should not occupy jitter buffer slots.
            self.playerNode.scheduleBuffer(buffer, completionCallbackType: .dataRendered) { [weak self] type in
                guard type == .dataRendered else { return }
                self?.queue.async {
                    guard let self, generation == self.audioQueue.generation else { return }
                    self.audioQueue.completed(generation: generation)
                    if self.audioQueue.count == 0 { self.playerNode.pause() }
                }
            }
            if !self.playerNode.isPlaying && self.audioQueue.shouldStart {
                self.playerNode.play()
            }
        }
    }

    private func requirePCM(_ session: UUID?) {
        guard let session, !requestedPCM else { return }
        requestedPCM = true
        opusDecoder = nil
        DispatchQueue.main.async {
            NotificationCenter.default.post(name: .strokeSpanPCMRequired, object: session)
        }
    }

    private func decodeOpus(_ packet: Data, into output: AVAudioPCMBuffer) -> Bool {
        if opusDecoder?.inputFormat.channelCount != output.format.channelCount {
            var stream = AudioStreamBasicDescription()
            stream.mFormatID = kAudioFormatOpus
            stream.mSampleRate = 48_000
            stream.mChannelsPerFrame = output.format.channelCount
            stream.mFramesPerPacket = 960
            guard let format = AVAudioFormat(streamDescription: &stream) else { return false }
            opusDecoder = AVAudioConverter(from: format, to: output.format)
        }
        guard let decoder = opusDecoder else { return false }
        let size = packet.count - AudioPacketHeader.size
        let input = AVAudioCompressedBuffer(format: decoder.inputFormat, packetCapacity: 1, maximumPacketSize: 1275)
        guard let descriptions = input.packetDescriptions else { return false }
        packet.withUnsafeBytes { raw in
            input.data.copyMemory(from: raw.baseAddress!.advanced(by: AudioPacketHeader.size), byteCount: size)
        }
        input.byteLength = UInt32(size)
        input.packetCount = 1
        descriptions[0] = AudioStreamPacketDescription(mStartOffset: 0, mVariableFramesInPacket: 960,
                                                       mDataByteSize: UInt32(size))
        var supplied = false
        let result = decoder.convert(to: output, error: nil) { _, status in
            guard !supplied else {
                status.pointee = .noDataNow
                return nil
            }
            supplied = true
            status.pointee = .haveData
            return input
        }
        return result != .error && supplied && output.frameLength == 960
    }

    func stop() {
        queue.async {
            self.wifiSession = nil
            self.opusDecoder = nil
            self.audioQueue.reset(wifi: false)
            self.playerNode.stop()
            if self.engine.isRunning {
                self.engine.stop()
            }
        }
    }

    private func ensureEngine(sampleRate: Double, channels: AVAudioChannelCount) -> AVAudioFormat? {
        guard let format = AVAudioFormat(
            commonFormat: .pcmFormatFloat32,
            sampleRate: sampleRate,
            channels: channels,
            interleaved: false
        ) else { return nil }

        if configuredRate != sampleRate || configuredChannels != channels || !engine.isRunning {
            if AVAudioSession.sharedInstance().category != .playAndRecord {
                try? AVAudioSession.sharedInstance().setCategory(.playback, mode: .default, options: [.mixWithOthers])
            }
            try? AVAudioSession.sharedInstance().setActive(true)

            audioQueue.reset()
            playerNode.stop()
            if engine.isRunning { engine.stop() }
            if !isEngineAttached {
                engine.attach(playerNode)
                isEngineAttached = true
            }
            engine.disconnectNodeOutput(playerNode)
            engine.connect(playerNode, to: engine.mainMixerNode, format: format)
            playerNode.volume = (isEnabled && !isMuted) ? volume : 0
            do {
                try engine.start()
                configuredRate = sampleRate
                configuredChannels = channels
            } catch {
                return nil
            }
        }
        return format
    }
}
