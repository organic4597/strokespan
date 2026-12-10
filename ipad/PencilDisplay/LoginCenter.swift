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
            struct Login: Decodable { let token: String }
            let response: Login = try await request("/v1/auth/login", body: ["email": email, "password": password])
            token = response.token
            // The center session intentionally expires after 12 hours; no password is saved.
            hosts = try await request("/v1/devices", body: nil)
            signedIn = true
            UserDefaults.standard.set(origin, forKey: "centerAddress")
        } catch {
            self.error = error.localizedDescription
            token = nil
            signedIn = false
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
        let _: Bool? = try? await request("/v1/auth/logout", body: [:])
        token = nil
        hosts = []
        signedIn = false
        error = nil
    }

    private func request<T: Decodable>(_ path: String, body: [String: String]?) async throws -> T {
        guard let origin, let url = URL(string: origin + path) else {
            throw CenterError.message("Sign in to the login center first.")
        }
        var request = URLRequest(url: url)
        request.timeoutInterval = 15
        if let token { request.setValue("Bearer \(token)", forHTTPHeaderField: "Authorization") }
        if let body {
            request.httpMethod = "POST"
            request.setValue("application/json", forHTTPHeaderField: "Content-Type")
            request.httpBody = try JSONEncoder().encode(body)
        }
        let (data, response) = try await session.data(for: request)
        guard let http = response as? HTTPURLResponse, http.statusCode == 200 else {
            let code = (response as? HTTPURLResponse)?.statusCode ?? 0
            throw CenterError.message(code == 429 ? "Too many attempts. Wait a minute." :
                "The login center rejected the request (\(code)). Check your login or pairing code.")
        }
        return try JSONDecoder().decode(T.self, from: data)
    }
}

private enum CenterError: LocalizedError {
    case message(String)
    var errorDescription: String? {
        if case let .message(text) = self { return text }
        return nil
    }
}
