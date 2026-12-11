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

struct AuthorizedSession: Decodable {
    let host_id: String
    let endpoint: String
    let fingerprint: String
    let token: String
    var link: String { "\(endpoint)#\(fingerprint).\(token)" }
}

struct RegisteredHost: Decodable, Identifiable {
    let id: String
    let name: String
    let online: Bool?
    let last_seen: UInt64?
}

private final class NoRedirects: NSObject, URLSessionTaskDelegate {
    func urlSession(
        _ session: URLSession, task: URLSessionTask,
        willPerformHTTPRedirection response: HTTPURLResponse,
        newRequest request: URLRequest, completionHandler: @escaping (URLRequest?) -> Void
    ) { completionHandler(nil) }
}

@MainActor
final class LoginCenter: ObservableObject {
    @Published var address = UserDefaults.standard.string(forKey: "centerAddress") ?? ""
    @Published var email = ""
    @Published var password = ""
    @Published var code = ""
    @Published private(set) var hosts: [RegisteredHost] = []
    @Published private(set) var busy = false
    @Published private(set) var error: String?
    @Published private(set) var signedIn = false
    private var token: String?
    private var origin: String?
    private var refreshTask: Task<Bool, Never>?
    private let session = URLSession(
        configuration: .ephemeral, delegate: NoRedirects(), delegateQueue: nil
    )

    func login() async {
        guard !busy else { return }
        busy = true
        error = nil
        defer { busy = false; password = "" }
        do {
            guard let url = URLComponents(string: address.trimmingCharacters(in: .whitespacesAndNewlines)),
                  url.scheme == "https", url.host != nil,
                  url.user == nil, url.password == nil,
                  url.query == nil, url.fragment == nil,
                  url.path.isEmpty || url.path == "/"
            else { throw CenterError.message("Enter the login center HTTPS address.") }
            origin = url.url!.absoluteString.trimmingCharacters(in: CharacterSet(charactersIn: "/"))
            struct Login: Decodable {
                let token: String
                let refresh_token: String
            }
            let response: Login = try await send(
                "/v1/auth/login", body: ["email": email, "password": password], authorization: nil
            )
            token = response.token
            SecretStore.write("refreshToken", response.refresh_token)
            SecretStore.write("account", email)
            hosts = try await request("/v1/devices", body: nil)
            signedIn = true
            UserDefaults.standard.set(origin, forKey: "centerAddress")
        } catch {
            self.error = error.localizedDescription
            token = nil
            signedIn = false
        }
    }

    /// Restores a Keychain session. Network failures keep the token for a later
    /// attempt; only a rejected refresh token returns the user to the login form.
    func restore() async {
        guard !signedIn, !busy else { return }
        guard SecretStore.read("refreshToken") != nil,
              let stored = UserDefaults.standard.string(forKey: "centerAddress"),
              URL(string: stored) != nil
        else { return }
        origin = stored
        email = SecretStore.read("account") ?? email
        busy = true
        defer { busy = false }
        guard await refreshAccess() else {
            if SecretStore.read("refreshToken") != nil {
                error = "Cannot reach the login center. Check the network and try again."
            }
            return
        }
        do {
            hosts = try await request("/v1/devices", body: nil)
            signedIn = true
            error = nil
        } catch {
            self.error = error.localizedDescription
        }
    }

    func refreshHosts() async {
        guard signedIn else { return }
        do {
            hosts = try await request("/v1/devices", body: nil)
            error = nil
        } catch {
            self.error = error.localizedDescription
        }
    }

    func redeem() async -> AuthorizedSession? {
        guard !busy else { return nil }
        busy = true
        error = nil
        defer { busy = false }
        do {
            let grant: AuthorizedSession = try await request("/v1/pairing/redeem", body: ["code": code])
            code = ""
            hosts = (try? await request("/v1/devices", body: nil)) ?? hosts
            return grant
        } catch {
            self.error = error.localizedDescription
            return nil
        }
    }

    func grant(_ host: String) async throws -> AuthorizedSession {
        try await request("/v1/sessions/\(host)", body: [:])
    }

    func connectHost(_ host: String) async -> AuthorizedSession? {
        guard !busy else { return nil }
        busy = true
        error = nil
        defer { busy = false }
        do { return try await grant(host) }
        catch { self.error = error.localizedDescription; return nil }
    }

    func logout() async {
        let refresh = SecretStore.read("refreshToken")
        var body: [String: String] = [:]
        if let refresh { body["refresh_token"] = refresh }
        let _: Bool? = try? await request("/v1/auth/logout", body: body)
        signOutLocally()
        error = nil
    }

    private func signOutLocally() {
        token = nil
        hosts = []
        signedIn = false
        SecretStore.write("refreshToken", nil)
    }

    /// One refresh in flight at a time; parallel requests share the result.
    private func refreshAccess() async -> Bool {
        if let refreshTask { return await refreshTask.value }
        guard let stored = SecretStore.read("refreshToken"), let origin else { return false }
        let task = Task { () -> Bool in
            struct Refreshed: Decodable {
                let token: String
                let refresh_token: String
            }
            do {
                let refreshed: Refreshed = try await send(
                    "/v1/auth/refresh", body: ["refresh_token": stored], authorization: nil
                )
                token = refreshed.token
                SecretStore.write("refreshToken", refreshed.refresh_token)
                return true
            } catch CenterError.unauthorized {
                signOutLocally()
                return false
            } catch {
                return false
            }
        }
        refreshTask = task
        let refreshed = await task.value
        refreshTask = nil
        return refreshed
    }

    private func request<T: Decodable>(_ path: String, body: [String: String]?) async throws -> T {
        do {
            return try await send(path, body: body, authorization: token)
        } catch CenterError.unauthorized {
            guard await refreshAccess() else { throw CenterError.unauthorized }
            return try await send(path, body: body, authorization: token)
        }
    }

    private func send<T: Decodable>(
        _ path: String, body: [String: String]?, authorization: String?
    ) async throws -> T {
        guard let origin, let url = URL(string: origin + path) else {
            throw CenterError.message("Sign in to the login center first.")
        }
        var request = URLRequest(url: url)
        request.timeoutInterval = 15
        if let authorization {
            request.setValue("Bearer \(authorization)", forHTTPHeaderField: "Authorization")
        }
        if let body {
            request.httpMethod = "POST"
            request.setValue("application/json", forHTTPHeaderField: "Content-Type")
            request.httpBody = try JSONEncoder().encode(body)
        }
        let (data, response) = try await session.data(for: request)
        guard let http = response as? HTTPURLResponse else {
            throw CenterError.message("The login center returned an unexpected response.")
        }
        if http.statusCode == 401 { throw CenterError.unauthorized }
        guard http.statusCode == 200 else {
            throw CenterError.message(
                http.statusCode == 429
                    ? "Too many attempts. Wait a minute."
                    : "The login center rejected the request (\(http.statusCode)). Check your login or pairing code."
            )
        }
        return try JSONDecoder().decode(T.self, from: data)
    }
}

private enum CenterError: LocalizedError {
    case unauthorized
    case message(String)

    var errorDescription: String? {
        switch self {
        case .unauthorized:
            return "This session expired. Sign in again."
        case let .message(text):
            return text
        }
    }
}
