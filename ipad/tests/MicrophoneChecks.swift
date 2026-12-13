import Foundation

@main
struct MicrophoneChecks {
    @MainActor
    static func main() {
        let suite = "MicrophoneChecks.\(UUID().uuidString)"
        let defaults = UserDefaults(suiteName: suite)!
        defer { defaults.removePersistentDomain(forName: suite) }
        let policy = MicrophonePolicy(defaults: defaults)
        policy.allow()
        policy.activate(osGranted: true)
        precondition(!policy.allowed && !policy.enabled)
        policy.connect(peer: "peer-a")
        policy.activate(osGranted: true)
        precondition(!policy.enabled)
        policy.allow()
        precondition(policy.allowed && !policy.enabled)
        policy.activate(osGranted: false)
        precondition(!policy.enabled)
        policy.activate(osGranted: true)
        precondition(policy.enabled)
        policy.stop()
        precondition(policy.allowed && !policy.enabled)
        policy.activate(osGranted: true)
        policy.connect(peer: "peer-a")
        precondition(policy.allowed && !policy.enabled)
        policy.connect(peer: "peer-b")
        precondition(!policy.allowed && !policy.enabled)
        policy.allow()
        policy.activate(osGranted: true)
        policy.revoke(peer: "peer-a")
        precondition(policy.allowed && policy.enabled)
        policy.revoke(peer: "peer-b")
        precondition(!policy.allowed && !policy.enabled)
        policy.connect(peer: "peer-a")
        precondition(!policy.allowed)
        policy.allow()
        policy.activate(osGranted: true)
        let restored = MicrophonePolicy(defaults: defaults)
        restored.connect(peer: "peer-a")
        precondition(restored.allowed && !restored.enabled)
        restored.connect(peer: nil)
        restored.allow()
        restored.activate(osGranted: true)
        precondition(!restored.allowed && !restored.enabled)
        restored.connect(peer: "peer-a")
        precondition(restored.allowed && !restored.enabled)
        let pcm = Data((0..<1920).map { UInt8($0 % 256) })
        let expected = Data([77, 73, 67, 49, 128, 187, 0, 0, 1, 0, 1, 0]) + pcm
        precondition(MicrophonePacket.encode(pcm: pcm) == expected)
        precondition(MicrophonePacket.encode(pcm: Data(count: 1919)) == nil)
        precondition(MicrophonePacket.encode(pcm: Data(count: 1921)) == nil)
        print("Microphone checks passed")
    }
}
