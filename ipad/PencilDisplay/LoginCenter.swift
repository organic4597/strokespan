import Combine
import Foundation
import Security

enum SecretStore {
    static func read(_ key: String) -> String? {
        let query: [String: Any] = [
            kSecClass as String: kSecClassGenericPassword,
            kSecAttrService as String: "StrokeSpan",
            kSecAttrAccount as String: key,
            kSecReturnData as String: true
        ]
        var result: CFTypeRef?
        guard SecItemCopyMatching(query as CFDictionary, &result) == errSecSuccess,
              let data = result as? Data else { return nil }
        return String(data: data, encoding: .utf8)
    }

    static func write(_ key: String, _ value: String?) {
        let query: [String: Any] = [
            kSecClass as String: kSecClassGenericPassword,
            kSecAttrService as String: "StrokeSpan",
            kSecAttrAccount as String: key
        ]
        SecItemDelete(query as CFDictionary)
        if let value {
            var item = query
            item[kSecValueData as String] = Data(value.utf8)
            item[kSecAttrAccessible as String] = kSecAttrAccessibleWhenUnlockedThisDeviceOnly
            SecItemAdd(item as CFDictionary, nil)
        }
    }
}

@MainActor
final class LoginCenter: ObservableObject {
    static let defaultOrigin = "https://strokespan.pyochang.online"

    @Published var address: String
    @Published var email = ""
    @Published var password = ""
    @Published var code = ""
    @Published private(set) var hosts: [RegisteredHost] = []
    @Published private(set) var busy = false
    @Published private(set) var error: String?
    @Published private(set) var refreshFailed = false
    @Published private(set) var signedIn = false
    @Published private(set) var signedInAccount = ""
    @Published private(set) var signedInOrigin = ""

    private let engine: CenterSessionEngine
    private var autoRefreshTask: Task<Void, Never>?

    init() {
        let store = KeychainSessionStore()
        let savedOrigin = store.loadSession()?.origin
            ?? UserDefaults.standard.string(forKey: "centerAddress")
            ?? Self.defaultOrigin
        self.address = savedOrigin.isEmpty ? Self.defaultOrigin : savedOrigin
        self.engine = CenterSessionEngine(client: URLSessionCenterClient(), store: store)
    }

    private func syncFromEngine() {
        signedIn = engine.signedIn
        hosts = engine.hosts
        signedInAccount = engine.account
        signedInOrigin = engine.origin ?? ""
        if let origin = engine.origin, !origin.isEmpty {
            address = origin
            UserDefaults.standard.set(origin, forKey: "centerAddress")
        }
        if !signedIn {
            stopAutoRefresh()
        }
    }

    func startAutoRefresh() {
        guard signedIn, autoRefreshTask == nil else { return }
        autoRefreshTask = Task { [weak self] in
            while !Task.isCancelled {
                try? await Task.sleep(nanoseconds: 25_000_000_000)
                guard !Task.isCancelled, let self, self.signedIn else { break }
                if !self.busy {
                    await self.refresh(silent: true)
                }
            }
        }
    }

    func stopAutoRefresh() {
        autoRefreshTask?.cancel()
        autoRefreshTask = nil
    }

    func login() async {
        guard !busy else { return }
        busy = true
        error = nil
        refreshFailed = false
        let enteredPassword = password
        password = ""
        defer { busy = false }
        do {
            try await engine.login(address: address, account: email, password: enteredPassword)
            syncFromEngine()
            startAutoRefresh()
        } catch let err as CenterSessionError where err == .staleSession {
            syncFromEngine()
        } catch {
            syncFromEngine()
            self.error = error.localizedDescription
            self.refreshFailed = signedIn
        }
    }

    func restore() async {
        guard !busy else { return }
        if signedIn {
            await refresh(silent: true)
            return
        }
        busy = true
        error = nil
        refreshFailed = false
        defer { busy = false }
        do {
            let restored = try await engine.restore(fallbackOrigin: address)
            syncFromEngine()
            if restored {
                startAutoRefresh()
            }
        } catch let err as CenterSessionError where err == .staleSession {
            syncFromEngine()
        } catch {
            syncFromEngine()
            self.error = error.localizedDescription
            self.refreshFailed = signedIn
        }
    }

    func refresh(silent: Bool = false) async {
        guard signedIn else { return }
        if !silent {
            guard !busy else { return }
            busy = true
        }
        defer { if !silent { busy = false } }
        do {
            _ = try await engine.refreshDevices()
            syncFromEngine()
            error = nil
            refreshFailed = false
        } catch let err as CenterSessionError where err == .staleSession {
            syncFromEngine()
        } catch {
            syncFromEngine()
            self.error = error.localizedDescription
            self.refreshFailed = signedIn
        }
    }

    func redeem() async -> AuthorizedSession? {
        guard !busy else { return nil }
        busy = true
        error = nil
        defer { busy = false }
        do {
            let grant = try await engine.redeem(code: code)
            code = ""
            syncFromEngine()
            refreshFailed = false
            return grant
        } catch let err as CenterSessionError where err == .staleSession {
            syncFromEngine()
            return nil
        } catch {
            syncFromEngine()
            self.error = error.localizedDescription
            return nil
        }
    }

    func grant(_ host: String) async throws -> AuthorizedSession {
        try await engine.grant(hostId: host)
    }

    func connectHost(_ host: String) async -> AuthorizedSession? {
        guard !busy else { return nil }
        busy = true
        error = nil
        defer { busy = false }
        do {
            return try await engine.grant(hostId: host)
        } catch let err as CenterSessionError where err == .staleSession {
            syncFromEngine()
            return nil
        } catch {
            syncFromEngine()
            self.error = error.localizedDescription
            return nil
        }
    }

    func deleteHost(_ hostId: String) async {
        guard !busy else { return }
        busy = true
        error = nil
        defer { busy = false }
        do {
            try await engine.deleteDevice(hostId: hostId)
            syncFromEngine()
            refreshFailed = false
        } catch let err as CenterSessionError where err == .staleSession {
            syncFromEngine()
        } catch {
            syncFromEngine()
            self.error = error.localizedDescription
        }
    }

    func logout() async {
        stopAutoRefresh()
        await engine.logout()
        syncFromEngine()
        code = ""
        password = ""
        error = nil
        refreshFailed = false
    }
}
