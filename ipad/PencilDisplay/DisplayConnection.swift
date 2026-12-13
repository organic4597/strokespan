import Combine
import CryptoKit
import Foundation
import Security
import UIKit

struct PenSample: Encodable {
    enum Phase: String, Encodable { case down, move, up }
    enum Click: String, Encodable { case left, right, drag, smart, scroll }

    var phase: Phase
    let x: Double
    let y: Double
    var pressure: Double
    let tilt_x: Double
    let tilt_y: Double
    /// Present for clicks, drag, smart auto-switch strokes, or wheel scroll.
    var click: Click? = nil
    /// Vertical wheel scroll notches (+ up, - down) for `.scroll`.
    var scroll_y: Double? = nil
}

/// Which input the screen accepts.
///
/// The two modes exist because one surface cannot serve both jobs: a pen that
/// draws cannot also press buttons, and a finger that presses buttons cannot
/// stay out of the way of a resting palm.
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
        case .tap: "Mouse: drag selects text, 1-tap clicks, 2-finger drag scrolls."
        }
    }

    var nextMode: InputMode {
        switch self {
        case .smart: .pen
        case .pen: .tap
        case .tap: .smart
        }
    }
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
    /// 0 while the user is connecting by hand, 1... while retrying.
    @Published private(set) var attempt = 0
    @Published private(set) var remoteAddress: String?

    private let defaults = UserDefaults.standard
    private var session: URLSession?
    private var socket: URLSessionWebSocketTask?
    private var receiveTask: Task<Void, Never>?
    private var heartbeatTask: Task<Void, Never>?
    private var sendTask: Task<Void, Never>?
    private var retryTask: Task<Void, Never>?
    private var pending: [PenSample] = []
    private var fpsFrameCount = 0
    private var fpsWindowStart: TimeInterval = 0
    private var link: String?
    private var renew: (() async throws -> String)?

    var savedLink: String? { SecretStore.read(Self.pairingKey) }
    var hasSavedLink: Bool { savedLink != nil }

    init() {
        if let legacy = defaults.string(forKey: Self.pairingKey) {
            SecretStore.write(Self.pairingKey, legacy)
            defaults.removeObject(forKey: Self.pairingKey)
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
        retryTask?.cancel()
        renew = nil
        attempt = 0
        start(text)
    }

    func connectAuthorized(_ grant: AuthorizedSession, renew: @escaping () async throws -> String) {
        retryTask?.cancel()
        self.renew = renew
        attempt = 0
        start(grant.link)
    }

    /// Drops the connection but keeps the saved pairing.
    func disconnect() {
        retryTask?.cancel()
        retryTask = nil
        attempt = 0
        status = .idle
        stop()
    }

    func forget() {
        retryTask?.cancel()
        retryTask = nil
        SecretStore.write(Self.pairingKey, nil)
        remoteAddress = nil
        attempt = 0
        status = .idle
        stop()
    }

    func send(_ sample: PenSample) {
        guard status == .streaming, let socket else { return }
        if sample.click == .scroll {
            if pending.last?.click == .scroll, let prev = pending.last?.scroll_y, let cur = sample.scroll_y {
                let merged = max(-18.0, min(18.0, prev + cur))
                pending[pending.count - 1] = PenSample(
                    phase: .move, x: sample.x, y: sample.y,
                    pressure: 0, tilt_x: 0, tilt_y: 0, click: .scroll, scroll_y: merged
                )
            } else if pending.count < 128 {
                pending.append(sample)
            }
        } else if (sample.click == nil || sample.click == .drag || sample.click == .smart), sample.phase == .move {
            if pending.last?.phase == .move && pending.last?.click == sample.click {
                pending[pending.count - 1] = sample
            } else if pending.count < 128 {
                pending.append(sample)
            }
            // Drop excess intermediate move samples rather than tearing down the session.
        } else {
            guard pending.count < 256 else {
                fail("The connection is too slow for pen input.")
                return
            }
            pending.append(sample)
        }
        guard sendTask == nil else { return }
        sendTask = Task { [weak self] in
            let encoder = JSONEncoder()
            do {
                while !Task.isCancelled, let self, self.socket === socket {
                    guard !self.pending.isEmpty else {
                        self.sendTask = nil
                        return
                    }
                    let data = try encoder.encode(self.pending.removeFirst())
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
        guard let pairing = PairingLink(text) else {
            status = .failed(
                "That is not a complete pairing link. Copy the whole wss:// line from the PC."
            )
            return
        }
        link = text
        remoteAddress = pairing.host

        let delegate = PinnedServer(fingerprint: pairing.fingerprint, host: pairing.host)
        let configuration = URLSessionConfiguration.ephemeral
        configuration.timeoutIntervalForRequest = 15
        let session = URLSession(configuration: configuration, delegate: delegate, delegateQueue: nil)
        var request = URLRequest(url: pairing.endpoint)
        request.setValue("Bearer \(pairing.token)", forHTTPHeaderField: "Authorization")
        let socket = session.webSocketTask(with: request)
        socket.maximumMessageSize = 8 * 1024 * 1024
        self.session = session
        self.socket = socket
        status = .connecting
        socket.resume()

        receiveTask = Task { [weak self] in
            do {
                while !Task.isCancelled {
                    let message = try await socket.receive()
                    guard let self, self.socket === socket else { return }
                    guard case let .data(data) = message else {
                        self.fail("The PC sent an image this iPad cannot read.")
                        return
                    }
                    if AudioMirrorPlayer.isAudioPacket(data) {
                        AudioMirrorPlayer.shared.enqueue(packet: data)
                        continue
                    }
                    let image = await Task.detached(priority: .userInitiated) {
                        UIImage(data: data)?.preparingForDisplay() ?? UIImage(data: data)
                    }.value
                    guard !Task.isCancelled, self.socket === socket else { return }
                    guard let image else {
                        self.fail("The PC sent an image this iPad cannot read.")
                        return
                    }
                    self.frame = image
                    self.recordFrameFPS()
                    if self.status != .streaming {
                        self.status = .streaming
                        self.attempt = 0
                        if self.renew == nil { SecretStore.write(Self.pairingKey, text) }
                    }
                }
            } catch {
                guard let self, self.socket === socket else { return }
                if (error as NSError).code == NSURLErrorServerCertificateUntrusted {
                    self.fail(
                        "The PC's certificate changed. Copy a new pairing link from the PC.",
                        retry: false
                    )
                } else {
                    self.fail("The connection to the PC dropped.")
                }
            }
        }
        heartbeatTask = Task { [weak self] in
            var missedPings = 0
            while !Task.isCancelled {
                do {
                    try await Task.sleep(nanoseconds: 8_000_000_000)
                } catch {
                    return
                }
                guard self?.socket === socket else { return }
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
                    missedPings = 0
                }
            }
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

    private func stop() {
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
        pending.removeAll(keepingCapacity: true)
        frame = nil
        liveFPS = 0
        fpsFrameCount = 0
        fpsWindowStart = 0
        AudioMirrorPlayer.shared.stop()
    }

    private func fail(_ message: String, retry: Bool = true) {
        stop()
        guard retry, attempt < Self.retryLimit, let link else {
            status = .failed(message)
            return
        }
        attempt += 1
        status = .connecting
        retryTask = Task { [weak self] in
            try? await Task.sleep(nanoseconds: 2_000_000_000)
            guard !Task.isCancelled, let self else { return }
            if let renew = self.renew {
                do { self.start(try await renew()) }
                catch { self.status = .failed("Sign in again to renew the connection.") }
            } else {
                self.start(link)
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
