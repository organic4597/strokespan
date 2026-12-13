import Foundation
import Security

struct StoredSession: Codable, Equatable {
    let origin: String
    let account: String
    let refreshToken: String
}

struct AuthorizedSession: Decodable, Equatable {
    let host_id: String
    let endpoint: String
    let fingerprint: String
    let token: String
    var link: String { "\(endpoint)#\(fingerprint).\(token)" }
}

struct RegisteredHost: Decodable, Identifiable, Equatable {
    let id: String
    let name: String
    let online: Bool?
    let last_seen: UInt64?
    let legacy: Bool?
}

enum CenterSessionError: LocalizedError, Equatable {
    case invalidAddress
    case invalidCredentials
    case sessionExpired
    case rateLimited
    case networkFailure(String)
    case storageFailed(String)
    case serverRejected(Int)
    case notSignedIn
    case staleSession

    var errorDescription: String? {
        switch self {
        case .invalidAddress:
            return "Enter a valid HTTPS login center address."
        case .invalidCredentials:
            return "Incorrect account or password."
        case .sessionExpired:
            return "Your login session expired. Sign in again."
        case .rateLimited:
            return "Too many attempts. Wait a minute and try again."
        case .networkFailure(let detail):
            return detail.isEmpty ? "Could not reach the login center. Check your connection and retry." : detail
        case .storageFailed(let detail):
            return detail.isEmpty ? "Could not save your login session securely. Unlock your iPad and try again." : detail
        case .serverRejected(let code):
            return "The login center rejected the request (\(code)). Check your login or pairing code."
        case .notSignedIn:
            return "Sign in to the login center first."
        case .staleSession:
            return "Session changed."
        }
    }
}

protocol SessionStore {
    func loadSession() -> StoredSession?
    func saveSession(_ session: StoredSession) throws
    func deleteSession()
    func loadLegacyCredentials() -> (account: String, refreshToken: String)?
    func clearLegacyCredentials()
}

final class KeychainSessionStore: SessionStore {
    private let service = "StrokeSpan"
    private let sessionKey = "session.v2"

    func loadSession() -> StoredSession? {
        guard let data = readRaw(sessionKey) else { return nil }
        return try? JSONDecoder().decode(StoredSession.self, from: data)
    }

    func saveSession(_ session: StoredSession) throws {
        let data = try JSONEncoder().encode(session)
        try writeRaw(sessionKey, data: data)
    }

    func deleteSession() {
        deleteRaw(sessionKey)
        clearLegacyCredentials()
    }

    func loadLegacyCredentials() -> (account: String, refreshToken: String)? {
        guard let refreshData = readRaw("refreshToken"),
              let refreshToken = String(data: refreshData, encoding: .utf8),
              !refreshToken.isEmpty else {
            return nil
        }
        let account = readRaw("account")
            .flatMap { String(data: $0, encoding: .utf8) } ?? ""
        return (account, refreshToken)
    }

    func clearLegacyCredentials() {
        deleteRaw("refreshToken")
        deleteRaw("account")
    }

    private func readRaw(_ key: String) -> Data? {
        let query: [String: Any] = [
            kSecClass as String: kSecClassGenericPassword,
            kSecAttrService as String: service,
            kSecAttrAccount as String: key,
            kSecReturnData as String: true
        ]
        var result: CFTypeRef?
        guard SecItemCopyMatching(query as CFDictionary, &result) == errSecSuccess,
              let data = result as? Data else { return nil }
        return data
    }

    private func writeRaw(_ key: String, data: Data) throws {
        let query: [String: Any] = [
            kSecClass as String: kSecClassGenericPassword,
            kSecAttrService as String: service,
            kSecAttrAccount as String: key
        ]
        let attributes: [String: Any] = [
            kSecValueData as String: data,
            kSecAttrAccessible as String: kSecAttrAccessibleWhenUnlockedThisDeviceOnly
        ]
        let updateStatus = SecItemUpdate(query as CFDictionary, attributes as CFDictionary)
        if updateStatus == errSecSuccess {
            return
        }
        if updateStatus == errSecItemNotFound {
            var item = query
            item[kSecValueData as String] = data
            item[kSecAttrAccessible as String] = kSecAttrAccessibleWhenUnlockedThisDeviceOnly
            let addStatus = SecItemAdd(item as CFDictionary, nil)
            if addStatus == errSecSuccess {
                return
            }
            throw CenterSessionError.storageFailed("Keychain save failed (status \(addStatus)).")
        }
        throw CenterSessionError.storageFailed("Keychain update failed (status \(updateStatus)).")
    }

    private func deleteRaw(_ key: String) {
        let query: [String: Any] = [
            kSecClass as String: kSecClassGenericPassword,
            kSecAttrService as String: service,
            kSecAttrAccount as String: key
        ]
        SecItemDelete(query as CFDictionary)
    }
}

protocol CenterHTTPClient {
    func send(
        method: String,
        url: URL,
        body: Data?,
        authorization: String?
    ) async throws -> (statusCode: Int, data: Data)
}

private final class NoRedirectsDelegate: NSObject, URLSessionTaskDelegate {
    func urlSession(
        _ session: URLSession, task: URLSessionTask,
        willPerformHTTPRedirection response: HTTPURLResponse,
        newRequest request: URLRequest, completionHandler: @escaping (URLRequest?) -> Void
    ) { completionHandler(nil) }
}

final class URLSessionCenterClient: CenterHTTPClient {
    private let session = URLSession(
        configuration: .ephemeral,
        delegate: NoRedirectsDelegate(),
        delegateQueue: nil
    )

    func send(
        method: String,
        url: URL,
        body: Data?,
        authorization: String?
    ) async throws -> (statusCode: Int, data: Data) {
        var request = URLRequest(url: url)
        request.httpMethod = method
        request.timeoutInterval = 15
        if let authorization {
            request.setValue("Bearer \(authorization)", forHTTPHeaderField: "Authorization")
        }
        if let body {
            request.setValue("application/json", forHTTPHeaderField: "Content-Type")
            request.httpBody = body
        }
        do {
            let (data, response) = try await session.data(for: request)
            guard let http = response as? HTTPURLResponse else {
                throw CenterSessionError.networkFailure("Unexpected response from login center.")
            }
            return (http.statusCode, data)
        } catch let err as CenterSessionError {
            throw err
        } catch {
            throw CenterSessionError.networkFailure("Could not reach the login center. Check your network and retry.")
        }
    }
}

func validateCenterOrigin(_ raw: String) throws -> String {
    let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
    guard let components = URLComponents(string: trimmed),
          components.scheme?.lowercased() == "https",
          let host = components.host, !host.isEmpty,
          components.user == nil, components.password == nil,
          components.query == nil, components.fragment == nil,
          components.path.isEmpty || components.path == "/",
          let url = components.url else {
        throw CenterSessionError.invalidAddress
    }
    return url.absoluteString.trimmingCharacters(in: CharacterSet(charactersIn: "/"))
}

private enum RefreshOutcome {
    case refreshed
    case expired
    case failed(CenterSessionError)
}

@MainActor
final class CenterSessionEngine {
    private let client: CenterHTTPClient
    private let store: SessionStore

    private(set) var signedIn = false
    private(set) var origin: String?
    private(set) var account: String = ""
    private(set) var hosts: [RegisteredHost] = []

    private var accessToken: String?
    private var generation: UInt64 = 0
    private var refreshTask: (gen: UInt64, task: Task<RefreshOutcome, Never>)?

    init(client: CenterHTTPClient, store: SessionStore) {
        self.client = client
        self.store = store
    }

    func login(address: String, account: String, password: String) async throws {
        try await authenticate(path: "/v1/auth/login", address: address, account: account, password: password)
    }

    func signup(address: String, account: String, password: String) async throws {
        try await authenticate(path: "/v1/auth/signup", address: address, account: account, password: password)
    }

    private func authenticate(path: String, address: String, account: String, password: String) async throws {
        let normalizedOrigin = try validateCenterOrigin(address)
        let trimmedAccount = account.trimmingCharacters(in: .whitespacesAndNewlines)

        generation &+= 1
        let myGen = generation
        refreshTask = nil

        struct LoginPayload: Decodable {
            let token: String
            let refresh_token: String
        }
        let body = try JSONEncoder().encode(["email": trimmedAccount, "password": password])
        let url = URL(string: normalizedOrigin + path)!
        let (status, data) = try await client.send(method: "POST", url: url, body: body, authorization: nil)

        guard myGen == generation else { throw CenterSessionError.staleSession }

        if status == 401 { throw CenterSessionError.invalidCredentials }
        if status == 429 { throw CenterSessionError.rateLimited }
        guard status == 200 else { throw CenterSessionError.serverRejected(status) }

        let payload = try JSONDecoder().decode(LoginPayload.self, from: data)
        let stored = StoredSession(origin: normalizedOrigin, account: trimmedAccount, refreshToken: payload.refresh_token)
        // Atomic Keychain write MUST succeed before reporting signedIn = true.
        try store.saveSession(stored)
        store.clearLegacyCredentials()

        guard myGen == generation else { throw CenterSessionError.staleSession }

        self.origin = normalizedOrigin
        self.account = trimmedAccount
        self.accessToken = payload.token
        self.signedIn = true

        // Fetch initial devices; if device list fails transiently, keep signedIn = true.
        do {
            self.hosts = try await fetchDevicesInternal(expectedGen: myGen)
        } catch let err as CenterSessionError where err == .staleSession {
            throw err
        } catch {
            self.hosts = []
            throw error
        }
    }

    /// Restores a Keychain session (or migrates a legacy session if a valid origin is known).
    /// Network failures and 429 keep the stored token intact; only refresh 401 clears it.
    func restore(fallbackOrigin: String?) async throws -> Bool {
        let myGen = generation
        var stored = store.loadSession()
        if stored == nil,
           let fallbackOrigin,
           let validOrigin = try? validateCenterOrigin(fallbackOrigin),
           let legacy = store.loadLegacyCredentials() {
            let migrated = StoredSession(
                origin: validOrigin,
                account: legacy.account,
                refreshToken: legacy.refreshToken
            )
            try store.saveSession(migrated)
            store.clearLegacyCredentials()
            stored = migrated
        }
        guard let session = stored else {
            return false
        }
        guard myGen == generation else { return false }

        self.origin = session.origin
        self.account = session.account

        let outcome = await refreshAccess(expectedGen: myGen)
        guard myGen == generation else { return false }

        switch outcome {
        case .refreshed:
            self.signedIn = true
            self.hosts = try await fetchDevicesInternal(expectedGen: myGen)
            return true
        case .expired:
            self.signOutLocally(clearStore: true)
            throw CenterSessionError.sessionExpired
        case .failed(let err):
            // Keep stored session intact so the user can retry without re-entering credentials.
            throw err
        }
    }

    func refreshDevices() async throws -> [RegisteredHost] {
        guard signedIn else { throw CenterSessionError.notSignedIn }
        let myGen = generation
        let list = try await fetchDevicesInternal(expectedGen: myGen)
        guard myGen == generation else { throw CenterSessionError.staleSession }
        self.hosts = list
        return list
    }

    func redeem(code: String) async throws -> AuthorizedSession {
        guard signedIn else { throw CenterSessionError.notSignedIn }
        let myGen = generation
        let body = try JSONEncoder().encode(["code": code.trimmingCharacters(in: .whitespacesAndNewlines)])
        let grant: AuthorizedSession = try await authorizedRequest(
            method: "POST",
            path: "/v1/pairing/redeem",
            body: body,
            expectedGen: myGen
        )
        guard myGen == generation else { throw CenterSessionError.staleSession }
        if let updated = try? await fetchDevicesInternal(expectedGen: myGen), myGen == generation {
            self.hosts = updated
        }
        return grant
    }

    func grant(hostId: String) async throws -> AuthorizedSession {
        guard signedIn else { throw CenterSessionError.notSignedIn }
        let myGen = generation
        let body = try JSONEncoder().encode([String: String]())
        return try await authorizedRequest(
            method: "POST",
            path: "/v1/sessions/\(hostId)",
            body: body,
            expectedGen: myGen
        )
    }

    func deleteDevice(hostId: String) async throws {
        guard signedIn else { throw CenterSessionError.notSignedIn }
        let myGen = generation
        let _: Bool = try await authorizedRequest(
            method: "DELETE",
            path: "/v1/devices/\(hostId)",
            body: nil,
            expectedGen: myGen
        )
        guard myGen == generation else { throw CenterSessionError.staleSession }
        self.hosts.removeAll { $0.id == hostId }
        if let updated = try? await fetchDevicesInternal(expectedGen: myGen), myGen == generation {
            self.hosts = updated
        }
    }

    func logout() async {
        let prevOrigin = origin
        let prevAccess = accessToken
        let prevRefresh = store.loadSession()?.refreshToken

        generation &+= 1
        refreshTask = nil
        signOutLocally(clearStore: true)

        if let prevOrigin, let url = URL(string: prevOrigin + "/v1/auth/logout") {
            var payload: [String: String] = [:]
            if let prevRefresh { payload["refresh_token"] = prevRefresh }
            let body = try? JSONEncoder().encode(payload)
            _ = try? await client.send(method: "POST", url: url, body: body, authorization: prevAccess)
        }
    }

    private func signOutLocally(clearStore: Bool) {
        accessToken = nil
        hosts = []
        signedIn = false
        if clearStore {
            store.deleteSession()
        }
    }

    private func fetchDevicesInternal(expectedGen: UInt64) async throws -> [RegisteredHost] {
        try await authorizedRequest(method: "GET", path: "/v1/devices", body: nil, expectedGen: expectedGen)
    }

    private func authorizedRequest<T: Decodable>(
        method: String,
        path: String,
        body: Data?,
        expectedGen: UInt64
    ) async throws -> T {
        guard expectedGen == generation else { throw CenterSessionError.staleSession }
        guard let origin, let url = URL(string: origin + path) else {
            throw CenterSessionError.notSignedIn
        }

        let first = try await client.send(method: method, url: url, body: body, authorization: accessToken)
        guard expectedGen == generation else { throw CenterSessionError.staleSession }

        if first.statusCode == 200 {
            return try JSONDecoder().decode(T.self, from: first.data)
        }
        if first.statusCode == 429 {
            throw CenterSessionError.rateLimited
        }
        if first.statusCode != 401 {
            throw CenterSessionError.serverRejected(first.statusCode)
        }

        // Single coalesced refresh + exactly ONE retry.
        let outcome = await refreshAccess(expectedGen: expectedGen)
        guard expectedGen == generation else { throw CenterSessionError.staleSession }
        switch outcome {
        case .refreshed:
            break
        case .expired:
            signOutLocally(clearStore: true)
            throw CenterSessionError.sessionExpired
        case .failed(let err):
            throw err
        }

        let second = try await client.send(method: method, url: url, body: body, authorization: accessToken)
        guard expectedGen == generation else { throw CenterSessionError.staleSession }
        if second.statusCode == 200 {
            return try JSONDecoder().decode(T.self, from: second.data)
        }
        if second.statusCode == 401 {
            signOutLocally(clearStore: true)
            throw CenterSessionError.sessionExpired
        }
        if second.statusCode == 429 {
            throw CenterSessionError.rateLimited
        }
        throw CenterSessionError.serverRejected(second.statusCode)
    }

    /// Coalesces concurrent refreshes for the same session generation.
    private func refreshAccess(expectedGen: UInt64) async -> RefreshOutcome {
        if let existing = refreshTask, existing.gen == expectedGen {
            return await existing.task.value
        }
        guard expectedGen == generation else { return .failed(.staleSession) }
        guard let stored = store.loadSession() else {
            return .expired
        }
        guard let url = URL(string: stored.origin + "/v1/auth/refresh") else {
            return .failed(.invalidAddress)
        }

        let client = self.client
        let task = Task<RefreshOutcome, Never> {
            struct Refreshed: Decodable {
                let token: String
                let refresh_token: String
            }
            guard let body = try? JSONEncoder().encode(["refresh_token": stored.refreshToken]) else {
                return .failed(.networkFailure("Failed to encode refresh request."))
            }
            do {
                let (status, data) = try await client.send(
                    method: "POST",
                    url: url,
                    body: body,
                    authorization: nil
                )
                guard expectedGen == self.generation else {
                    return .failed(.staleSession)
                }
                if status == 401 {
                    return .expired
                }
                if status == 429 {
                    return .failed(.rateLimited)
                }
                guard status == 200 else {
                    return .failed(.serverRejected(status))
                }
                let refreshed = try JSONDecoder().decode(Refreshed.self, from: data)
                let updated = StoredSession(
                    origin: stored.origin,
                    account: stored.account,
                    refreshToken: refreshed.refresh_token
                )
                try self.store.saveSession(updated)
                guard expectedGen == self.generation else {
                    return .failed(.staleSession)
                }
                self.accessToken = refreshed.token
                self.origin = updated.origin
                self.account = updated.account
                return .refreshed
            } catch let err as CenterSessionError {
                return .failed(err)
            } catch {
                return .failed(.networkFailure(error.localizedDescription))
            }
        }
        refreshTask = (expectedGen, task)
        let outcome = await task.value
        if refreshTask?.gen == expectedGen {
            refreshTask = nil
        }
        return outcome
    }
}
