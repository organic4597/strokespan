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

private struct DisplayScreen: View {
    @Environment(\.scenePhase) private var scenePhase
    @StateObject private var connection = DisplayConnection()
    @StateObject private var center = LoginCenter()
    @StateObject private var usb = USBConnection()
    @State private var mode: InputMode = .pen
    @State private var heldFrame: UIImage?
    @State private var linkText = ""
    @State private var showLinkEntry = false
    @State private var didAutoConnect = false

    /// Keeps the last picture on screen while the connection recovers, so a
    /// dropped socket never throws the user back to a setup form mid-drawing.
    private var displayedFrame: UIImage? { usb.frame ?? connection.frame ?? heldFrame }
    private var isConnecting: Bool { connection.status == .connecting }

    var body: some View {
        Group {
            if let frame = displayedFrame {
                stream(frame)
            } else {
                setup
            }
        }
        .onChange(of: connection.frame) { frame in
            if let frame { heldFrame = frame }
        }
        .onChange(of: usb.frame) { frame in
            if let frame { heldFrame = frame }
        }
        .onChange(of: connection.status) { status in
            UIApplication.shared.isIdleTimerDisabled = status == .streaming || usb.active
        }
        .onChange(of: scenePhase) { phase in
            if phase == .active {
                Task { await center.restore() }
                return
            }
            guard phase == .background else { return }
            heldFrame = nil
            connection.disconnect()
            usb.stop()
        }
    }

    // MARK: - Streaming

    private func stream(_ frame: UIImage) -> some View {
        VStack(spacing: 0) {
            HStack(spacing: 14) {
                Text(mode.summary)
                    .font(.caption)
                    .foregroundStyle(.secondary)
                    .lineLimit(1)
                Spacer(minLength: 8)
                Picker("Input mode", selection: $mode) {
                    ForEach(InputMode.allCases) { mode in
                        Text(mode.title).tag(mode)
                    }
                }
                .pickerStyle(.segmented)
                .controlSize(.large)
                .frame(width: 180)
                Button {
                    heldFrame = nil
                    connection.disconnect()
                    usb.stop()
                } label: {
                    Image(systemName: "xmark.circle.fill")
                        .font(.title3)
                        .frame(width: 44, height: 44)
                }
                .accessibilityLabel("Disconnect")
            }
            .padding(.horizontal, 16)
            .frame(height: 52)
            .background(.bar)

            PencilSurface(frame: frame, mode: mode, send: { sample in
                if usb.active { usb.send(sample) } else { connection.send(sample) }
            })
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
            if !isConnecting && connection.hasSavedLink {
                Button("Retry") { connection.connectSaved() }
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

    // MARK: - Setup

    private var setup: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 26) {
                VStack(alignment: .leading, spacing: 8) {
                    Text("StrokeSpan")
                        .font(.largeTitle.bold())
                    Text("Draw in Windows apps with your Apple Pencil.")
                        .font(.title3)
                        .foregroundStyle(.secondary)
                }

                statusRow

                DisclosureGroup("Account login · direct local connection") {
                    centerEntry.padding(.top, 14)
                }
                DisclosureGroup("USB cable · experimental") {
                    VStack(alignment: .leading, spacing: 12) {
                        Text("Connect a data cable, trust this computer, then run pencil-display --usb on the desktop. This mode uses a local pairing code, not account login.")
                            .font(.footnote).foregroundStyle(.secondary)
                        Text(usb.status).font(.footnote)
                        if !usb.code.isEmpty {
                            Text(usb.code).font(.callout.monospaced()).textSelection(.enabled)
                            Button("Stop USB listener") { usb.stop() }.frame(minHeight: 44)
                        } else {
                            Button("Listen over USB") {
                                connection.disconnect()
                                usb.start()
                            }.frame(minHeight: 44)
                        }
                    }.padding(.top, 14)
                }

                if connection.hasSavedLink {
                    Button("Reconnect") { connectSaved() }
                        .buttonStyle(.borderedProminent)
                        .controlSize(.large)
                        .frame(minHeight: 44)
                        .disabled(isConnecting)

                    DisclosureGroup("Use a different PC", isExpanded: $showLinkEntry) {
                        linkEntry.padding(.top, 14)
                    }

                    Button("Forget saved pairing", role: .destructive) {
                        connection.forget()
                    }
                    .frame(minHeight: 44)
                } else {
                    linkEntry
                }
            }
            .frame(maxWidth: 520, alignment: .leading)
            .padding(28)
            .frame(maxWidth: .infinity)
        }
        .scrollDismissesKeyboard(.interactively)
        .refreshable { await center.refreshHosts() }
        .onAppear {
            UIApplication.shared.isIdleTimerDisabled = false
            Task { await center.restore() }
            if !didAutoConnect, connection.hasSavedLink, connection.status == .idle {
                didAutoConnect = true
                connectSaved()
            }
        }
    }

    @ViewBuilder private var statusRow: some View {
        switch connection.status {
        case .failed(let message):
            Label(message, systemImage: "exclamationmark.triangle.fill")
                .font(.subheadline)
                .foregroundStyle(.red)
                .fixedSize(horizontal: false, vertical: true)
        case .connecting:
            HStack(spacing: 10) {
                ProgressView()
                Text(connectingText)
                    .font(.subheadline)
                    .foregroundStyle(.secondary)
            }
        case .idle:
            if connection.hasSavedLink, let address = connection.remoteAddress {
                Text("Last connection: \(address)")
                    .font(.subheadline)
                    .foregroundStyle(.secondary)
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

    private var centerEntry: some View {
        VStack(alignment: .leading, spacing: 14) {
            if center.signedIn {
                if center.hosts.isEmpty {
                    VStack(alignment: .leading, spacing: 6) {
                        Text("No registered PCs yet")
                            .font(.subheadline.weight(.semibold))
                        Text("Start StrokeSpan on the PC with --center, then enter the 6-digit code below.")
                            .font(.footnote).foregroundStyle(.secondary)
                    }
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .padding(16)
                    .background(.regularMaterial, in: RoundedRectangle(cornerRadius: 16))
                } else {
                    LazyVGrid(
                        columns: [GridItem(.adaptive(minimum: 220), spacing: 12)],
                        spacing: 12
                    ) {
                        ForEach(center.hosts) { host in
                            hostCard(host)
                        }
                    }
                }
                TextField("6-digit code from the desktop", text: $center.code)
                    .keyboardType(.numberPad).textFieldStyle(.roundedBorder)
                    .accessibilityLabel("Desktop pairing code")
                Button("Pair and connect directly") {
                    Task { if let grant = await center.redeem() { connectGrant(grant) } }
                }.disabled(center.busy || center.code.count != 6).frame(minHeight: 44)
                Button("Sign out") { Task { await center.logout() } }.frame(minHeight: 44)
            } else {
                TextField("https://your-login-center", text: $center.address)
                    .textInputAutocapitalization(.never).autocorrectionDisabled()
                    .textFieldStyle(.roundedBorder).accessibilityLabel("Login center address")
                TextField("Account email", text: $center.email)
                    .keyboardType(.emailAddress).textInputAutocapitalization(.never)
                    .autocorrectionDisabled().textFieldStyle(.roundedBorder)
                    .accessibilityLabel("Account email")
                SecureField("Password", text: $center.password)
                    .textFieldStyle(.roundedBorder).accessibilityLabel("Account password")
                Button("Sign in") { Task { await center.login() } }
                    .frame(minHeight: 44).disabled(center.busy || center.email.isEmpty || center.password.isEmpty)
            }
            if center.busy { ProgressView("Contacting login center…") }
            if let error = center.error {
                Label(error, systemImage: "exclamationmark.triangle")
                    .font(.footnote).fixedSize(horizontal: false, vertical: true)
            }
            Text("The server approves the connection. Screen and pen data travel directly over the local network.")
                .font(.footnote).foregroundStyle(.secondary)
            if !center.signedIn {
                Text("You stay signed in for 30 days without use; after that, sign in again.")
                    .font(.footnote).foregroundStyle(.secondary)
            }
        }
    }

    private func hostCard(_ host: RegisteredHost) -> some View {
        Button {
            Task {
                if let grant = await center.connectHost(host.id) {
                    connectGrant(grant)
                }
            }
        } label: {
            VStack(alignment: .leading, spacing: 10) {
                HStack(alignment: .firstTextBaseline) {
                    Text(host.name)
                        .font(.headline)
                        .lineLimit(1)
                    Spacer(minLength: 8)
                    hostBadge(host)
                }
                Text(lastSeenText(host))
                    .font(.caption)
                    .foregroundStyle(.secondary)
                if center.busy {
                    ProgressView().controlSize(.small)
                }
            }
            .padding(16)
            .frame(maxWidth: .infinity, alignment: .leading)
            .background(.regularMaterial, in: RoundedRectangle(cornerRadius: 16))
        }
        .buttonStyle(.plain)
        .disabled(center.busy)
        .frame(minHeight: 44)
        .accessibilityElement(children: .ignore)
        .accessibilityLabel("\(host.name), \(hostStatusText(host))")
        .accessibilityHint("Connects to this PC")
    }

    private func hostBadge(_ host: RegisteredHost) -> some View {
        let status = hostStatusText(host)
        let text = status == "No recent response" ? "No response" : status
        let color: Color = switch status {
        case "Online": .green
        case "No recent response": .orange
        default: .secondary
        }
        return Text(text)
            .font(.caption2.weight(.semibold))
            .padding(.horizontal, 8)
            .padding(.vertical, 4)
            .background(color.opacity(0.16), in: Capsule())
            .foregroundStyle(color)
    }

    private func hostStatusText(_ host: RegisteredHost) -> String {
        guard let lastSeen = host.last_seen, lastSeen > 0 else { return "Offline" }
        let age = Date().timeIntervalSince1970 - TimeInterval(lastSeen)
        if host.online == true { return "Online" }
        if age < 86400 { return "No recent response" }
        return "Offline"
    }

    private func lastSeenText(_ host: RegisteredHost) -> String {
        guard let lastSeen = host.last_seen, lastSeen > 0 else {
            return "Not seen yet"
        }
        let date = Date(timeIntervalSince1970: TimeInterval(lastSeen))
        let relative = RelativeDateTimeFormatter()
        relative.unitsStyle = .short
        return "Last seen \(relative.localizedString(for: date, relativeTo: Date()))"
    }

    private func connectGrant(_ grant: AuthorizedSession) {
        heldFrame = nil
        usb.stop()
        connection.connectAuthorized(grant) {
            try await center.grant(grant.host_id).link
        }
    }

    private func connect() {
        let text = linkText.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !text.isEmpty else { return }
        heldFrame = nil
        usb.stop()
        connection.connect(text)
    }

    private func connectSaved() {
        heldFrame = nil
        usb.stop()
        connection.connectSaved()
    }
}
