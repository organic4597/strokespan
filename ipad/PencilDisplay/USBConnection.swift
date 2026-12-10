import Combine
import Foundation
import Network
import UIKit

/// Apple's local USB tunnel terminates on loopback, not the Wi-Fi interface.
@MainActor
final class USBConnection: ObservableObject {
    @Published private(set) var code = ""
    @Published private(set) var status = "USB is off."
    @Published private(set) var frame: UIImage?
    @Published private(set) var active = false
    private var listener: NWListener?
    private var peer: NWConnection?
    private var pendingPeer: NWConnection?
    private var authenticationTimer: Task<Void, Never>?
    private let queue = DispatchQueue(label: "StrokeSpan.usb")
    private var pending: [PenSample] = []
    private var writing = false

    func start() {
        stop()
        code = UUID().uuidString.replacingOccurrences(of: "-", with: "").lowercased()
        do {
            let parameters = NWParameters.tcp
            parameters.requiredLocalEndpoint = .hostPort(host: "127.0.0.1", port: 45903)
            parameters.allowLocalEndpointReuse = true
            let options = NWProtocolWebSocket.Options()
            options.autoReplyPing = true
            options.maximumMessageSize = 8 * 1024 * 1024
            parameters.defaultProtocolStack.applicationProtocols.insert(options, at: 0)
            let listener = try NWListener(using: parameters)
            self.listener = listener
            listener.stateUpdateHandler = { [weak self, weak listener] state in
                Task { @MainActor in
                    guard let self, self.listener === listener else { return }
                    switch state {
                    case .ready: self.status = "Waiting for the desktop over USB."
                    case .failed: self.status = "Cannot start the USB listener."; self.stopListener()
                    default: break
                    }
                }
            }
            listener.newConnectionHandler = { [weak self, weak listener] connection in
                Task { @MainActor in
                    guard let self, self.listener === listener else { connection.cancel(); return }
                    self.accept(connection)
                }
            }
            status = "Starting USB listener…"
            listener.start(queue: queue)
        } catch { status = "Cannot start USB: \(error.localizedDescription)" }
    }

    private func accept(_ connection: NWConnection) {
        guard listener != nil, peer == nil, pendingPeer == nil else { connection.cancel(); return }
        pendingPeer = connection
        authenticationTimer = Task { [weak self] in
            try? await Task.sleep(nanoseconds: 5_000_000_000)
            guard !Task.isCancelled, let self, self.pendingPeer === connection else { return }
            self.pendingPeer = nil
            connection.cancel()
        }
        connection.stateUpdateHandler = { [weak self] state in
            Task { @MainActor in
                guard let self else { return }
                switch state {
                case .failed, .cancelled:
                    if self.pendingPeer === connection { self.pendingPeer = nil }
                    if self.peer === connection {
                        self.peer = nil; self.frame = nil; self.active = false
                        self.pending.removeAll(); self.writing = false
                        self.status = "USB disconnected. Run the desktop command again."
                        UIApplication.shared.isIdleTimerDisabled = false
                    }
                default: break
                }
            }
        }
        connection.start(queue: queue)
        connection.receiveMessage { [weak self] data, _, _, error in
            Task { @MainActor in
                guard let self, self.pendingPeer === connection else { connection.cancel(); return }
                self.pendingPeer = nil
                self.authenticationTimer?.cancel()
                guard error == nil, let data, data.count <= 128,
                      let body = try? JSONDecoder().decode([String: String].self, from: data),
                      body["usb_token"] == self.code
                else { connection.cancel(); return }
                self.peer = connection; self.active = true; self.status = "USB direct connection"
                self.write(Data("ready".utf8), on: connection) { _ in }
                self.receive(connection)
                UIApplication.shared.isIdleTimerDisabled = true
            }
        }
    }

    private func receive(_ connection: NWConnection) {
        connection.receiveMessage { [weak self] data, context, _, error in
            Task { @MainActor in
                guard let self, self.peer === connection else { return }
                if let metadata = context?.protocolMetadata(definition: NWProtocolWebSocket.definition) as? NWProtocolWebSocket.Metadata,
                   metadata.opcode == .ping || metadata.opcode == .pong {
                    self.receive(connection)
                    return
                }
                guard error == nil, let data, data.count <= 8 * 1024 * 1024,
                      let image = UIImage(data: data) else { connection.cancel(); return }
                self.frame = image
                self.receive(connection)
            }
        }
    }

    func send(_ sample: PenSample) {
        guard active, let peer else { return }
        if sample.phase == .move, pending.last?.phase == .move {
            pending[pending.count - 1] = sample
        } else {
            guard pending.count < 64 else { peer.cancel(); return }
            pending.append(sample)
        }
        drain(peer)
    }

    private func drain(_ connection: NWConnection) {
        guard peer === connection, !writing, !pending.isEmpty else { return }
        guard let data = try? JSONEncoder().encode(pending.removeFirst()) else { return }
        writing = true
        write(data, on: connection) { [weak self] error in
            Task { @MainActor in
                guard let self, self.peer === connection else { return }
                self.writing = false
                if error != nil { connection.cancel() } else { self.drain(connection) }
            }
        }
    }

    private func write(_ data: Data, on connection: NWConnection, completion: @escaping (NWError?) -> Void) {
        let context = NWConnection.ContentContext(identifier: "StrokeSpan.usb",
            metadata: [NWProtocolWebSocket.Metadata(opcode: .text)])
        connection.send(content: data, contentContext: context, isComplete: true,
                        completion: .contentProcessed(completion))
    }

    func stop() {
        stopListener()
        peer?.cancel(); peer = nil; frame = nil; active = false
        pending.removeAll(); writing = false; code = ""; status = "USB is off."
        UIApplication.shared.isIdleTimerDisabled = false
    }

    private func stopListener() {
        listener?.cancel(); listener = nil
        authenticationTimer?.cancel()
        pendingPeer?.cancel(); pendingPeer = nil
    }
}
