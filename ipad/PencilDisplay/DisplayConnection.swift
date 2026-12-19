import Combine
import CryptoKit
import Foundation
import Security
import UIKit

extension LatestFrameDecoder where Output == UIImage? {
    convenience init(deliver: @escaping @MainActor @Sendable (UIImage?, Int) -> Void) {
        self.init(decode: { data in
            guard let image = UIImage(data: data) else { return nil }
            return image.preparingForDisplay() ?? image
        }, deliver: deliver)
    }
}

/// Which input the screen accepts.
///
/// Smart follows the host app. Pen and Mouse explicitly choose how to
/// interpret Apple Pencil contacts regardless of the foreground app.
enum InputMode: String, CaseIterable, Identifiable {
    case smart
    case pen
    case tap

    var id: String { rawValue }

    var title: String {
        switch self {
        case .smart: "Smart"
        case .pen: "Pen"
        case .tap: "Mouse"
        }
    }

    var symbol: String {
        switch self {
        case .smart: "wand.and.stars"
        case .pen: "pencil.tip"
        case .tap: "hand.tap"
        }
    }

    var summary: String {
        switch self {
        case .smart: "Smart: Mouse in browsers/apps, Pen in drawing apps. 2-finger drag scrolls."
        case .pen: "Pen draws with pressure. 2-finger drag scrolls; palm ignored."
        case .tap: "Mouse: tap or drag with Pencil or finger. Two fingers scroll."
        }
    }

    var nextMode: InputMode {
        switch self {
        case .smart: .tap
        case .pen: .tap
        case .tap: .pen
        }
    }
}

final class AckState: @unchecked Sendable {
    private let lock = NSLock()
    private var enabled = false
    private var inFlight = 0

    func setEnabled(_ value: Bool) {
        lock.lock(); defer { lock.unlock() }
        enabled = value
        inFlight = 0
    }

    func begin() -> Bool {
        lock.lock(); defer { lock.unlock() }
        guard enabled, inFlight < 8 else { return false }
        inFlight += 1
        return true
    }

    func finish() {
        lock.lock(); defer { lock.unlock() }
        inFlight = max(0, inFlight - 1)
    }
}

struct VideoViewport {
    var width: Int
    var height: Int
    var adaptive: Bool

    var offer: String { "view1:\(width):\(height):\(adaptive ? 1 : 0)" }
    var command: String { adaptive ? "video:auto:1" : "video:auto:0" }
}

@MainActor
final class DisplayConnection: ObservableObject {
    enum Status: Equatable {
        case idle
        case connecting
        case streaming
        case failed(String)
    }

    private static let pairingKey = "pairingLink"
    private static let retryLimit = 3

    @Published private(set) var status = Status.idle
    @Published private(set) var frame: UIImage?
    @Published private(set) var liveFPS: Int = 0
    @Published private(set) var decodeLatencyMS: Int?
    @Published private(set) var rttMS: Int?
    /// 0 while the user is connecting by hand, 1... while retrying.
    @Published private(set) var attempt = 0
    @Published private(set) var remoteAddress: String?

    @Published private(set) var virtualPen = false
    let microphone = Microphone()
    private(set) var registeredHost: String?
    private let defaults = UserDefaults.standard
    private var session: URLSession?
    private var socket: URLSessionWebSocketTask?
    var viewport: VideoViewport?
    private var supportsQuality = false
    private var supportsFeedback = false
    private let ackState = AckState()
    private var negotiatedViewport: VideoViewport?
    private var viewportTask: Task<Void, Never>?
    private var audioSocket: URLSessionWebSocketTask?
    private var udpReceiver: UDPVideoReceiver?
    @Published private(set) var udpDiagnostics = UDPDiagnosticsSnapshot()
    private var audioTask: Task<Void, Never>?
    private var playbackID: UUID?
    private var receiveTask: Task<Void, Never>?
    private var heartbeatTask: Task<Void, Never>?
    private var sendTask: Task<Void, Never>?
    private var retryTask: Task<Void, Never>?
    private var pending = PenQueue()
    private var fpsFrameCount = 0
    private var fpsWindowStart: TimeInterval = 0
    private var retryPolicy = RetryPolicy()

    var canRetryCurrent: Bool {
        guard case .failed = status else { return false }
        return retryPolicy.target != nil
    }

    var savedLink: String? { SecretStore.read(Self.pairingKey) }
    var hasSavedLink: Bool { savedLink != nil }

    init() {
        if let legacy = defaults.string(forKey: Self.pairingKey) {
            // A locked Keychain can look empty. Migration must never overwrite an existing item.
            if let current = savedLink, PairingLink(current) != nil {
                defaults.removeObject(forKey: Self.pairingKey)
            } else if PairingLink(legacy) != nil,
                      SecretStore.write(Self.pairingKey, legacy, replace: false), savedLink == legacy {
                defaults.removeObject(forKey: Self.pairingKey)
            }
        }
        if let saved = savedLink, let pairing = PairingLink(saved) {
            remoteAddress = pairing.host
        }
    }

    func connectSaved() {
        guard let saved = savedLink else { return }
        connect(saved)
    }

    func connect(_ text: String) {
        registeredHost = nil
        select(PairingLink(text) == nil ? nil : .manual(text))
        start(text)
    }

    func connectAuthorized(_ grant: AuthorizedSession, renew: @escaping @MainActor () async throws -> String) {
        registeredHost = grant.host_id
        select(.authorized(renew))
        start(grant.link)
    }

    private func select(_ target: RetryPolicy.Target?) {
        retryTask?.cancel()
        retryTask = nil
        retryPolicy.select(target)
        attempt = 0
    }

    func retryCurrent() {
        guard canRetryCurrent, let target = retryPolicy.target else { return }
        select(target)
        scheduleRetry(delayed: false)
    }

    func disconnect() {
        select(nil)
        stop()
        remoteAddress = savedLink.flatMap { PairingLink($0)?.host }
        status = .idle
    }

    func forget() {
        if let savedLink, let link = PairingLink(savedLink) { microphone.revoke("tls:" + link.fingerprint) }
        disconnect()
        defaults.removeObject(forKey: Self.pairingKey)
        guard SecretStore.write(Self.pairingKey, nil) else {
            status = .failed("Could not remove the saved pairing. Unlock the iPad and try again.")
            return
        }
        remoteAddress = nil
    }

    func send(_ sample: PenSample) {
        guard status == .streaming, let socket else { return }
        guard pending.enqueue(sample) else {
            fail("The connection is too slow for pen input.")
            return
        }
        startSending(on: socket)
    }

    func send(_ snapshot: OverlaySnapshot) {
        guard status == .streaming, let socket else { return }
        pending.enqueue(snapshot: snapshot)
        startSending(on: socket)
    }

    private func startSending(on socket: URLSessionWebSocketTask) {
        guard sendTask == nil else { return }
        sendTask = Task { [weak self] in
            let encoder = JSONEncoder()
            do {
                while !Task.isCancelled, let self, self.socket === socket {
                    guard let item = self.pending.popOutgoing() else {
                        self.sendTask = nil
                        return
                    }
                    let data: Data
                    switch item {
                    case .sample(let sample): data = try encoder.encode(sample)
                    case .snapshot(let snapshot):
                        data = try await snapshot.encoded()
                        guard !Task.isCancelled, self.socket === socket else { return }
                    }
                    try await socket.send(.string(String(decoding: data, as: UTF8.self)))
                }
            } catch {
                guard let self, self.socket === socket else { return }
                self.fail("Windows disconnected during pen input.")
            }
        }
    }

    private func start(_ text: String) {
        retryTask = nil
        stop()
        remoteAddress = nil
        guard let pairing = PairingLink(text) else {
            status = .failed(
                "That is not a complete pairing link. Copy the whole wss:// line from the PC."
            )
            return
        }
        remoteAddress = pairing.host

        let delegate = PinnedServer(fingerprint: pairing.fingerprint, host: pairing.host)
        let configuration = URLSessionConfiguration.ephemeral
        configuration.timeoutIntervalForRequest = 15
        let session = URLSession(configuration: configuration, delegate: delegate, delegateQueue: nil)
        let micID = registeredHost.map { "account:" + $0 } ?? "tls:" + pairing.fingerprint
        var request = URLRequest(url: pairing.endpoint)
        negotiatedViewport = viewport
        request.setValue(viewport?.offer, forHTTPHeaderField: "X-StrokeSpan-View")
        request.setValue("split1-opus", forHTTPHeaderField: "X-StrokeSpan-Audio")
        request.setValue("rtt1", forHTTPHeaderField: "X-StrokeSpan-Feedback")
        request.setValue("ack1", forHTTPHeaderField: "X-StrokeSpan-Feedback-Ack")
        request.setValue("udp1", forHTTPHeaderField: "X-StrokeSpan-Video-Transport")
        request.setValue("PEN1", forHTTPHeaderField: "X-StrokeSpan-Pen")
        request.setValue("MIC1", forHTTPHeaderField: "X-StrokeSpan-Mic")
        request.setValue((H264Decoder.codecs + ["jpeg"]).joined(separator: ","), forHTTPHeaderField: "X-StrokeSpan-Codecs")
        request.setValue("Bearer \(pairing.token)", forHTTPHeaderField: "Authorization")
        let socket = session.webSocketTask(with: request)
        socket.maximumMessageSize = 8 * 1024 * 1024
        self.session = session
        self.socket = socket
        status = .connecting
        let decoder = StreamDecoder(control: { [weak self] command in
            guard self?.socket === socket else { return }
            socket.send(.string(command)) { _ in }
        }) { [weak self] image, ms in
            guard let self, self.socket === socket else { return }
            guard let image else {
                self.fail("The PC sent an image this iPad cannot read.")
                return
            }
            self.frame = image
            self.decodeLatencyMS = ms
            self.recordFrameFPS()
            if self.status != .streaming {
                self.status = .streaming
                self.attempt = 0
                if case .manual = self.retryPolicy.target,
                   SecretStore.write(Self.pairingKey, text) {
                    self.defaults.removeObject(forKey: Self.pairingKey)
                }
            }
        }
        socket.resume()

        let playback = UUID()
        playbackID = playback
        AudioMirrorPlayer.shared.beginWiFi(playback)
        receiveTask = Task.detached(priority: .userInitiated) { [weak self] in
            do {
                while !Task.isCancelled {
                    let message = try await socket.receive()
                    guard !Task.isCancelled else { return }
                    guard case let .data(data) = message else { throw URLError(.cannotDecodeContentData) }
                    if data.count == 36 && data.starts(with: "SND1".utf8) {
                        await self?.openAudio(ticket: data.dropFirst(4), endpoint: pairing.endpoint, playback: playback)
                    } else if data == Data("FOK1".utf8) {
                        await self?.enableFeedback(on: socket, ack: false)
                    } else if data == Data("FOK2".utf8) {
                        await self?.enableFeedback(on: socket, ack: true)
                    } else if data.count == 47 && data.starts(with: "UOK1".utf8) {
                        if let offer = UDPOffer.decode(data) {
                            await self?.startUDP(offer: offer, host: pairing.host, socket: socket, decoder: decoder)
                        }
                    } else if data == Data("UACT".utf8) {
                        await self?.activateUDP(on: socket)
                    } else if data.count == 4 && (data == Data("POK1".utf8) || data == Data("MOK1".utf8) || data == Data("QOK1".utf8)) {
                        await self?.acknowledge(data, on: socket, micID: micID)
                    } else if data.count == 4 && data == Data("PCM1".utf8) {
                        AudioMirrorPlayer.shared.resumePCM(session: playback)
                    } else if AudioMirrorPlayer.isAudioPacket(data) {
                        AudioMirrorPlayer.shared.enqueue(packet: data, session: playback)
                    } else {
                        if data.starts(with: "VID1".utf8) {
                            await self?.acknowledgeVideo(data, on: socket)
                        }
                        await decoder.submitWiFi(data)
                    }
                }
            } catch {
                await self?.receiveFailed(error, on: socket)
            }
        }
        heartbeatTask = Task { [weak self] in
            var missedPings = 0
            while !Task.isCancelled {
                do {
                    try await Task.sleep(nanoseconds: 2_000_000_000)
                } catch {
                    return
                }
                guard self?.socket === socket else { return }
                let pingStart = ProcessInfo.processInfo.systemUptime
                let failed: Bool = await withCheckedContinuation { continuation in
                    socket.sendPing { error in
                        continuation.resume(returning: error != nil)
                    }
                }
                guard !Task.isCancelled, let self, self.socket === socket else { return }
                if failed {
                    missedPings += 1
                    if missedPings >= 2 {
                        self.fail("The PC stopped responding.")
                        return
                    }
                } else {
                    let rtt = Int(((ProcessInfo.processInfo.systemUptime - pingStart) * 1000).rounded())
                    self.rttMS = rtt
                    missedPings = 0
                    if self.supportsFeedback, self.socket === socket {
                        socket.send(.string("video:rtt:\(min(rtt, 10_000))")) { _ in }
                    }
                }
            }
        }
    }

    nonisolated private func acknowledgeVideo(_ data: Data, on socket: URLSessionWebSocketTask) {
        guard data.count >= 9, ackState.begin() else { return }
        let start = data.startIndex
        let seq = UInt32(data[start + 5]) | (UInt32(data[start + 6]) << 8)
            | (UInt32(data[start + 7]) << 16) | (UInt32(data[start + 8]) << 24)
        socket.send(.string("video:ack:\(seq)")) { [ackState] _ in ackState.finish() }
    }

    private func enableFeedback(on socket: URLSessionWebSocketTask, ack: Bool) {
        guard self.socket === socket else { return }
        supportsFeedback = true
        ackState.setEnabled(ack)
        if let viewport, let negotiatedViewport, viewport.width != negotiatedViewport.width {
            scheduleViewportUpdate()
        }
    }

    /// View size is updated locally immediately; orientation changes are sent once
    /// after the rotation settles so the host does not restart its encoder repeatedly.
    func updateViewport(_ view: VideoViewport) {
        let widthChanged = viewport?.width != view.width
        viewport = view
        guard widthChanged else { return }
        scheduleViewportUpdate()
    }

    private func scheduleViewportUpdate() {
        guard supportsFeedback, socket != nil else { return }
        viewportTask?.cancel()
        viewportTask = Task { [weak self] in
            do { try await Task.sleep(nanoseconds: 350_000_000) } catch { return }
            guard !Task.isCancelled, let self, let socket = self.socket,
                  let viewport = self.viewport else { return }
            self.negotiatedViewport = viewport
            socket.send(.string("video:view:\(viewport.width):\(viewport.height)")) { _ in }
        }
    }

    func setAdaptiveQuality(_ enabled: Bool) {
        viewport?.adaptive = enabled
        guard supportsQuality, let viewport, let socket else { return }
        socket.send(.string(viewport.command)) { _ in }
    }

    func usePCM(for id: UUID) {
        guard playbackID == id else { return }
        audioTask?.cancel()
        audioSocket?.cancel(with: .goingAway, reason: nil)
        audioTask = nil
        audioSocket = nil
    }

    private func openAudio(ticket: Data, endpoint: URL, playback: UUID) {
        guard playbackID == playback, audioSocket == nil, let session,
              ticket.count == 32, ticket.allSatisfy({ (48...57).contains($0) || (97...102).contains($0) }) else { return }
        var request = URLRequest(url: endpoint.deletingLastPathComponent().appendingPathComponent("audio"))
        request.setValue("Bearer " + String(decoding: ticket, as: UTF8.self), forHTTPHeaderField: "Authorization")
        let stream = session.webSocketTask(with: request)
        stream.maximumMessageSize = 64 * 1024
        audioSocket = stream
        stream.resume()
        audioTask = Task.detached(priority: .userInitiated) {
            defer { stream.cancel(with: .goingAway, reason: nil) }
            do {
                while !Task.isCancelled {
                    let message = try await stream.receive()
                    guard !Task.isCancelled, case let .data(data) = message else { return }
                    if data == Data("AOK1".utf8) { continue }
                    guard AudioMirrorPlayer.isAudioPacket(data) else { return }
                    AudioMirrorPlayer.shared.enqueue(packet: data, session: playback, dedicated: true)
                }
            } catch {
                // The host resumes PCM over the main socket when this connection closes.
                return
            }
        }
    }

    private func acknowledge(_ data: Data, on socket: URLSessionWebSocketTask, micID: String) {
        guard self.socket === socket else { return }
        if data == Data("QOK1".utf8) {
            supportsQuality = true
            if let viewport { setAdaptiveQuality(viewport.adaptive) }
            return
        }
        if data == Data("POK1".utf8) { virtualPen = true; return }
        guard !microphone.available else { return }
        microphone.connect(micID) { [weak self] packet, done in
            guard self?.socket === socket else { done(); return }
            socket.send(.data(packet)) { _ in done() }
        }
    }

    private func receiveFailed(_ error: Error, on socket: URLSessionWebSocketTask) {
        guard self.socket === socket else { return }
        switch (error as NSError).code {
        case NSURLErrorServerCertificateUntrusted:
            fail("The PC's certificate changed. Copy a new pairing link from the PC.", retry: false)
        case NSURLErrorCannotDecodeContentData:
            fail("The PC sent an image this iPad cannot read.")
        default:
            fail("The connection to the PC dropped.")
        }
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

    private func startUDP(offer: UDPOffer, host: String, socket: URLSessionWebSocketTask, decoder: StreamDecoder) {
        guard self.socket === socket else { return }
        udpReceiver?.stop()
        let receiver = UDPVideoReceiver(
            offer: offer,
            host: host,
            onFrame: { vid1 in
                Task { await decoder.submitWiFi(vid1) }
            },
            onControl: { [weak socket] cmd in
                socket?.send(.string(cmd)) { _ in }
            },
            onStats: { [weak self] snap in
                Task { @MainActor in
                    self?.udpDiagnostics = snap
                }
            }
        )
        udpReceiver = receiver
        receiver.start()
    }

    private func activateUDP(on socket: URLSessionWebSocketTask) {
        guard self.socket === socket else { return }
        udpReceiver?.setActive(true)
    }

    private func stop() {
        udpReceiver?.stop()
        udpReceiver = nil
        udpDiagnostics = UDPDiagnosticsSnapshot()
        if let playbackID { usePCM(for: playbackID) }
        playbackID = nil
        supportsQuality = false
        supportsFeedback = false
        ackState.setEnabled(false)
        negotiatedViewport = nil
        viewportTask?.cancel()
        viewportTask = nil
        virtualPen = false
        microphone.disconnect()
        receiveTask?.cancel()
        heartbeatTask?.cancel()
        sendTask?.cancel()
        socket?.cancel(with: .goingAway, reason: nil)
        session?.invalidateAndCancel()
        receiveTask = nil
        heartbeatTask = nil
        sendTask = nil
        socket = nil
        session = nil
        decodeLatencyMS = nil
        rttMS = nil
        pending = PenQueue()
        frame = nil
        liveFPS = 0
        fpsFrameCount = 0
        fpsWindowStart = 0
        AudioMirrorPlayer.shared.stop()
    }

    private func fail(_ message: String, retry: Bool = true) {
        stop()
        guard retry, attempt < Self.retryLimit, retryPolicy.target != nil else {
            status = .failed(message)
            return
        }
        attempt += 1
        scheduleRetry(delayed: true)
    }

    private func scheduleRetry(delayed: Bool) {
        guard let target = retryPolicy.target else { return }
        let generation = retryPolicy.generation
        status = .connecting
        retryTask = Task { [weak self] in
            if delayed { try? await Task.sleep(nanoseconds: 2_000_000_000) }
            guard let self, self.retryPolicy.accepts(generation) else { return }
            switch target {
            case .manual(let link):
                self.start(link)
            case .authorized(let renew):
                do {
                    let link = try await renew()
                    guard self.retryPolicy.accepts(generation) else { return }
                    self.start(link)
                } catch {
                    guard self.retryPolicy.accepts(generation) else { return }
                    self.retryTask = nil
                    self.status = .failed("Sign in again to renew the connection.")
                }
            }
        }
    }
}

private struct PairingLink {
    let endpoint: URL
    let host: String
    let fingerprint: String
    let token: String

    init?(_ text: String) {
        guard var link = URLComponents(string: text.trimmingCharacters(in: .whitespacesAndNewlines)),
              link.scheme == "wss", link.path == "/session",
              link.user == nil, link.password == nil, link.query == nil,
              let host = link.host, !host.isEmpty,
              let port = link.port, (1...65535).contains(port),
              let fragment = link.fragment
        else { return nil }

        let parts = fragment.split(separator: ".", maxSplits: 1, omittingEmptySubsequences: false)
        let hexDigits = Set("0123456789abcdef")
        guard parts.count == 2, parts[0].count == 64,
              parts[0].allSatisfy({ hexDigits.contains($0) }),
              (parts[1].count == 32 && parts[1].allSatisfy({ hexDigits.contains($0) }))
                || (parts[1].hasPrefix("s1.") && parts[1].count <= 2048
                    && parts[1].allSatisfy({ $0.isASCII && ($0.isLetter || $0.isNumber || "._-".contains($0)) }))
        else { return nil }

        link.fragment = nil
        guard let endpoint = link.url else { return nil }
        self.endpoint = endpoint
        self.host = host
        self.fingerprint = String(parts[0])
        self.token = String(parts[1])
    }
}

private final class PinnedServer: NSObject, URLSessionTaskDelegate {
    let fingerprint: String
    let host: String

    init(fingerprint: String, host: String) {
        self.fingerprint = fingerprint
        self.host = host
    }

    func urlSession(
        _ session: URLSession, didReceive challenge: URLAuthenticationChallenge,
        completionHandler: @escaping (URLSession.AuthChallengeDisposition, URLCredential?) -> Void
    ) {
        let space = challenge.protectionSpace
        guard space.authenticationMethod == NSURLAuthenticationMethodServerTrust, space.host == host,
              let trust = space.serverTrust,
              let certificates = SecTrustCopyCertificateChain(trust) as? [SecCertificate],
              let leaf = certificates.first
        else {
            completionHandler(.cancelAuthenticationChallenge, nil)
            return
        }
        let digest = SHA256.hash(data: SecCertificateCopyData(leaf) as Data)
        let actual = digest.map { String(format: "%02x", $0) }.joined()
        guard actual == fingerprint else {
            completionHandler(.cancelAuthenticationChallenge, nil)
            return
        }
        completionHandler(.useCredential, URLCredential(trust: trust))
    }

    func urlSession(
        _ session: URLSession, task: URLSessionTask,
        willPerformHTTPRedirection response: HTTPURLResponse,
        newRequest request: URLRequest, completionHandler: @escaping (URLRequest?) -> Void
    ) {
        completionHandler(nil)
    }
}
