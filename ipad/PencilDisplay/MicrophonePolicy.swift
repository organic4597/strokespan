import Foundation

@MainActor
final class MicrophonePolicy {
    private let defaults: UserDefaults
    private let key = "microphoneAllowedPeers"
    private var peer: String?
    private(set) var enabled = false

    init(defaults: UserDefaults = .standard) {
        self.defaults = defaults
    }

    func connect(peer: String?) {
        enabled = false
        self.peer = peer.flatMap { $0.isEmpty ? nil : $0 }
    }

    var allowed: Bool {
        guard let peer else { return false }
        return (defaults.stringArray(forKey: key) ?? []).contains(peer)
    }

    func allow() {
        guard let peer else { return }
        var peers = Set(defaults.stringArray(forKey: key) ?? [])
        peers.insert(peer)
        defaults.set(Array(peers), forKey: key)
    }

    func activate(osGranted: Bool) {
        enabled = allowed && osGranted
    }

    func stop() {
        enabled = false
    }

    func revoke(peer: String) {
        var peers = Set(defaults.stringArray(forKey: key) ?? [])
        peers.remove(peer)
        defaults.set(Array(peers), forKey: key)
        if self.peer == peer { enabled = false }
    }
}

struct MicrophonePacket {
    static func encode(pcm: Data) -> Data? {
        guard pcm.count == 1920 else { return nil }
        return Data([77, 73, 67, 49, 128, 187, 0, 0, 1, 0, 1, 0]) + pcm
    }
}
