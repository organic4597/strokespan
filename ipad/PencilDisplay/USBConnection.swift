import Combine
import Foundation
import Network
import Security
import UIKit

/// Persisted independently of the centre account. The ID is a lookup hint;
/// the pairing protocol must verify possession of the associated secret.
struct USBPairingCredential: Codable, Equatable {
    let pairingID: String
    let secret: Data
}

enum USBPairingStoreError: Error {
    case keychain(OSStatus)
    case invalidCredential
}

final class USBPairingStore {
    private let service = "online.pyochang.strokespan.usb-pairing.v1"

    func load(pairingID: String) throws -> USBPairingCredential? {
        var query = baseQuery(pairingID: pairingID)
        query[kSecReturnData as String] = true
        query[kSecMatchLimit as String] = kSecMatchLimitOne
        var result: CFTypeRef?
        let status = SecItemCopyMatching(query as CFDictionary, &result)
        if status == errSecItemNotFound { return nil }
        guard status == errSecSuccess else { throw USBPairingStoreError.keychain(status) }
        guard let data = result as? Data else { throw USBPairingStoreError.invalidCredential }
        let value = try JSONDecoder().decode(USBPairingCredential.self, from: data)
        guard value.pairingID == pairingID, value.secret.count == 32 else {
            throw USBPairingStoreError.invalidCredential
        }
        return value
    }

    func save(_ credential: USBPairingCredential) throws {
        guard !credential.pairingID.isEmpty, credential.secret.count == 32,
              credential.secret.contains(where: { $0 != 0 }) else {
            throw USBPairingStoreError.invalidCredential
        }
        let data = try JSONEncoder().encode(credential)
        let query = baseQuery(pairingID: credential.pairingID)
        let attributes = [kSecValueData as String: data]
        let status = SecItemUpdate(query as CFDictionary, attributes as CFDictionary)
        if status == errSecSuccess { return }
        guard status == errSecItemNotFound else { throw USBPairingStoreError.keychain(status) }
        var item = query
        item[kSecValueData as String] = data
        item[kSecAttrAccessible as String] = kSecAttrAccessibleWhenUnlockedThisDeviceOnly
        let added = SecItemAdd(item as CFDictionary, nil)
        guard added == errSecSuccess else { throw USBPairingStoreError.keychain(added) }
    }

    func delete(pairingID: String) throws {
        let status = SecItemDelete(baseQuery(pairingID: pairingID) as CFDictionary)
        guard status == errSecSuccess || status == errSecItemNotFound else {
            throw USBPairingStoreError.keychain(status)
        }
    }

    private func baseQuery(pairingID: String) -> [String: Any] {
        [kSecClass as String: kSecClassGenericPassword,
         kSecAttrService as String: service,
         kSecAttrAccount as String: pairingID]
    }
}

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
                    guard let self, let listener, self.listener === listener else { return }
                    switch state {
                    case .ready:
                        if self.peer == nil && self.pendingPeer == nil {
                            self.status = "Waiting for Windows. Trust this computer if prompted."
                        }
                    case .failed:
                        self.stop()
                        self.status = "Cannot start the USB listener. Tap Listen over USB to retry."
                    default: break
                    }
                }
            }
            listener.newConnectionHandler = { [weak self, weak listener] connection in
                Task { @MainActor in
                    guard let self, let listener, self.listener === listener else { connection.cancel(); return }
                    self.accept(connection)
                }
            }
            status = "Starting USB listener…"
            listener.start(queue: queue)
        } catch {
            stop()
            status = "Cannot start USB: \(error.localizedDescription)"
        }
    }

    private func accept(_ connection: NWConnection) {
        guard listener != nil, peer == nil, pendingPeer == nil else { connection.cancel(); return }
        pendingPeer = connection
        status = "Checking the USB code…"
        authenticationTimer = Task { [weak self] in
            try? await Task.sleep(nanoseconds: 5_000_000_000)
            guard !Task.isCancelled, let self, self.pendingPeer === connection else { return }
            self.pendingPeer = nil
            self.status = "USB authentication timed out. Connect again from Windows."
            connection.cancel()
        }
        connection.stateUpdateHandler = { [weak self, weak connection] state in
            Task { @MainActor in
                guard let self, let connection else { return }
                switch state {
                case .failed, .cancelled:
                    if self.pendingPeer === connection {
                        self.pendingPeer = nil
                        self.authenticationTimer?.cancel()
                        self.status = "USB connection interrupted. Waiting for Windows."
                    }
                    if self.peer === connection {
                        self.peer = nil; self.frame = nil; self.active = false
                        self.pending.removeAll(); self.writing = false
                        self.status = "USB disconnected. Reconnect the cable and choose USB로 연결 in Windows."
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
                else {
                    self.status = "USB authentication failed. Check the code and try again."
                    connection.cancel()
                    return
                }
                self.peer = connection; self.active = true; self.status = "USB direct connection"
                self.write(Data("ready".utf8), on: connection) { error in
                    if error != nil { connection.cancel() }
                }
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
