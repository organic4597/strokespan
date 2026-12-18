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

/// Low-latency PCM16 (`AUD1`) player for PC-to-iPad system audio mirroring.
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
    private var wifiSession: UUID?

    func beginWiFi(_ id: UUID) {
        queue.async { self.wifiSession = id }
    }

    static func isAudioPacket(_ data: Data) -> Bool {
        data.count >= 12
            && data[0] == 0x41 // 'A'
            && data[1] == 0x55 // 'U'
            && data[2] == 0x44 // 'D'
            && data[3] == 0x31 // '1'
    }

    func applySettings(enabled: Bool, muted: Bool, volume: Float) {
        queue.async {
            self.isEnabled = enabled
            self.isMuted = muted
            self.volume = max(0, min(1, volume))
            self.playerNode.volume = (enabled && !muted) ? self.volume : 0
            if !enabled {
                self.audioQueue.reset()
                self.playerNode.stop()
            }
        }
    }

    func enqueue(packet: Data, session: UUID? = nil) {
        guard Self.isAudioPacket(packet) else { return }
        queue.async {
            guard self.isEnabled, session == nil || session == self.wifiSession else { return }
            let sampleRate = Double(
                UInt32(packet[4])
                    | (UInt32(packet[5]) << 8)
                    | (UInt32(packet[6]) << 16)
                    | (UInt32(packet[7]) << 24)
            )
            let channels = AVAudioChannelCount(UInt16(packet[8]) | (UInt16(packet[9]) << 8))
            let formatCode = UInt16(packet[10]) | (UInt16(packet[11]) << 8)
            guard formatCode == 1, sampleRate >= 8000, sampleRate <= 192000,
                  channels >= 1, channels <= 2
            else { return }

            let payloadCount = packet.count - 12
            let frameCount = payloadCount / (Int(channels) * 2)
            guard frameCount > 0 else { return }

            guard let format = self.ensureEngine(sampleRate: sampleRate, channels: channels),
                  self.audioQueue.count < 5,
                  let buffer = AVAudioPCMBuffer(
                    pcmFormat: format,
                    frameCapacity: AVAudioFrameCount(frameCount)
                  )
            else { return }

            buffer.frameLength = AVAudioFrameCount(frameCount)
            guard let floatChannels = buffer.floatChannelData else { return }

            packet.withUnsafeBytes { raw in
                let chCount = Int(channels)
                let scale: Float = 1.0 / 32768.0
                for frame in 0..<frameCount {
                    for ch in 0..<chCount {
                        let offset = 12 + (frame * chCount + ch) * 2
                        let bits = UInt16(raw[offset]) | (UInt16(raw[offset + 1]) << 8)
                        let s = Int16(bitPattern: bits)
                        floatChannels[ch][frame] = Float(s) * scale
                    }
                }
            }

            guard self.audioQueue.enqueue() else { return }
            let generation = self.audioQueue.generation
            self.playerNode.scheduleBuffer(buffer, completionCallbackType: .dataPlayedBack) { [weak self] type in
                guard type == .dataPlayedBack else { return }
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

    func stop() {
        queue.async {
            self.wifiSession = nil
            self.audioQueue.reset()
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
