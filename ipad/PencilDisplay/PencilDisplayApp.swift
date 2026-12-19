import AVFoundation
import SwiftUI
import UIKit

@main
struct PencilDisplayApp: App {
    var body: some Scene {
        WindowGroup {
            DisplayScreen()
        }
    }
}

@MainActor
final class HostThumbnailStore: ObservableObject {
    static let shared = HostThumbnailStore()
    @Published private(set) var revision = 0
    private var cache: [String: UIImage] = [:]
    private let queue = DispatchQueue(label: "strokespan.thumbs", qos: .utility)

    private var directory: URL? {
        let base = FileManager.default.urls(for: .cachesDirectory, in: .userDomainMask).first
        let dir = base?.appendingPathComponent("host-thumbs", isDirectory: true)
        if let dir {
            try? FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        }
        return dir
    }

    private func fileURL(for hostID: String) -> URL? {
        let safe = hostID.filter { $0.isLetter || $0.isNumber || $0 == "-" || $0 == "_" }
        guard !safe.isEmpty else { return nil }
        return directory?.appendingPathComponent(safe + ".jpg")
    }

    func image(for hostID: String) -> UIImage? {
        if let cached = cache[hostID] { return cached }
        guard let url = fileURL(for: hostID),
              let data = try? Data(contentsOf: url),
              let img = UIImage(data: data) else { return nil }
        cache[hostID] = img
        return img
    }

    func save(_ image: UIImage, for hostID: String) {
        guard let url = fileURL(for: hostID) else { return }
        let size = image.size
        guard size.width > 0, size.height > 0 else { return }
        let maxEdge: CGFloat = 640
        let scale = min(1, maxEdge / max(size.width, size.height))
        let target = CGSize(width: max(1, (size.width * scale).rounded()),
                            height: max(1, (size.height * scale).rounded()))
        queue.async { [weak self] in
            let format = UIGraphicsImageRendererFormat()
            format.scale = 1
            let resized = UIGraphicsImageRenderer(size: target, format: format).image { _ in
                image.draw(in: CGRect(origin: .zero, size: target))
            }
            guard let data = resized.jpegData(compressionQuality: 0.65) else { return }
            try? data.write(to: url, options: .atomic)
            DispatchQueue.main.async {
                guard let self else { return }
                self.cache[hostID] = resized
                self.revision &+= 1
            }
        }
    }

    func remove(for hostID: String) {
        cache.removeValue(forKey: hostID)
        if let url = fileURL(for: hostID) {
            try? FileManager.default.removeItem(at: url)
        }
        revision &+= 1
    }
}

enum StudioTheme {
    static func rail(_ dark: Bool) -> Color {
        dark ? Color(red: 20/255, green: 20/255, blue: 23/255) : Color(red: 235/255, green: 235/255, blue: 239/255)
    }
    static func canvas(_ dark: Bool) -> Color {
        dark ? Color(red: 17/255, green: 17/255, blue: 19/255) : Color(red: 247/255, green: 247/255, blue: 248/255)
    }
    static func surface(_ dark: Bool) -> Color {
        dark ? Color(red: 24/255, green: 24/255, blue: 27/255) : .white
    }
    static func inset(_ dark: Bool) -> Color {
        dark ? Color(red: 31/255, green: 31/255, blue: 35/255) : Color(red: 242/255, green: 242/255, blue: 245/255)
    }
    static func line(_ dark: Bool) -> Color {
        dark ? Color(red: 39/255, green: 39/255, blue: 42/255) : Color(red: 220/255, green: 220/255, blue: 224/255)
    }
    static func accent(_ dark: Bool) -> Color {
        dark ? Color(red: 59/255, green: 130/255, blue: 246/255) : Color(red: 29/255, green: 78/255, blue: 216/255)
    }
}

private struct DisplayScreen: View {
    @Environment(\.colorScheme) private var colorScheme
    @AppStorage("appLanguage") private var appLanguage = Locale.preferredLanguages.first?.hasPrefix("ko") == true ? "ko" : "en"
    @Environment(\.displayScale) private var displayScale
    private var dark: Bool { colorScheme == .dark }
    private func L(_ ko: String, _ en: String) -> String { appLanguage == "en" ? en : ko }
    @AppStorage("adaptiveVideoQuality") private var adaptiveQuality = true
    @Environment(\.scenePhase) private var scenePhase
    @Environment(\.openURL) private var openURL
    @StateObject private var connection = DisplayConnection()
    @StateObject private var center = LoginCenter()
    @StateObject private var usb = USBConnection()
    @StateObject private var settings = AppSettings.shared
    @State private var showSettings = false
    @State private var isSignUpMode = false
    @State private var useUSBWithoutAccount = false
    @AppStorage("inputMode") private var mode: InputMode = .tap
    @AppStorage("annotationMirrorToPC") private var mirrorAnnotations = false
    @State private var erasing = false
    @State private var writingMode = false
    private var virtualPen: Bool { usb.active ? usb.virtualPen : connection.virtualPen }
    @State private var barCollapsed = false
    @State private var snapshot: UIImage?
    @State private var requestID = UUID()
    @State private var heldFrame: UIImage?
    @State private var linkText = ""
    @State private var showManualLAN = false
    @State private var hostPendingDelete: RegisteredHost?
    @State private var confirmDisconnect = false
    @State private var setupTab = 0 // 0: Wi-Fi, 1: USB, 2: Manual LAN
    @AppStorage("railCollapsed") private var railCollapsed = false
    @AppStorage("devMode") private var devMode = (Bundle.main.infoDictionary?["CFBundleShortVersionString"] as? String ?? "").contains("beta")
    @StateObject private var thumbnails = HostThumbnailStore.shared
    @State private var lastThumbSave: Date = .distantPast
    @State private var didAutoConnect = false

    /// Keeps the last picture on screen while the connection recovers, so a
    /// dropped socket never throws the user back to a setup form mid-drawing.
    private var displayedFrame: UIImage? { usb.frame ?? connection.frame ?? heldFrame }
    private var isConnecting: Bool { connection.status == .connecting }

    var body: some View {
        Group {
            if let snapshot {
                AnnotationCanvas(
                    frame: snapshot,
                    send: { sample in
                        if usb.active { usb.send(sample) } else { connection.send(sample) }
                    },
                    mirrorToPC: $mirrorAnnotations
                ) { self.snapshot = nil }
            } else if let frame = displayedFrame {
                stream(frame)
            } else if !center.signedIn && !useUSBWithoutAccount {
                authLanding
            } else {
                setup
            }
        }
        .background {
            GeometryReader { proxy in
                Color.clear
                    .onAppear { updateViewport(proxy.size) }
                    .onChange(of: proxy.size) { updateViewport($0) }
                    .onChange(of: barCollapsed) { _ in updateViewport(proxy.size) }
                    .onChange(of: displayScale) { _ in updateViewport(proxy.size) }
            }
        }
        .onChange(of: adaptiveQuality) { enabled in
            connection.setAdaptiveQuality(enabled)
            usb.setAdaptiveQuality(enabled)
        }
        .onReceive(NotificationCenter.default.publisher(for: .strokeSpanPCMRequired)) { notification in
            if let id = notification.object as? UUID { connection.usePCM(for: id) }
        }
        .onChange(of: connection.frame) { frame in
            if let frame { heldFrame = frame }
        }
        .onChange(of: usb.active) { active in
            if active { heldFrame = nil }
        }
        .onChange(of: center.signedIn) { signedIn in
            if signedIn { useUSBWithoutAccount = false }
        }
        .onChange(of: virtualPen) { _ in erasing = false }
        .onChange(of: mode) { _ in erasing = false }
        .onChange(of: writingMode) { _ in sendOverlay(.clear) }
        .onChange(of: connection.status) { status in
            UIApplication.shared.isIdleTimerDisabled = status == .streaming || usb.active
        }
        .overlay(alignment: .bottom) {
            MicrophoneStopButton(mic: usb.active ? usb.microphone : connection.microphone)
        }
        .sheet(isPresented: $showSettings) {
            SettingsSheet(settings: settings, adaptiveQuality: $adaptiveQuality, mode: $mode, mic: usb.active ? usb.microphone : connection.microphone)
        }
        .onReceive(NotificationCenter.default.publisher(for: AVAudioSession.interruptionNotification)) { _ in
            connection.microphone.stop()
            usb.microphone.stop()
        }
        .onChange(of: scenePhase) { phase in
            if phase == .active {
                Task { await center.restore(); await center.checkForUpdates() }
                return
            }
            if phase == .inactive {
                if connection.microphone.active { connection.microphone.stop() }
                if usb.microphone.active { usb.microphone.stop() }
            }
            guard phase == .background else { return }
            writingMode = false
            connection.microphone.stop()
            usb.microphone.stop()
            requestID = UUID()
            center.stopAutoRefresh()
            heldFrame = nil
            connection.disconnect()
            usb.stop()
        }
    }

    // MARK: - Streaming

    private func updateViewport(_ size: CGSize) {
        let width = Int(size.width * displayScale)
        let height = Int((size.height - (barCollapsed ? 0 : 52)) * displayScale)
        guard width >= 128, height >= 128 else { return }
        let view = VideoViewport(width: width, height: height, adaptive: adaptiveQuality)
        connection.updateViewport(view)
        usb.viewport = view
    }

    private func sendOverlay(_ command: PenSample.OverlayCommand) {
        let sample = PenSample.command(command)
        if usb.active { usb.send(sample) } else { connection.send(sample) }
    }

    private var streamHealthColor: Color {
        let fps = usb.active ? usb.liveFPS : connection.liveFPS
        if !usb.active, let rtt = connection.rttMS {
            if rtt >= 100 || fps < 25 { return .red }
            if rtt >= 50 || fps < 45 { return .orange }
            return .green
        }
        if fps >= 45 { return .green }
        if fps >= 25 { return .orange }
        return .red
    }

    private var streamMetrics: String {
        var labels = [String]()
        if writingMode { labels.append("Write") }
        if let latency = usb.active ? usb.decodeLatencyMS : connection.decodeLatencyMS {
            labels.append("Decode \(latency) ms")
        }
        if !usb.active, let rtt = connection.rttMS { labels.append("RTT \(rtt) ms") }
        return labels.isEmpty ? mode.summary : labels.joined(separator: " · ")
    }

    private func stream(_ frame: UIImage) -> some View {
        VStack(spacing: 0) {
            if !barCollapsed {
                HStack(spacing: 12) {
                    HStack(spacing: 8) {
                        HStack(spacing: 5) {
                            Circle()
                                .fill(streamHealthColor)
                                .frame(width: 7, height: 7)
                            Text(usb.active ? "USB · \(usb.liveFPS) fps" : "Wi-Fi · \(connection.liveFPS) fps")
                                .font(.caption.monospacedDigit().weight(.semibold))
                        }
                        .padding(.horizontal, 9)
                        .padding(.vertical, 4)
                        .background(Color.secondary.opacity(0.16), in: Capsule())
                        Text(streamMetrics)
                            .font(.caption.monospacedDigit())
                            .foregroundStyle(.secondary)
                            .lineLimit(1)
                    }
                    Spacer(minLength: 8)
                    if !writingMode {
                        Picker("Input mode", selection: $mode) {
                            ForEach(InputMode.allCases) { mode in
                                Text(mode.title).tag(mode)
                            }
                        }
                        .pickerStyle(.segmented)
                        .controlSize(.large)
                        .frame(width: 220)
                        if virtualPen && mode == .pen {
                            Button { erasing.toggle() } label: {
                                Image(systemName: erasing ? "eraser.fill" : "eraser")
                                    .frame(width: 44, height: 44)
                            }
                            .accessibilityLabel("Eraser")
                            .accessibilityValue(erasing ? "On" : "Off")
                        }
                    }
                    Button {
                        writingMode.toggle()
                    } label: {
                        Label(L("필기", "Write"), systemImage: writingMode ? "pencil.circle.fill" : "pencil.circle")
                            .font(.subheadline.weight(.semibold))
                            .padding(.horizontal, 10)
                            .frame(height: 34)
                            .background(writingMode ? StudioTheme.accent(dark) : StudioTheme.inset(dark), in: RoundedRectangle(cornerRadius: 6))
                            .overlay(RoundedRectangle(cornerRadius: 6).stroke(writingMode ? Color.clear : StudioTheme.line(dark), lineWidth: 1))
                            .foregroundStyle(writingMode ? Color.white : Color.primary)
                    }
                    .buttonStyle(.plain)
                    .accessibilityLabel("Writing mode")
                    .accessibilityValue(writingMode ? "On" : "Off")
                    Button {
                        settings.audioMuted.toggle()
                    } label: {
                        Image(systemName: (settings.audioMuted || !settings.audioEnabled) ? "speaker.slash.fill" : "speaker.wave.2.fill")
                            .font(.body)
                            .foregroundStyle((settings.audioMuted || !settings.audioEnabled) ? .secondary : .primary)
                            .frame(width: 38, height: 44)
                    }
                    .accessibilityLabel(settings.audioMuted ? "Unmute PC audio" : "Mute PC audio")
                    Button {
                        writingMode = false
                        snapshot = frame
                    } label: {
                        Image(systemName: "pencil.and.outline").frame(width: 44, height: 44)
                    }
                    .accessibilityLabel("Annotate a local snapshot")
                    Button {
                        showSettings = true
                    } label: {
                        Image(systemName: "gearshape")
                            .font(.body)
                            .frame(width: 38, height: 44)
                    }
                    .accessibilityLabel("Settings")
                    Button {
                        withAnimation(.easeInOut(duration: 0.18)) { barCollapsed = true }
                    } label: {
                        Image(systemName: "chevron.up.circle")
                            .font(.title3)
                            .frame(width: 40, height: 44)
                    }
                    .accessibilityLabel("Hide toolbar")
                    Button {
                        confirmDisconnect = true
                    } label: {
                        Image(systemName: "xmark.circle.fill")
                            .font(.title3)
                            .frame(width: 44, height: 44)
                    }
                    .accessibilityLabel("Disconnect")
                    .confirmationDialog(
                        L("이 PC와의 연결을 해제할까요?", "Disconnect from this PC?"),
                        isPresented: $confirmDisconnect,
                        titleVisibility: .visible
                    ) {
                        Button(L("연결 해제", "Disconnect"), role: .destructive) {
                            if let id = connection.registeredHost, let current = displayedFrame {
                                thumbnails.save(current, for: id)
                            }
                            writingMode = false
                            heldFrame = nil
                            connection.disconnect()
                            usb.stop()
                        }
                        Button(L("취소", "Cancel"), role: .cancel) {}
                    }
                }
                .padding(.horizontal, 14)
                .frame(height: 48)
                .background(StudioTheme.surface(dark))
                .overlay(alignment: .bottom) { Rectangle().fill(StudioTheme.line(dark)).frame(height: 1) }
            }

            PencilSurface(
                frame: frame,
                mode: mode,
                virtualPen: virtualPen, erasing: erasing,
                writingMode: writingMode,
                connected: usb.active || connection.status == .streaming,
                send: { sample in
                    if usb.active { usb.send(sample) } else { connection.send(sample) }
                },
                sendSnapshot: { snapshot in
                    if usb.active { usb.send(snapshot) } else { connection.send(snapshot) }
                },
                onCycleMode: {
                    mode = mode.nextMode
                }
            )
            .onChange(of: connection.frame) { newFrame in
                guard let newFrame, let id = connection.registeredHost else { return }
                if Date().timeIntervalSince(lastThumbSave) >= 30 {
                    lastThumbSave = Date()
                    thumbnails.save(newFrame, for: id)
                }
            }
            .overlay(alignment: .bottomLeading) {
                if devMode && !usb.active {
                    let diag = connection.udpDiagnostics
                    let line = diag.active
                        ? diag.summaryLine
                        : "\(diag.stateLabel) \(connection.liveFPS)fps rtt:\(connection.rttMS ?? 0)ms dec:\(connection.decodeLatencyMS ?? 0)ms"
                    Text(line)
                        .font(.system(size: 11, weight: .medium, design: .monospaced))
                        .foregroundStyle(.white)
                        .padding(.horizontal, 8)
                        .padding(.vertical, 4)
                        .background(Color.black.opacity(0.68), in: RoundedRectangle(cornerRadius: 6))
                        .padding(10)
                        .allowsHitTesting(false)
                }
            }
            .overlay(alignment: .topTrailing) {
                if barCollapsed {
                    Button {
                        withAnimation(.easeInOut(duration: 0.18)) { barCollapsed = false }
                    } label: {
                        HStack(spacing: 6) {
                            Circle()
                                .fill(streamHealthColor)
                                .frame(width: 6, height: 6)
                            Label(writingMode ? "Write" : mode.title,
                                  systemImage: writingMode ? "pencil.circle.fill" : mode.symbol)
                                .font(.caption.weight(.semibold))
                        }
                        .padding(.horizontal, 12)
                        .padding(.vertical, 8)
                        .background(.ultraThinMaterial, in: Capsule())
                    }
                    .padding(12)
                    .accessibilityLabel("Show toolbar")
                }
            }
        }
        .background(.black)
        .overlay(alignment: .top) {
            if connection.status != .streaming && !usb.active {
                recoveryBanner.padding(.top, 64)
            }
        }
        .persistentSystemOverlays(.hidden)
    }

    @ViewBuilder private var recoveryBanner: some View {
        HStack(spacing: 10) {
            if isConnecting {
                ProgressView().controlSize(.small)
            }
            Text(recoveryText)
                .font(.footnote.weight(.medium))
            if connection.canRetryCurrent {
                Button("Retry") { connection.retryCurrent() }
                    .font(.footnote.weight(.semibold))
                    .frame(minHeight: 30)
            }
        }
        .padding(.horizontal, 16)
        .padding(.vertical, 8)
        .background(.regularMaterial, in: Capsule())
    }

    private var recoveryText: String {
        switch connection.status {
        case .connecting:
            if connection.attempt > 0 {
                return "Reconnecting to \(connection.remoteAddress ?? "the PC")… (\(connection.attempt)/3)"
            }
            return "Connecting…"
        case .failed(let message):
            return message
        case .idle, .streaming:
            return "Disconnected"
        }
    }

    // MARK: - Dedicated Login / Sign Up Landing

    private var authLanding: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 22) {
                HStack(alignment: .top) {
                    VStack(alignment: .leading, spacing: 6) {
                        Text("StrokeSpan")
                            .font(.largeTitle.bold())
                        Text(isSignUpMode ? "Create your account to connect Windows, macOS, and iPad." : "Sign in to connect your PCs wirelessly or over USB.")
                            .font(.subheadline)
                            .foregroundStyle(.secondary)
                    }
                    Spacer()
                    Button {
                        showSettings = true
                    } label: {
                        Image(systemName: "gearshape")
                            .font(.title3)
                            .frame(width: 40, height: 40)
                    }
                    .buttonStyle(.bordered)
                    .accessibilityLabel("Settings")
                }

                VStack(alignment: .leading, spacing: 14) {
                    Picker("Auth Mode", selection: $isSignUpMode) {
                        Text("Sign in").tag(false)
                        Text("Sign up").tag(true)
                    }
                    .pickerStyle(.segmented)

                    TextField("https://strokespan.pyochang.online", text: $center.address)
                        .textInputAutocapitalization(.never)
                        .autocorrectionDisabled()
                        .textFieldStyle(.roundedBorder)
                        .frame(minHeight: 44)
                        .accessibilityLabel("Login center address")

                    TextField("Account / Email", text: $center.email)
                        .keyboardType(.emailAddress)
                        .textInputAutocapitalization(.never)
                        .autocorrectionDisabled()
                        .textFieldStyle(.roundedBorder)
                        .frame(minHeight: 44)
                        .accessibilityLabel("Account")

                    SecureField(isSignUpMode ? "Password (min 8 chars)" : "Password", text: $center.password)
                        .textFieldStyle(.roundedBorder)
                        .frame(minHeight: 44)
                        .accessibilityLabel("Account password")
                        .onSubmit {
                            if !isSignUpMode { Task { await center.login() } }
                        }

                    if isSignUpMode {
                        SecureField("Confirm Password", text: $center.confirmPassword)
                            .textFieldStyle(.roundedBorder)
                            .frame(minHeight: 44)
                            .accessibilityLabel("Confirm password")
                            .onSubmit {
                                Task { await center.signup() }
                            }
                    }

                    if let error = center.error {
                        Label(error, systemImage: "exclamationmark.triangle")
                            .font(.footnote)
                            .foregroundStyle(.red)
                            .fixedSize(horizontal: false, vertical: true)
                    }

                    Button {
                        Task {
                            if isSignUpMode {
                                await center.signup()
                            } else {
                                await center.login()
                            }
                        }
                    } label: {
                        if center.busy {
                            ProgressView()
                                .frame(maxWidth: .infinity)
                        } else {
                            Text(isSignUpMode ? "Create Account" : "Sign in")
                                .frame(maxWidth: .infinity)
                        }
                    }
                    .buttonStyle(.borderedProminent)
                    .controlSize(.large)
                    .frame(minHeight: 44)
                    .disabled(
                        center.busy
                            || center.email.isEmpty
                            || center.password.isEmpty
                            || (isSignUpMode && center.confirmPassword.isEmpty)
                    )

                    Text("You stay signed in for 30 days without use; after that, sign in again.")
                        .font(.caption)
                        .foregroundStyle(.secondary)
                }
                .padding(20)
                .background(StudioTheme.surface(dark), in: RoundedRectangle(cornerRadius: 10))
            .overlay(RoundedRectangle(cornerRadius: 10).stroke(StudioTheme.line(dark), lineWidth: 1))

                VStack(spacing: 10) {
                    Divider()
                    Button {
                        useUSBWithoutAccount = true
                    } label: {
                        Label("Continue with USB cable only (no account)", systemImage: "cable.connector")
                            .frame(maxWidth: .infinity)
                    }
                    .buttonStyle(.bordered)
                    .controlSize(.large)
                    .frame(minHeight: 44)
                }
            }
            .frame(maxWidth: 460, alignment: .leading)
            .padding(24)
            .frame(maxWidth: .infinity)
        }
        .scrollDismissesKeyboard(.interactively)
    }

    // MARK: - Home / Account Setup

    private func navRow(_ idx: Int, _ title: String, _ symbol: String, live: Bool = false) -> some View {
        let selected = setupTab == idx
        return Button {
            setupTab = idx
        } label: {
            HStack(spacing: railCollapsed ? 0 : 10) {
                ZStack(alignment: .topTrailing) {
                    Image(systemName: symbol)
                        .font(.system(size: 15, weight: .medium))
                        .frame(width: 22, height: 22)
                    if railCollapsed && live {
                        Circle().fill(Color.green).frame(width: 6, height: 6).offset(x: 3, y: -2)
                    }
                }
                if !railCollapsed {
                    Text(title)
                        .font(.system(size: 14, weight: selected ? .semibold : .regular))
                        .lineLimit(1)
                    Spacer()
                    if live {
                        Circle().fill(Color.green).frame(width: 7, height: 7)
                    }
                }
            }
            .frame(maxWidth: .infinity)
            .padding(.horizontal, railCollapsed ? 0 : 10)
            .frame(height: 38)
            .foregroundStyle(selected ? StudioTheme.accent(dark) : Color.primary)
            .background(selected ? StudioTheme.surface(dark) : Color.clear, in: RoundedRectangle(cornerRadius: 6))
            .overlay(RoundedRectangle(cornerRadius: 6).stroke(selected ? StudioTheme.line(dark) : Color.clear, lineWidth: 1))
        }
        .buttonStyle(.plain)
        .accessibilityLabel(title)
    }

    private var setupWorkspace: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 18) {
                statusRow

                if let update = center.availableUpdate {
                    HStack(spacing: 12) {
                        Label(
                            L("새 버전: \(update.version)", "Update available: \(update.version)"),
                            systemImage: "arrow.down.circle"
                        )
                        .font(.subheadline.weight(.semibold))
                        .foregroundStyle(StudioTheme.accent(dark))
                        Spacer()
                        if let url = update.installURL {
                            Button(L("업데이트", "Update")) { openURL(url) }
                                .buttonStyle(.borderedProminent)
                                .controlSize(.small)
                        }
                    }
                    .padding(12)
                    .background(StudioTheme.surface(dark), in: RoundedRectangle(cornerRadius: 8))
                    .overlay(RoundedRectangle(cornerRadius: 8).stroke(StudioTheme.accent(dark).opacity(0.4), lineWidth: 1))
                }

                switch setupTab {
                case 1:
                    usbCard
                case 2:
                    VStack(alignment: .leading, spacing: 16) {
                        if connection.hasSavedLink {
                            HStack(spacing: 10) {
                                Button(L("이전 링크로 재연결", "Reconnect saved link")) { connectSaved() }
                                    .buttonStyle(.borderedProminent)
                                    .controlSize(.large)
                                    .frame(minHeight: 44)
                                    .disabled(isConnecting)
                                Button(L("저장 정보 삭제", "Forget"), role: .destructive) {
                                    connection.forget()
                                }
                                .buttonStyle(.bordered)
                                .frame(minHeight: 44)
                            }
                            Divider()
                        }
                        linkEntry
                    }
                    .padding(18)
                    .background(StudioTheme.surface(dark), in: RoundedRectangle(cornerRadius: 10))
                    .overlay(RoundedRectangle(cornerRadius: 10).stroke(StudioTheme.line(dark), lineWidth: 1))
                default:
                    centerEntry
                }
            }
            .frame(maxWidth: 620, alignment: .leading)
            .padding(24)
            .frame(maxWidth: .infinity, alignment: .leading)
        }
        .background(StudioTheme.canvas(dark))
    }

    private var setup: some View {
        GeometryReader { geo in
            if geo.size.width >= 760 {
                HStack(spacing: 0) {
                    VStack(alignment: railCollapsed ? .center : .leading, spacing: 8) {
                        HStack(spacing: 6) {
                            if !railCollapsed {
                                Text("StrokeSpan")
                                    .font(.system(size: 16, weight: .bold))
                                    .lineLimit(1)
                                Spacer()
                            }
                            Button {
                                withAnimation(.easeOut(duration: 0.18)) {
                                    railCollapsed.toggle()
                                }
                            } label: {
                                Image(systemName: "sidebar.left")
                                    .font(.system(size: 14, weight: .medium))
                                    .frame(width: 32, height: 32)
                            }
                            .buttonStyle(.plain)
                            .foregroundStyle(.secondary)
                            .accessibilityLabel(railCollapsed ? L("메뉴 펼치기", "Expand sidebar") : L("메뉴 접기", "Collapse sidebar"))
                        }
                        .padding(.horizontal, railCollapsed ? 0 : 6)
                        .padding(.bottom, 12)

                        navRow(0, L("무선 (Wi-Fi)", "Wi-Fi"), "wifi", live: connection.status == .streaming)
                        navRow(1, L("USB 유선", "USB"), "cable.connector", live: usb.active || usb.listening)
                        navRow(2, L("수동 LAN", "Manual LAN"), "link")

                        Spacer()

                        Divider().padding(.vertical, 6)

                        if !center.signedIn && !railCollapsed {
                            Button {
                                useUSBWithoutAccount = false
                            } label: {
                                Label(L("계정 로그인", "Sign in"), systemImage: "person.crop.circle")
                                    .frame(maxWidth: .infinity, alignment: .leading)
                            }
                            .buttonStyle(.bordered)
                            .frame(minHeight: 38)
                        }

                        if railCollapsed {
                            Button {
                                appLanguage = appLanguage == "en" ? "ko" : "en"
                            } label: {
                                Text(appLanguage == "en" ? "KO" : "EN")
                                    .font(.caption2.weight(.semibold))
                                    .frame(width: 36, height: 32)
                            }
                            .buttonStyle(.bordered)
                            Button {
                                showSettings = true
                            } label: {
                                Image(systemName: "gearshape")
                                    .frame(width: 36, height: 32)
                            }
                            .buttonStyle(.bordered)
                            .accessibilityLabel(L("설정", "Settings"))
                        } else {
                            HStack(spacing: 8) {
                                Button {
                                    appLanguage = appLanguage == "en" ? "ko" : "en"
                                } label: {
                                    Text(appLanguage == "en" ? "한국어" : "EN")
                                        .font(.caption.weight(.semibold))
                                        .frame(maxWidth: .infinity)
                                        .frame(height: 34)
                                }
                                .buttonStyle(.bordered)

                                Button {
                                    showSettings = true
                                } label: {
                                    Image(systemName: "gearshape")
                                        .frame(width: 38, height: 34)
                                }
                                .buttonStyle(.bordered)
                                .accessibilityLabel(L("설정", "Settings"))
                            }
                        }
                    }
                    .padding(railCollapsed ? 8 : 14)
                    .frame(width: railCollapsed ? 52 : 232)
                    .frame(maxHeight: .infinity, alignment: .topLeading)
                    .background(StudioTheme.rail(dark))
                    .overlay(alignment: .trailing) {
                        Rectangle().fill(StudioTheme.line(dark)).frame(width: 1)
                    }

                    setupWorkspace
                }
            } else {
                VStack(spacing: 0) {
                    VStack(spacing: 12) {
                        HStack {
                            Text("StrokeSpan")
                                .font(.system(size: 18, weight: .bold))
                            Spacer()
                            Button {
                                appLanguage = appLanguage == "en" ? "ko" : "en"
                            } label: {
                                Text(appLanguage == "en" ? "한국어" : "EN")
                                    .font(.caption.weight(.semibold))
                            }
                            .buttonStyle(.bordered)
                            .frame(minHeight: 36)
                            Button {
                                showSettings = true
                            } label: {
                                Image(systemName: "gearshape")
                                    .frame(width: 36, height: 36)
                            }
                            .buttonStyle(.bordered)
                            .accessibilityLabel(L("설정", "Settings"))
                        }
                        Picker("", selection: $setupTab) {
                            Text(L("무선", "Wi-Fi")).tag(0)
                            Text("USB").tag(1)
                            Text("LAN").tag(2)
                        }
                        .pickerStyle(.segmented)
                    }
                    .padding(.horizontal, 16)
                    .padding(.vertical, 12)
                    .background(StudioTheme.surface(dark))
                    .overlay(alignment: .bottom) {
                        Rectangle().fill(StudioTheme.line(dark)).frame(height: 1)
                    }

                    setupWorkspace
                }
            }
        }
        .scrollDismissesKeyboard(.interactively)
        .refreshable { await center.refresh() }
        .alert(
            "Remove PC from account?",
            isPresented: Binding(
                get: { hostPendingDelete != nil },
                set: { if !$0 { hostPendingDelete = nil } }
            ),
            presenting: hostPendingDelete
        ) { host in
            Button("Remove", role: .destructive) {
                let id = host.id
                hostPendingDelete = nil
                connection.microphone.revoke("account:" + id)
                Task { await center.deleteHost(id) }
            }
            Button("Cancel", role: .cancel) {
                hostPendingDelete = nil
            }
        } message: { host in
            Text("Remove \"\(host.name)\" from your account? If this PC is still in use, you will need to register and approve it again.")
        }
        .onAppear {
            UIApplication.shared.isIdleTimerDisabled = false
            Task { await center.restore(); await center.checkForUpdates() }
            if !didAutoConnect, !usb.listening, !center.signedIn, connection.hasSavedLink, connection.status == .idle {
                didAutoConnect = true
            }
        }
    }

    @ViewBuilder private var statusRow: some View {
        switch connection.status {
        case .failed(let message):
            HStack(spacing: 12) {
                Label(message, systemImage: "exclamationmark.triangle.fill")
                    .font(.subheadline)
                    .foregroundStyle(.red)
                    .fixedSize(horizontal: false, vertical: true)
                Spacer(minLength: 8)
                if connection.canRetryCurrent {
                    Button("Retry") { connection.retryCurrent() }
                        .buttonStyle(.bordered)
                        .frame(minHeight: 44)
                }
            }
            .padding(12)
            .background(StudioTheme.surface(dark), in: RoundedRectangle(cornerRadius: 10))
            .overlay(RoundedRectangle(cornerRadius: 10).stroke(StudioTheme.line(dark), lineWidth: 1))
        case .connecting:
            HStack(spacing: 10) {
                ProgressView()
                Text(connectingText)
                    .font(.subheadline)
                    .foregroundStyle(.secondary)
            }
        case .idle:
            if connection.hasSavedLink, let address = connection.remoteAddress {
                HStack {
                    Text("Last direct connection: \(address)")
                        .font(.footnote)
                        .foregroundStyle(.secondary)
                    Spacer()
                    Button("Reconnect") { connectSaved() }
                        .font(.footnote.weight(.semibold))
                        .frame(minHeight: 36)
                }
            }
        case .streaming:
            EmptyView()
        }
    }

    private var connectingText: String {
        let target = connection.remoteAddress ?? "the PC"
        if connection.attempt > 0 {
            return "Reconnecting to \(target)… (\(connection.attempt)/3)"
        }
        return "Connecting to \(target)…"
    }

    private var linkEntry: some View {
        VStack(alignment: .leading, spacing: 14) {
            Text("Pairing link")
                .font(.headline)
            SecureField("Paste the wss:// link from the PC", text: $linkText)
                .textFieldStyle(.roundedBorder)
                .textInputAutocapitalization(.never)
                .autocorrectionDisabled()
                .font(.callout.monospaced())
                .frame(minHeight: 44)
                .onSubmit(connect)
            Button("Connect", action: connect)
                .buttonStyle(.borderedProminent)
                .controlSize(.large)
                .frame(minHeight: 44)
                .disabled(
                    linkText.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty || isConnecting
                )
            Text("Start the host on the PC and copy the wss:// line it prints. Both devices must be on the same network.")
                .font(.footnote)
                .foregroundStyle(.secondary)
                .fixedSize(horizontal: false, vertical: true)
        }
    }

    private var usbCard: some View {
        VStack(alignment: .leading, spacing: 12) {
            HStack(alignment: .center, spacing: 8) {
                Label(L("USB 유선 연결", "USB Wired"), systemImage: "cable.connector")
                    .font(.headline)
                Spacer()
                HStack(spacing: 6) {
                    Circle()
                        .fill(usb.active ? Color.green : (usb.listening ? StudioTheme.accent(dark) : Color.secondary.opacity(0.5)))
                        .frame(width: 7, height: 7)
                    Text(usb.active ? L("연결됨", "Connected") : (usb.listening ? L("대기 중", "Listening") : L("꺼짐", "Off")))
                        .font(.caption.weight(.semibold))
                        .foregroundStyle(usb.active ? .green : (usb.listening ? StudioTheme.accent(dark) : .secondary))
                }
                .padding(.horizontal, 9)
                .padding(.vertical, 4)
                .background(StudioTheme.inset(dark), in: Capsule())
                .overlay(Capsule().stroke(StudioTheme.line(dark), lineWidth: 1))
            }

            Text(usb.status)
                .font(.footnote)
                .foregroundStyle(.secondary)
                .fixedSize(horizontal: false, vertical: true)

            if usb.listening {
                if !usb.code.isEmpty {
                    VStack(alignment: .leading, spacing: 4) {
                        Text("USB 6-digit pairing code (separate from Wi-Fi PC approval)")
                            .font(.caption)
                            .foregroundStyle(.secondary)
                        Text(usb.code)
                            .font(.title2.monospacedDigit().bold())
                            .textSelection(.enabled)
                        if let expiresAt = usb.codeExpiresAt {
                            Text("Expires at \(expiresAt.formatted(date: .omitted, time: .shortened)) · single-use")
                                .font(.caption2)
                                .foregroundStyle(.secondary)
                        }
                    }
                    .padding(10)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .background(Color.secondary.opacity(0.12), in: RoundedRectangle(cornerRadius: 10))
                } else {
                    Text("Registered PCs can reconnect directly over USB, or tap New 6-digit code for a new PC.")
                        .font(.caption)
                        .foregroundStyle(.secondary)
                }

                HStack(spacing: 10) {
                    Button(L("새 6자리 코드", "New 6-digit code")) { usb.reissueCode() }
                        .buttonStyle(.bordered)
                        .frame(minHeight: 44)
                    Button(L("USB 중지", "Stop USB")) { usb.stop() }
                        .buttonStyle(.bordered)
                        .frame(minHeight: 44)
                }
            } else {
                Button {
                    requestID = UUID()
                    connection.disconnect()
                    heldFrame = nil
                    didAutoConnect = true
                    usb.start()
                } label: {
                    Label(L("USB 연결 대기 시작", "Start USB listening"), systemImage: "cable.connector")
                        .frame(maxWidth: .infinity)
                }
                .buttonStyle(.borderedProminent)
                .controlSize(.large)
                .frame(minHeight: 44)
            }

            if !usb.pairedIDs.isEmpty {
                Divider()
                Text("Registered USB PCs (\(usb.pairedIDs.count))")
                    .font(.caption.bold())
                    .foregroundStyle(.secondary)
                ForEach(usb.pairedIDs, id: \.self) { pairingID in
                    HStack {
                        Label(String(pairingID.prefix(12)) + "…", systemImage: "desktopcomputer")
                            .font(.caption.monospaced())
                        Spacer()
                        Button("Revoke", role: .destructive) {
                            usb.revokePairing(pairingID)
                        }
                        .font(.caption)
                    }
                }
            }
        }
        .padding(16)
        .background(StudioTheme.surface(dark), in: RoundedRectangle(cornerRadius: 10))
            .overlay(RoundedRectangle(cornerRadius: 10).stroke(StudioTheme.line(dark), lineWidth: 1))
    }

    private var centerEntry: some View {
        VStack(alignment: .leading, spacing: 22) {
            if center.signedIn {
                HStack(alignment: .center, spacing: 12) {
                    VStack(alignment: .leading, spacing: 2) {
                        Text(center.signedInAccount.isEmpty ? "Signed in" : center.signedInAccount)
                            .font(.headline)
                        if !center.signedInOrigin.isEmpty {
                            Text(center.signedInOrigin)
                                .font(.caption)
                                .foregroundStyle(.secondary)
                                .lineLimit(1)
                        }
                    }
                    Spacer()
                    Button {
                        Task { await center.refresh() }
                    } label: {
                        Label("Refresh", systemImage: "arrow.clockwise")
                    }
                    .buttonStyle(.bordered)
                    .frame(minHeight: 44)
                    .disabled(center.busy)

                    Button("Sign out") {
                        requestID = UUID()
                        connection.disconnect()
                        Task { await center.logout() }
                    }
                    .frame(minHeight: 44)
                    .disabled(center.busy)
                }

                if center.refreshFailed {
                    HStack(spacing: 10) {
                        Label(
                            center.error ?? "Could not refresh device status.",
                            systemImage: "wifi.exclamationmark"
                        )
                        .font(.footnote)
                        .foregroundStyle(.orange)
                        .fixedSize(horizontal: false, vertical: true)
                        Spacer()
                        Button("Retry") {
                            Task { await center.refresh() }
                        }
                        .font(.footnote.weight(.semibold))
                        .frame(minHeight: 36)
                    }
                    .padding(12)
                    .background(.orange.opacity(0.12), in: RoundedRectangle(cornerRadius: 12))
                }

                if center.hosts.isEmpty {
                    VStack(alignment: .leading, spacing: 6) {
                        Text("No approved PCs yet")
                            .font(.subheadline.weight(.semibold))
                        Text("Open StrokeSpan Host on your Windows PC, sign in, and enter the 6-digit approval code below.")
                            .font(.footnote)
                            .foregroundStyle(.secondary)
                    }
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .padding(16)
                    .background(StudioTheme.surface(dark), in: RoundedRectangle(cornerRadius: 10))
            .overlay(RoundedRectangle(cornerRadius: 10).stroke(StudioTheme.line(dark), lineWidth: 1))
                } else {
                    LazyVGrid(
                        columns: [GridItem(.adaptive(minimum: 240), spacing: 20)],
                        spacing: 20
                    ) {
                        ForEach(center.hosts) { host in
                            hostCard(host)
                        }
                    }
                }

                VStack(alignment: .leading, spacing: 10) {
                    Text("Approve a new PC")
                        .font(.subheadline.weight(.semibold))
                    HStack(spacing: 10) {
                        TextField("6-digit code from Windows", text: $center.code)
                            .keyboardType(.numberPad)
                            .textFieldStyle(.roundedBorder)
                            .frame(minHeight: 44)
                            .accessibilityLabel("Desktop approval code")
                        Button("Approve & Connect") {
                            requestGrant { await center.redeem() }
                        }
                        .buttonStyle(.borderedProminent)
                        .frame(minHeight: 44)
                        .disabled(
                            center.busy
                                || center.code.trimmingCharacters(in: .whitespacesAndNewlines).count != 6
                        )
                    }
                }
                .padding(16)
                .background(StudioTheme.surface(dark), in: RoundedRectangle(cornerRadius: 10))
            .overlay(RoundedRectangle(cornerRadius: 10).stroke(StudioTheme.line(dark), lineWidth: 1))
            } else {
                VStack(alignment: .leading, spacing: 12) {
                    HStack {
                        Text(isSignUpMode ? "Create StrokeSpan Account" : "Sign in to your PC")
                            .font(.headline)
                        Spacer()
                        Picker("Auth Mode", selection: $isSignUpMode) {
                            Text("Sign in").tag(false)
                            Text("Sign up").tag(true)
                        }
                        .pickerStyle(.segmented)
                        .frame(width: 170)
                    }
                    TextField("https://strokespan.pyochang.online", text: $center.address)
                        .textInputAutocapitalization(.never)
                        .autocorrectionDisabled()
                        .textFieldStyle(.roundedBorder)
                        .frame(minHeight: 44)
                        .accessibilityLabel("Login center address")
                    TextField("Account / Email", text: $center.email)
                        .keyboardType(.emailAddress)
                        .textInputAutocapitalization(.never)
                        .autocorrectionDisabled()
                        .textFieldStyle(.roundedBorder)
                        .frame(minHeight: 44)
                        .accessibilityLabel("Account")
                    SecureField(isSignUpMode ? "Password (min 8 chars)" : "Password", text: $center.password)
                        .textFieldStyle(.roundedBorder)
                        .frame(minHeight: 44)
                        .accessibilityLabel("Account password")
                        .onSubmit {
                            if !isSignUpMode { Task { await center.login() } }
                        }
                    if isSignUpMode {
                        SecureField("Confirm Password", text: $center.confirmPassword)
                            .textFieldStyle(.roundedBorder)
                            .frame(minHeight: 44)
                            .accessibilityLabel("Confirm password")
                            .onSubmit {
                                Task { await center.signup() }
                            }
                    }
                    Button(isSignUpMode ? "Create Account" : "Sign in") {
                        Task {
                            if isSignUpMode {
                                await center.signup()
                            } else {
                                await center.login()
                            }
                        }
                    }
                    .buttonStyle(.borderedProminent)
                    .controlSize(.large)
                    .frame(minHeight: 44)
                    .disabled(
                        center.busy
                            || center.email.isEmpty
                            || center.password.isEmpty
                            || (isSignUpMode && center.confirmPassword.isEmpty)
                    )
                    Text("You stay signed in for 30 days without use; after that, sign in again.")
                        .font(.footnote)
                        .foregroundStyle(.secondary)
                }
                .padding(16)
                .background(StudioTheme.surface(dark), in: RoundedRectangle(cornerRadius: 10))
            .overlay(RoundedRectangle(cornerRadius: 10).stroke(StudioTheme.line(dark), lineWidth: 1))
            }

            if center.busy {
                ProgressView("Contacting login center…")
            }
            if let error = center.error, !center.refreshFailed {
                Label(error, systemImage: "exclamationmark.triangle")
                    .font(.footnote)
                    .foregroundStyle(.red)
                    .fixedSize(horizontal: false, vertical: true)
            }
            Text("The center only approves connections. Screen and Apple Pencil data travel directly over your local network.")
                .font(.footnote)
                .foregroundStyle(.secondary)
        }
    }

    private func hostCard(_ host: RegisteredHost) -> some View {
        let _ = thumbnails.revision
        let isOnline = host.online == true
        let thumb = thumbnails.image(for: host.id)
        return VStack(alignment: .leading, spacing: 0) {
            Button {
                requestGrant { await center.connectHost(host.id) }
            } label: {
                Color.clear
                    .aspectRatio(16 / 10, contentMode: .fit)
                    .overlay {
                        if let thumb {
                            Image(uiImage: thumb)
                                .resizable()
                                .scaledToFill()
                                .saturation(isOnline ? 1 : 0.25)
                                .opacity(isOnline ? 1 : 0.72)
                        } else {
                            ZStack {
                                StudioTheme.inset(dark)
                                Image(systemName: "display")
                                    .font(.system(size: 26, weight: .light))
                                    .foregroundStyle(.secondary.opacity(0.6))
                            }
                        }
                    }
                    .clipped()
                .overlay(alignment: .bottom) {
                    Rectangle().fill(StudioTheme.line(dark)).frame(height: 1)
                }
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .disabled(center.busy || isConnecting)

            HStack(alignment: .center, spacing: 8) {
                Button {
                    requestGrant { await center.connectHost(host.id) }
                } label: {
                    VStack(alignment: .leading, spacing: 2) {
                        HStack(spacing: 6) {
                            Circle()
                                .fill(isOnline ? Color.green : Color.secondary.opacity(0.45))
                                .frame(width: 7, height: 7)
                            Text(host.name)
                                .font(.system(size: 14, weight: .semibold))
                                .lineLimit(1)
                        }
                        Text(lastSeenText(host))
                            .font(.caption.monospacedDigit())
                            .foregroundStyle(.secondary)
                            .lineLimit(1)
                    }
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .disabled(center.busy || isConnecting)

                Menu {
                    Button(role: .destructive) {
                        hostPendingDelete = host
                    } label: {
                        Label(L("PC 삭제", "Remove PC"), systemImage: "trash")
                    }
                } label: {
                    Image(systemName: "ellipsis")
                        .font(.system(size: 14, weight: .semibold))
                        .foregroundStyle(.secondary)
                        .frame(width: 32, height: 32)
                }
                .disabled(center.busy)
            }
            .padding(.horizontal, 12)
            .padding(.vertical, 10)
        }
        .background(StudioTheme.surface(dark))
        .clipShape(RoundedRectangle(cornerRadius: 10))
        .overlay(RoundedRectangle(cornerRadius: 10).stroke(StudioTheme.line(dark), lineWidth: 1))
        .accessibilityElement(children: .contain)
        .accessibilityLabel("\(host.name), \(hostStatusText(host))")
    }

    private func hostBadge(_ host: RegisteredHost) -> some View {
        let status = hostStatusText(host)
        let color: Color = switch status {
        case "Online": .green
        case "No response", "Refresh failed": .orange
        case "No status (legacy)": .indigo
        default: .secondary
        }
        return Text(status)
            .font(.caption2.weight(.semibold))
            .padding(.horizontal, 8)
            .padding(.vertical, 4)
            .background(color.opacity(0.16), in: Capsule())
            .foregroundStyle(color)
    }

    private func hostStatusText(_ host: RegisteredHost) -> String {
        if host.legacy == true {
            return "No status (legacy)"
        }
        if center.refreshFailed {
            return "Refresh failed"
        }
        guard let lastSeen = host.last_seen, lastSeen > 0 else { return "Offline" }
        let age = Date().timeIntervalSince1970 - TimeInterval(lastSeen)
        if host.online == true { return "Online" }
        if age < 86400 { return "No response" }
        return "Offline"
    }

    private func lastSeenText(_ host: RegisteredHost) -> String {
        if host.legacy == true {
            return "Legacy registration — adopt on Windows or remove if unused."
        }
        guard let lastSeen = host.last_seen, lastSeen > 0 else {
            return "Waiting for first heartbeat"
        }
        let date = Date(timeIntervalSince1970: TimeInterval(lastSeen))
        let relative = RelativeDateTimeFormatter()
        relative.unitsStyle = .short
        return "Last seen \(relative.localizedString(for: date, relativeTo: Date()))"
    }

    private func requestGrant(_ request: @escaping @MainActor () async -> AuthorizedSession?) {
        let id = UUID()
        requestID = id
        Task { @MainActor in
            guard let grant = await request(), requestID == id, scenePhase == .active else { return }
            heldFrame = nil
            usb.stop()
            connection.connectAuthorized(grant) { [center] in
                try await center.grant(grant.host_id).link
            }
        }
    }

    private func connect() {
        let text = linkText.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !text.isEmpty else { return }
        requestID = UUID()
        heldFrame = nil
        usb.stop()
        connection.connect(text)
    }

    private func connectSaved() {
        requestID = UUID()
        heldFrame = nil
        usb.stop()
        connection.connectSaved()
    }
}


private struct MicrophoneStopButton: View {
    @ObservedObject var mic: Microphone

    var body: some View {
        if mic.active {
            Button { mic.stop() } label: {
                Label("Stop sharing microphone", systemImage: "mic.slash.fill")
                    .frame(minHeight: 44)
            }
            .buttonStyle(.borderedProminent)
            .padding(.bottom, 8)
        }
    }
}

private struct SettingsSheet: View {
    @AppStorage("appLanguage") private var appLanguage = Locale.preferredLanguages.first?.hasPrefix("ko") == true ? "ko" : "en"
    @AppStorage("devMode") private var devMode = false
    @State private var versionTaps = 0
    private func L(_ ko: String, _ en: String) -> String { appLanguage == "en" ? en : ko }
    @ObservedObject var settings: AppSettings
    @Binding var adaptiveQuality: Bool
    @Binding var mode: InputMode
    @ObservedObject var mic: Microphone
    @State private var confirmMic = false
    @State private var promptSession: UUID?
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        NavigationStack {
            Form {
                Section {
                    Toggle("Automatic Video Quality", isOn: $adaptiveQuality)
                        .frame(minHeight: 44)
                } header: {
                    Text("Video Mirroring")
                } footer: {
                    Text("Adjust video quality and frame rate when the connection slows down. When off, the host keeps its selected quality. Both modes fit the iPad window at connection time.")
                }
                Section("Audio Mirroring") {
                    Toggle("Play PC Audio on iPad", isOn: $settings.audioEnabled)
                    Toggle("Mute Speaker", isOn: $settings.audioMuted)
                        .disabled(!settings.audioEnabled)
                    VStack(alignment: .leading, spacing: 6) {
                        HStack {
                            Text("Volume")
                            Spacer()
                            Text("\(Int((settings.audioVolume * 100).rounded()))%")
                                .foregroundStyle(.secondary)
                                .monospacedDigit()
                        }
                        Slider(value: $settings.audioVolume, in: 0...1)
                            .disabled(!settings.audioEnabled || settings.audioMuted)
                    }
                }
                Section("iPad microphone") {
                    if mic.available {
                        Toggle("Send microphone audio to this PC", isOn: Binding(
                            get: { mic.active },
                            set: { on in
                                if !on { mic.stop() }
                                else if mic.allowed { mic.turnOn() }
                                else { promptSession = mic.generation; confirmMic = true }
                            }))
                            .disabled(mic.pending)
                            .alert("Allow this PC to receive microphone audio?", isPresented: $confirmMic) {
                                Button("Allow and turn on") {
                                    if promptSession == mic.generation { mic.turnOn(remember: true) }
                                }
                                Button("Cancel", role: .cancel) {}
                            } message: {
                                Text("This iPad remembers your permission. The microphone starts off every time you connect.")
                            }
                        if mic.pending { ProgressView("Waiting for microphone access") }
                        if let issue = mic.issue { Text(issue) }
                        if mic.allowed {
                            Button("Forget microphone permission", role: .destructive) { mic.revoke() }
                        }
                    } else {
                        Text("Connect to a PC with the StrokeSpan Microphone driver to share audio.")
                            .foregroundStyle(.secondary)
                    }
                }

                Section("Input & Gestures") {
                    Picker("Input Mode", selection: $mode) {
                        ForEach(InputMode.allCases) { item in
                            Text(item.title).tag(item)
                        }
                    }
                    Text(mode.summary).font(.footnote)
                    Text("Write uses the live palette. Turn it off to control the PC. Double-tap Apple Pencil to switch between Mouse and Pen.")
                        .font(.footnote)
                    Toggle("Natural 2-Finger Scroll", isOn: $settings.naturalScroll)
                }

                Section(L("언어 / Language", "Language / 언어")) {
                    Picker(L("표시 언어", "Display Language"), selection: $appLanguage) {
                        Text("한국어").tag("ko")
                        Text("English").tag("en")
                    }
                    .pickerStyle(.segmented)
                }

                Section(L("정보", "About")) {
                    HStack {
                        Text(L("버전", "Version"))
                        Spacer()
                        let info = Bundle.main.infoDictionary
                        let version = info?["CFBundleShortVersionString"] as? String ?? "–"
                        let build = info?["CFBundleVersion"] as? String ?? "–"
                        Text("\(version) (Build \(build))")
                            .foregroundStyle(.secondary)
                    }
                    .contentShape(Rectangle())
                    .onTapGesture {
                        versionTaps += 1
                        if versionTaps >= 5 {
                            versionTaps = 0
                            devMode.toggle()
                        }
                    }
                    if devMode {
                        Toggle(L("개발자 진단 오버레이", "Developer diagnostics overlay"), isOn: $devMode)
                    }
                }
            }
            .navigationTitle(L("설정", "Settings"))
            .toolbar {
                ToolbarItem(placement: .confirmationAction) {
                    Button(L("완료", "Done")) { dismiss() }
                }
            }
        }
    }
}
