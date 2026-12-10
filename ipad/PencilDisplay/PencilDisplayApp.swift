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
    @State private var mode: InputMode = .pen
    @State private var heldFrame: UIImage?
    @State private var linkText = ""
    @State private var showLinkEntry = false

    /// Keeps the last picture on screen while the connection recovers, so a
    /// dropped socket never throws the user back to a setup form mid-drawing.
    private var displayedFrame: UIImage? { connection.frame ?? heldFrame }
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
        .onChange(of: connection.status) { status in
            UIApplication.shared.isIdleTimerDisabled = status == .streaming
        }
        .onChange(of: scenePhase) { phase in
            guard phase == .background else { return }
            heldFrame = nil
            connection.disconnect()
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

            PencilSurface(frame: frame, mode: mode, send: connection.send)
        }
        .background(.black)
        .overlay(alignment: .top) {
            if connection.status != .streaming {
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
                    Text("Pencil Display")
                        .font(.largeTitle.bold())
                    Text("Draw in Windows apps with your Apple Pencil.")
                        .font(.title3)
                        .foregroundStyle(.secondary)
                }

                statusRow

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
        .onAppear {
            UIApplication.shared.isIdleTimerDisabled = false
            if connection.hasSavedLink, connection.status == .idle {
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

    private func connect() {
        let text = linkText.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !text.isEmpty else { return }
        heldFrame = nil
        connection.connect(text)
    }

    private func connectSaved() {
        heldFrame = nil
        connection.connectSaved()
    }
}
