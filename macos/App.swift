import SwiftUI

@main
@MainActor final class StrokeSpanApp: NSObject, NSApplicationDelegate, NSWindowDelegate, NSMenuDelegate {
    private let host = Host()
    private var window: NSWindow!
    private var statusItem: NSStatusItem!
    private let summary = NSMenuItem()
    private let stopItem = NSMenuItem()
    private var quitting = false
    private var wasActive = false

    static func main() {
        // Preserve the old launcher's CLI behavior, but ignore Finder arguments.
        if let flag = CommandLine.arguments.dropFirst().first,
           flag.hasPrefix("-"), !flag.hasPrefix("-psn"), !flag.hasPrefix("-NS"), !flag.hasPrefix("-Apple") {
            let cli = Bundle.main.executableURL!.deletingLastPathComponent().appendingPathComponent("pencil-display")
            execv(cli.path, CommandLine.unsafeArgv)
            perror("pencil-display")
            exit(1)
        }
        installOverlayCallbacks()
        let app = NSApplication.shared
        let delegate = StrokeSpanApp()
        app.setActivationPolicy(.regular)
        app.delegate = delegate
        withExtendedLifetime(delegate) { app.run() }
    }

    func applicationDidFinishLaunching(_ notification: Notification) {
        installMenus()
        host.refresh()
        let view = NSHostingView(rootView: ConnectionView(host: host))
        window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 920, height: 596),
                          styleMask: [.titled, .closable, .miniaturizable, .fullSizeContentView],
                          backing: .buffered, defer: false)
        window.title = "StrokeSpan"
        window.titleVisibility = .hidden
        window.titlebarAppearsTransparent = true
        window.isReleasedWhenClosed = false
        window.isMovableByWindowBackground = true
        window.contentView = view
        window.delegate = self
        window.center()
        openWindow()
        host.scan()
        host.updates.canNotify = { [weak self] in
            guard let self else { return false }
            return !host.active && !host.showingSettings && window.isVisible && NSApp.isActive
        }
        host.updates.check()
        Timer.scheduledTimer(withTimeInterval: 86400, repeats: true) { [weak self] _ in
            Task { @MainActor in self?.host.updates.check() }
        }
        NSWorkspace.shared.notificationCenter.addObserver(self, selector: #selector(sleeping),
            name: NSWorkspace.willSleepNotification, object: nil)
        let timer = Timer(timeInterval: 0.35, target: self, selector: #selector(tick), userInfo: nil, repeats: true)
        RunLoop.main.add(timer, forMode: .common)
    }

    func applicationDidBecomeActive(_ notification: Notification) { host.refresh() }
    func applicationDidChangeScreenParameters(_ notification: Notification) { host.refresh() }
    func applicationShouldHandleReopen(_ sender: NSApplication, hasVisibleWindows flag: Bool) -> Bool {
        if !flag { openWindow() }
        return true
    }

    @objc private func tick() {
        host.updates.presentIfReady()
        if window.isVisible || host.active { host.tick() }
        if wasActive != host.active {
            wasActive = host.active
            statusItem.button?.image = NSImage(systemSymbolName: host.active ? "stop.circle.fill" : "ipad.and.arrow.forward",
                                              accessibilityDescription: "StrokeSpan")
                ?? NSImage(systemSymbolName: "display", accessibilityDescription: "StrokeSpan")
        }
    }

    @objc private func sleeping() { host.stop(reason: "잠자기 모드로 전환되어 공유를 중지했습니다.") }
    @objc private func openWindow() {
        window.makeKeyAndOrderFront(nil)
        NSApp.activate(ignoringOtherApps: true)
    }
    @objc private func settings() {
        openWindow()
        host.showingSettings = true
    }
    @objc private func checkUpdates() {
        openWindow()
        host.updates.check(manual: true)
    }
    @objc private func stopSharing() { host.stop() }
    func windowWillClose(_ notification: Notification) {
        host.code = ""
        if !host.prefs.stayOpen { NSApp.terminate(nil) }
    }

    func applicationShouldTerminate(_ sender: NSApplication) -> NSApplication.TerminateReply {
        guard host.active else { return .terminateNow }
        if !quitting {
            quitting = true
            host.onStopped = { sender.reply(toApplicationShouldTerminate: true) }
            host.stop()
        }
        return .terminateLater
    }

    private func installMenus() {
        let menu = NSMenu()
        let appMenu = NSMenu()
        let root = menu.addItem(withTitle: "StrokeSpan", action: nil, keyEquivalent: "")
        root.submenu = appMenu
        appMenu.addItem(withTitle: "설정…", action: #selector(settings), keyEquivalent: ",").target = self
        appMenu.addItem(withTitle: "업데이트 확인…", action: #selector(checkUpdates), keyEquivalent: "").target = self
        appMenu.addItem(withTitle: "창 닫기", action: #selector(NSWindow.performClose(_:)), keyEquivalent: "w")
        appMenu.addItem(.separator())
        appMenu.addItem(withTitle: "StrokeSpan 종료", action: #selector(NSApplication.terminate(_:)), keyEquivalent: "q")
        let edit = NSMenu(title: "편집")
        menu.addItem(withTitle: "편집", action: nil, keyEquivalent: "").submenu = edit
        edit.addItem(withTitle: "잘라내기", action: #selector(NSText.cut(_:)), keyEquivalent: "x")
        edit.addItem(withTitle: "복사", action: #selector(NSText.copy(_:)), keyEquivalent: "c")
        edit.addItem(withTitle: "붙여넣기", action: #selector(NSText.paste(_:)), keyEquivalent: "v")
        edit.addItem(withTitle: "모두 선택", action: #selector(NSText.selectAll(_:)), keyEquivalent: "a")
        NSApp.mainMenu = menu

        statusItem = NSStatusBar.system.statusItem(withLength: NSStatusItem.variableLength)
        statusItem.button?.image = NSImage(systemSymbolName: "display", accessibilityDescription: "StrokeSpan")
        statusItem.button?.toolTip = "StrokeSpan"
        let popup = NSMenu()
        popup.delegate = self
        popup.addItem(summary)
        popup.addItem(.separator())
        popup.addItem(withTitle: "StrokeSpan 열기", action: #selector(openWindow), keyEquivalent: "").target = self
        popup.addItem(withTitle: "설정…", action: #selector(settings), keyEquivalent: "").target = self
        stopItem.target = self
        stopItem.action = #selector(stopSharing)
        popup.addItem(stopItem)
        popup.addItem(.separator())
        popup.addItem(withTitle: "종료", action: #selector(NSApplication.terminate(_:)), keyEquivalent: "q")
        statusItem.menu = popup
    }

    func menuWillOpen(_ menu: NSMenu) {
        summary.title = host.phase + (host.screen.map { " · " + $0.name } ?? "")
        stopItem.title = host.wireless ? "무선 공유 중지" : host.format == nil ? "연결 취소" : "공유 중지"
        stopItem.isHidden = !host.active
    }
}
