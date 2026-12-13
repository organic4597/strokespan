import AppKit

@main
struct HostChecks {
    @MainActor static func main() {
        let suite = "StrokeSpan.test." + UUID().uuidString
        let defaults = UserDefaults(suiteName: suite)!
        defer { defaults.removePersistentDomain(forName: suite) }
        var prefs = Preferences.load(defaults)
        precondition(prefs.fps == 60 && !prefs.input && prefs.hardware)
        prefs.fps = 30
        prefs.hardware = false
        prefs.preset = .sharp
        prefs.save(defaults)
        let restored = Preferences.load(defaults)
        precondition(restored.fps == 30 && !restored.hardware && restored.preset.edge == 1920)
        prefs.fps = 0
        prefs.save(defaults)
        precondition(Preferences.load(defaults).fps == 60)
        precondition(ss_login("", "") != 0)
        precondition(MemoryLayout<SSOptions>.stride == 32)
        var options = SSOptions(device: 0, display: 0, code: -1, fps: 0, edge: 1600,
                                quality: 78, input: false, hardware: true, account: false)
        precondition(!ss_host_start(options, 0, 0))
        options.fps = 60
        options.code = 1_000_000
        precondition(!ss_host_start(options, 0, 0))
        let status: SessionStatus? = decode(ss_host_status())
        precondition(status?.active == false && status?.format == nil)
        ss_host_stop()
        let scan: Scan? = decode(ss_usb_probe())
        precondition(scan?.devices != nil || scan?.error != nil)
        _ = NSApplication.shared
        let asset = Release.Asset(id: "macos-arm64", filename: Release.file, available: true,
            sha256: "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad", size_bytes: 3)
        let demo = Release(version: "v0.10.0", assets: [asset])
        precondition(demo.newer(than: "0.9.9") && demo.newer(than: "0.10.0-beta.1"))
        precondition(!demo.newer(than: "0.10.0") && !demo.newer(than: "1.0.0"))
        precondition(!Release(version: "v1.1.0-beta.1", assets: []).newer(than: "0.9.0"))
        precondition(!Release(version: "v1.stable.0", assets: []).newer(than: "0.9.0"))
        let beta = Release(version: "v0.4.1-beta.2", assets: [asset])
        precondition(beta.newer(than: "0.4.1-beta.1"))
        precondition(!beta.newer(than: "0.4.1-beta.2"))
        precondition(!beta.newer(than: "0.4.0"))
        precondition(!beta.newer(than: "0.4.1"))
        precondition(demo.verified(Data("abc".utf8)) && !demo.verified(Data("abd".utf8)))
        precondition(!demo.verified(Data("ab".utf8)))
        let prompt = Updates().prompt(for: demo)
        precondition(prompt.messageText.contains(demo.version))
        precondition(prompt.buttons.map { $0.title } == ["업데이트 다운로드", "나중에", "이 버전 건너뛰기"])
        print("Preferences, native USB bridge, update dialog and digest checks passed.")
    }
}
