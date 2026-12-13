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

    @discardableResult
    static func write(_ key: String, _ value: String?, replace: Bool = true) -> Bool {
        let query: [String: Any] = [
            kSecClass as String: kSecClassGenericPassword,
            kSecAttrService as String: "StrokeSpan",
            kSecAttrAccount as String: key
        ]
        guard let value else {
            let status = SecItemDelete(query as CFDictionary)
            return status == errSecSuccess || status == errSecItemNotFound
        }
        let attributes: [String: Any] = [
            kSecValueData as String: Data(value.utf8),
            kSecAttrAccessible as String: kSecAttrAccessibleWhenUnlockedThisDeviceOnly
        ]
        if replace {
            let status = SecItemUpdate(query as CFDictionary, attributes as CFDictionary)
            if status == errSecSuccess { return true }
            guard status == errSecItemNotFound else { return false }
        }
        let item = query.merging(attributes) { _, new in new }
        return SecItemAdd(item as CFDictionary, nil) == errSecSuccess
    }
}

struct AvailableUpdate: Equatable {
    let version: String
    let installURL: URL?
}

@MainActor
final class LoginCenter: ObservableObject {
    static let defaultOrigin = "https://strokespan.pyochang.online"

    @Published var address: String
    @Published var email = ""
    @Published var password = ""
    @Published var confirmPassword = ""
    @Published var code = ""
    @Published private(set) var hosts: [RegisteredHost] = []
    @Published private(set) var busy = false
    @Published private(set) var error: String?
    @Published private(set) var refreshFailed = false
    @Published private(set) var signedIn = false
    @Published private(set) var signedInAccount = ""
    @Published private(set) var signedInOrigin = ""
    @Published private(set) var availableUpdate: AvailableUpdate?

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

    func signup() async {
        guard !busy else { return }
        if password.count < 8 {
            error = "Password must be at least 8 characters."
            return
        }
        if password != confirmPassword {
            error = "Passwords do not match."
            return
        }
        busy = true
        error = nil
        refreshFailed = false
        let enteredPassword = password
        password = ""
        confirmPassword = ""
        defer { busy = false }
        do {
            try await engine.signup(address: address, account: email, password: enteredPassword)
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

    /// Checks `<origin>/api/releases/latest` for a newer TrollStore IPA without blocking login.
    func checkForUpdates() async {
        let candidateOrigin = signedInOrigin.isEmpty ? address : signedInOrigin
        guard let normalized = try? validateCenterOrigin(candidateOrigin),
              let url = URL(string: normalized + "/api/releases/latest") else { return }
        struct Manifest: Decodable {
            struct Asset: Decodable {
                let id: String
                let available: Bool
                let version: String?
                let build: Int?
            }
            let notes: String?
            let assets: [Asset]
        }
        var request = URLRequest(url: url)
        request.timeoutInterval = 10
        guard let (data, response) = try? await URLSession.shared.data(for: request),
              let http = response as? HTTPURLResponse, http.statusCode == 200,
              let manifest = try? JSONDecoder().decode(Manifest.self, from: data) else { return }
        let currentShort = (Bundle.main.infoDictionary?["CFBundleShortVersionString"] as? String) ?? ""
        let currentBuild = Int(Bundle.main.infoDictionary?["CFBundleVersion"] as? String ?? "") ?? 0
        let label = UpdatePolicy.label(in: manifest.notes ?? "")
        guard let ipa = manifest.assets.first(where: { $0.id == "ipad" && $0.available }),
              let version = ipa.version ?? label?.0,
              UpdatePolicy.isNewer(version, ipa.build ?? label?.1, than: currentShort, build: currentBuild) else {
            availableUpdate = nil
            return
        }
        let build = (ipa.build ?? label?.1).map { " (\($0))" } ?? ""
        let urlString = "apple-magnifier://install?url=\(normalized)/downloads/StrokeSpan-iPad.ipa"
        availableUpdate = AvailableUpdate(version: version + build, installURL: URL(string: urlString))
    }
}
