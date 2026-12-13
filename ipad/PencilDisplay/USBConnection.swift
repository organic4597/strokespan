import Combine
import Foundation
import Network
import Security
import UIKit

enum USBPairingStoreError: Error {
    case keychain(OSStatus)
    case invalidCredential
}

final class USBPairingStore: USBPairingStorage {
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

    func listIDs() throws -> [String] {
        let query: [String: Any] = [
            kSecClass as String: kSecClassGenericPassword,
            kSecAttrService as String: service,
            kSecReturnAttributes as String: true,
            kSecMatchLimit as String: kSecMatchLimitAll,
        ]
        var result: CFTypeRef?
        let status = SecItemCopyMatching(query as CFDictionary, &result)
        if status == errSecItemNotFound { return [] }
        guard status == errSecSuccess else { throw USBPairingStoreError.keychain(status) }
        guard let rows = result as? [[String: Any]] else { return [] }
        return rows.compactMap { $0[kSecAttrAccount as String] as? String }.sorted()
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
    @Published private(set) var codeExpiresAt: Date?
    @Published private(set) var listening = false
    @Published private(set) var pairedIDs: [String] = []
    @Published private(set) var status = "USB is off."
    @Published private(set) var frame: UIImage?
    @Published private(set) var active = false
    @Published private(set) var liveFPS: Int = 0

    private let store = USBPairingStore()
    private let pairingServer = USBPairingServer()
    private var listener: NWListener?
    private var peer: NWConnection?
    private var pendingPeer: NWConnection?
    private var authenticationTimer: Task<Void, Never>?
    private var expiryTimer: Task<Void, Never>?
    private let queue = DispatchQueue(label: "StrokeSpan.usb")
    private var pending: [PenSample] = []
    private var writing = false
    private var fpsFrameCount = 0
    private var fpsWindowStart: TimeInterval = 0

    init() {
        refreshPairings()
    }

    func refreshPairings() {
        pairedIDs = (try? store.listIDs()) ?? []
    }

    func revokePairing(_ pairingID: String) {
        try? store.delete(pairingID: pairingID)
        refreshPairings()
    }

    func reissueCode() {
        guard listening else { return }
        let issued = pairingServer.issueNewCode()
        code = issued
        codeExpiresAt = pairingServer.expiresAt
        status = "Waiting for Windows. Enter this 6-digit USB code or reconnect a registered PC."
        startExpiryWatcher()
    }

    func start() {
        stop()
        refreshPairings()
        let issued = pairingServer.issueNewCode()
        code = issued
        codeExpiresAt = pairingServer.expiresAt
        do {
            let tcpOptions = NWProtocolTCP.Options()
            tcpOptions.noDelay = true
            let parameters = NWParameters(tls: nil, tcp: tcpOptions)
            parameters.requiredLocalEndpoint = .hostPort(host: "127.0.0.1", port: 45903)
            parameters.allowLocalEndpointReuse = true
            let options = NWProtocolWebSocket.Options()
            options.autoReplyPing = true
            options.maximumMessageSize = 8 * 1024 * 1024
            parameters.defaultProtocolStack.applicationProtocols.insert(options, at: 0)
            let listener = try NWListener(using: parameters)
            self.listener = listener
            self.listening = true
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
            listener.newConnectionHandler = { [weak self] connection in
                Task { @MainActor in self?.accept(connection) }
            }
            listener.start(queue: queue)
            startExpiryWatcher()
        } catch {
            listening = false
            code = ""
            codeExpiresAt = nil
            status = "Cannot start the USB listener."
        }
    }

    private func startExpiryWatcher() {
        expiryTimer?.cancel()
        expiryTimer = Task { @MainActor [weak self] in
            while !Task.isCancelled {
                try? await Task.sleep(for: .seconds(1))
                guard let self, self.listening else { return }
                if let exp = self.codeExpiresAt, Date() > exp {
                    self.pairingServer.clearCode()
                    self.code = ""
                    self.codeExpiresAt = nil
                    if !self.active {
                        self.status = "6-digit USB code expired. Registered PCs can still reconnect, or tap New Code."
                    }
                    return
                }
            }
        }
    }

    private func accept(_ connection: NWConnection) {
        if active || pendingPeer != nil {
            connection.cancel()
            return
        }
        pendingPeer = connection
        status = "Authenticating Windows PC over USB…"
        authenticationTimer?.cancel()
        authenticationTimer = Task { @MainActor [weak self, weak connection] in
            try? await Task.sleep(for: .seconds(10))
            guard let self, let connection, self.pendingPeer === connection else { return }
            self.pendingPeer = nil
            self.pairingServer.resetPending()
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
                        self.pairingServer.resetPending()
                        if self.listening {
                            self.status = "USB handshake interrupted. Waiting for Windows."
                        }
                    }
                    if self.peer === connection {
                        self.peer = nil; self.frame = nil; self.active = false
                        self.liveFPS = 0; self.fpsFrameCount = 0; self.fpsWindowStart = 0
                        self.pending.removeAll(); self.writing = false
                        self.status = "USB disconnected. Reconnect the cable or choose 바로 연결 in Windows."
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
                guard error == nil, let data else {
                    self.failPending(connection, reply: nil, message: "USB connection closed during handshake.")
                    return
                }
                let outcome = self.pairingServer.handleFirstMessage(data, store: self.store)
                switch outcome {
                case .sendAndContinue(let challenge):
                    self.write(challenge, on: connection) { [weak self] sendErr in
                        Task { @MainActor in
                            guard let self, self.pendingPeer === connection else { return }
                            if sendErr != nil {
                                self.failPending(connection, reply: nil, message: "Failed to send USB challenge.")
                                return
                            }
                            self.receiveSecondHandshakeMessage(connection)
                        }
                    }
                case .authenticated(let reply, _, _):
                    self.completeHandshake(connection, reply: reply)
                case .failed(let reply, _, let message):
                    self.failPending(connection, reply: reply, message: message)
                }
            }
        }
    }

    private func receiveSecondHandshakeMessage(_ connection: NWConnection) {
        connection.receiveMessage { [weak self] data, _, _, error in
            Task { @MainActor in
                guard let self, self.pendingPeer === connection else { connection.cancel(); return }
                guard error == nil, let data else {
                    self.failPending(connection, reply: nil, message: "Windows closed the USB handshake.")
                    return
                }
                let outcome = self.pairingServer.handleSecondMessage(data, store: self.store)
                switch outcome {
                case .authenticated(let reply, _, _):
                    self.completeHandshake(connection, reply: reply)
                case .failed(let reply, _, let message):
                    self.failPending(connection, reply: reply, message: message)
                case .sendAndContinue:
                    self.failPending(connection, reply: nil, message: "Unexpected USB handshake state.")
                }
            }
        }
    }

    private func completeHandshake(_ connection: NWConnection, reply: Data) {
        pendingPeer = nil
        authenticationTimer?.cancel()
        code = pairingServer.activeCode ?? ""
        codeExpiresAt = pairingServer.expiresAt
        refreshPairings()
        peer = connection
        active = true
        status = "USB direct connection"
        write(reply, on: connection) { error in
            if error != nil { connection.cancel() }
        }
        receive(connection)
        UIApplication.shared.isIdleTimerDisabled = true
    }

    private func failPending(_ connection: NWConnection, reply: Data?, message: String) {
        pendingPeer = nil
        authenticationTimer?.cancel()
        pairingServer.resetPending()
        code = pairingServer.activeCode ?? ""
        codeExpiresAt = pairingServer.expiresAt
        status = message
        if let reply, !reply.isEmpty {
            write(reply, on: connection) { _ in
                connection.cancel()
            }
        } else {
            connection.cancel()
        }
    }

    private func receive(_ connection: NWConnection) {
        connection.receiveMessage { [weak self] data, context, _, error in
            guard let self else { return }
            if let metadata = context?.protocolMetadata(definition: NWProtocolWebSocket.definition) as? NWProtocolWebSocket.Metadata,
               metadata.opcode == .ping || metadata.opcode == .pong {
                self.receive(connection)
                return
            }
            guard error == nil, let data, data.count <= 8 * 1024 * 1024 else {
                Task { @MainActor in
                    if self.peer === connection { connection.cancel() }
                }
                return
            }
            if AudioMirrorPlayer.isAudioPacket(data) {
                AudioMirrorPlayer.shared.enqueue(packet: data)
                self.receive(connection)
                return
            }
            // Decode JPEG on the USB background queue so the main UI thread never stalls.
            let decoded = UIImage(data: data)?.preparingForDisplay() ?? UIImage(data: data)
            self.receive(connection)
            guard let image = decoded else {
                Task { @MainActor in
                    if self.peer === connection { connection.cancel() }
                }
                return
            }
            Task { @MainActor in
                guard self.peer === connection else { return }
                self.frame = image
                self.recordFrameFPS()
            }
        }
    }

    func send(_ sample: PenSample) {
        guard active, let peer else { return }
        if sample.click == .scroll {
            if pending.last?.click == .scroll,
               let prev = pending.last?.scroll_y,
               let cur = sample.scroll_y
            {
                let merged = max(-18.0, min(18.0, prev + cur))
                pending[pending.count - 1] = PenSample(
                    phase: .move,
                    x: sample.x,
                    y: sample.y,
                    pressure: 0,
                    tilt_x: 0,
                    tilt_y: 0,
                    click: .scroll,
                    scroll_y: merged
                )
            } else if pending.count < 128 {
                pending.append(sample)
            }
        } else if (sample.click == nil || sample.click == .drag || sample.click == .smart),
                  sample.phase == .move
        {
            if pending.last?.phase == .move && pending.last?.click == sample.click {
                pending[pending.count - 1] = sample
            } else if pending.count < 128 {
                pending.append(sample)
            }
        } else {
            guard pending.count < 128 else { peer.cancel(); return }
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
        liveFPS = 0; fpsFrameCount = 0; fpsWindowStart = 0
        pending.removeAll(); writing = false
        pairingServer.clearCode()
        code = ""; codeExpiresAt = nil; listening = false
        status = "USB is off."
        UIApplication.shared.isIdleTimerDisabled = false
        AudioMirrorPlayer.shared.stop()
    }

    private func recordFrameFPS() {
        let now = ProcessInfo.processInfo.systemUptime
        if fpsWindowStart == 0 {
            fpsWindowStart = now
            fpsFrameCount = 1
            return
        }
        fpsFrameCount += 1
        let elapsed = now - fpsWindowStart
        if elapsed >= 1.0 {
            liveFPS = Int((Double(fpsFrameCount) / elapsed).rounded())
            fpsFrameCount = 0
            fpsWindowStart = now
        }
    }

    private func stopListener() {
        listener?.cancel(); listener = nil
        authenticationTimer?.cancel()
        expiryTimer?.cancel()
        pendingPeer?.cancel(); pendingPeer = nil
    }
}
