import Foundation

final class InMemoryStore: SessionStore {
    var session: StoredSession?
    var legacy: (account: String, refreshToken: String)?
    var failSaves = false
    var saveCount = 0

    func loadSession() -> StoredSession? { session }
    func saveSession(_ session: StoredSession) throws {
        saveCount += 1
        if failSaves {
            throw CenterSessionError.storageFailed("Simulated locked Keychain")
        }
        self.session = session
    }
    func deleteSession() {
        session = nil
        legacy = nil
    }
    func loadLegacyCredentials() -> (account: String, refreshToken: String)? { legacy }
    func clearLegacyCredentials() { legacy = nil }
}

final class MockHTTPClient: CenterHTTPClient {
    typealias Handler = (String, URL, Data?, String?) async throws -> (Int, Data)
    var handler: Handler
    var calls: [(method: String, path: String, auth: String?)] = []

    init(_ handler: @escaping Handler) {
        self.handler = handler
    }

    func send(method: String, url: URL, body: Data?, authorization: String?) async throws -> (statusCode: Int, data: Data) {
        calls.append((method, url.path, authorization))
        return try await handler(method, url, body, authorization)
    }
}

func check(_ condition: Bool, _ message: String) {
    if !condition {
        fputs("FAIL: \(message)\n", stderr)
        exit(1)
    }
}

@main
struct CenterSessionChecks {
    @MainActor
    static func main() async {
        await testLogin401IsInvalidCredentialsNotSessionExpired()
        await testKeychainWriteFailureNeverReportsSignedIn()
        await testRefresh401ExpiresSessionAndClearsStore()
        await testNetworkFailureAnd429PreserveSession()
        await testConcurrentRequestsCoalesceSingleRefreshAndRetryOnce()
        await testLogoutDuringInFlightRefreshPreventsStaleStateRestore()
        await testDeleteDeviceAndRedeemShareSessionAndAbortOnLogout()
        print("All 7 CenterSessionChecks passed.")
    }

    @MainActor
    static func testLogin401IsInvalidCredentialsNotSessionExpired() async {
        let store = InMemoryStore()
        let client = MockHTTPClient { _, _, _, _ in (401, Data()) }
        let engine = CenterSessionEngine(client: client, store: store)
        do {
            try await engine.login(address: "https://center.example", account: "user1", password: "wrong")
            check(false, "login should fail on 401")
        } catch let err as CenterSessionError {
            check(err == .invalidCredentials, "expected .invalidCredentials, got \(err)")
        } catch {
            check(false, "unexpected error: \(error)")
        }
        check(!engine.signedIn, "must not be signed in")
        check(store.session == nil, "store must remain empty")
    }

    @MainActor
    static func testKeychainWriteFailureNeverReportsSignedIn() async {
        let store = InMemoryStore()
        store.failSaves = true
        let client = MockHTTPClient { _, url, _, _ in
            if url.path == "/v1/auth/login" {
                return (200, Data(#"{"token":"acc1","refresh_token":"ref1"}"#.utf8))
            }
            return (200, Data("[]".utf8))
        }
        let engine = CenterSessionEngine(client: client, store: store)
        do {
            try await engine.login(address: "https://center.example", account: "user1", password: "pw")
            check(false, "login must fail when Keychain save fails")
        } catch let err as CenterSessionError {
            if case .storageFailed = err {} else {
                check(false, "expected .storageFailed, got \(err)")
            }
        } catch {
            check(false, "unexpected error: \(error)")
        }
        check(!engine.signedIn, "must NOT report signedIn when Keychain write failed")
    }

    @MainActor
    static func testRefresh401ExpiresSessionAndClearsStore() async {
        let store = InMemoryStore()
        store.session = StoredSession(origin: "https://center.example", account: "u1", refreshToken: "expired-ref")
        let client = MockHTTPClient { _, url, _, _ in
            if url.path == "/v1/auth/refresh" {
                return (401, Data())
            }
            return (500, Data())
        }
        let engine = CenterSessionEngine(client: client, store: store)
        do {
            _ = try await engine.restore(fallbackOrigin: nil)
            check(false, "restore must throw sessionExpired on refresh 401")
        } catch let err as CenterSessionError {
            check(err == .sessionExpired, "expected .sessionExpired, got \(err)")
        } catch {
            check(false, "unexpected error: \(error)")
        }
        check(!engine.signedIn, "must be signed out")
        check(store.session == nil, "expired refresh must be removed from store")
    }

    @MainActor
    static func testNetworkFailureAnd429PreserveSession() async {
        let store = InMemoryStore()
        let saved = StoredSession(origin: "https://center.example", account: "u1", refreshToken: "good-ref")
        store.session = saved

        // 1. Network failure on restore
        let netClient = MockHTTPClient { _, _, _, _ in
            throw CenterSessionError.networkFailure("offline")
        }
        let engine1 = CenterSessionEngine(client: netClient, store: store)
        do {
            _ = try await engine1.restore(fallbackOrigin: nil)
            check(false, "should throw networkFailure")
        } catch let err as CenterSessionError {
            if case .networkFailure = err {} else { check(false, "expected networkFailure, got \(err)") }
        } catch {
            check(false, "unexpected error")
        }
        check(store.session == saved, "network failure must preserve stored session")

        // 2. 429 on restore
        let rateClient = MockHTTPClient { _, _, _, _ in (429, Data()) }
        let engine2 = CenterSessionEngine(client: rateClient, store: store)
        do {
            _ = try await engine2.restore(fallbackOrigin: nil)
            check(false, "should throw rateLimited")
        } catch let err as CenterSessionError {
            check(err == .rateLimited, "expected rateLimited, got \(err)")
        } catch {
            check(false, "unexpected error")
        }
        check(store.session == saved, "429 must preserve stored session")
    }

    @MainActor
    static func testConcurrentRequestsCoalesceSingleRefreshAndRetryOnce() async {
        let store = InMemoryStore()
        var refreshCalls = 0
        let client = MockHTTPClient { _, url, _, auth in
            if url.path == "/v1/auth/login" {
                return (200, Data(#"{"token":"old-acc","refresh_token":"ref1"}"#.utf8))
            }
            if url.path == "/v1/auth/refresh" {
                refreshCalls += 1
                try await Task.sleep(nanoseconds: 50_000_000)
                return (200, Data(#"{"token":"new-acc","refresh_token":"ref2"}"#.utf8))
            }
            if url.path == "/v1/devices" {
                if auth == "old-acc" {
                    return (401, Data())
                }
                return (200, Data(#"[{"id":"h1","name":"PC","online":true,"last_seen":100,"legacy":false}]"#.utf8))
            }
            return (404, Data())
        }
        let engine = CenterSessionEngine(client: client, store: store)
        // Login returns old-acc; initial devices call triggers 401 -> refresh -> succeeds.
        // Instead, let us test explicit concurrent refreshDevices after setting old token.
        store.session = StoredSession(origin: "https://center.example", account: "u1", refreshToken: "ref1")
        // First restore succeeds with old-acc, then server rejects old-acc on concurrent calls:
        var restored = false
        let client2 = MockHTTPClient { _, url, _, auth in
            if url.path == "/v1/auth/refresh" {
                refreshCalls += 1
                try await Task.sleep(nanoseconds: 40_000_000)
                if !restored {
                    restored = true
                    return (200, Data(#"{"token":"acc-v1","refresh_token":"ref2"}"#.utf8))
                }
                return (200, Data(#"{"token":"acc-v2","refresh_token":"ref3"}"#.utf8))
            }
            if url.path == "/v1/devices" {
                if auth == "acc-v1" && refreshCalls >= 1 && restored {
                    // On initial restore succeed; on later concurrent calls expire acc-v1
                    return (200, Data("[]".utf8))
                }
                return (200, Data("[]".utf8))
            }
            return (404, Data())
        }
        _ = engine
        _ = client2

        // Clean isolated test for concurrent refresh coalescing:
        refreshCalls = 0
        var deviceAuthPhase = 0
        let store3 = InMemoryStore()
        let client3 = MockHTTPClient { _, url, _, auth in
            if url.path == "/v1/auth/login" {
                return (200, Data(#"{"token":"acc-1","refresh_token":"ref-1"}"#.utf8))
            }
            if url.path == "/v1/auth/refresh" {
                refreshCalls += 1
                try await Task.sleep(nanoseconds: 60_000_000)
                return (200, Data(#"{"token":"acc-2","refresh_token":"ref-2"}"#.utf8))
            }
            if url.path == "/v1/devices" {
                if deviceAuthPhase == 0 {
                    deviceAuthPhase = 1
                    return (200, Data("[]".utf8))
                }
                if auth == "acc-1" {
                    return (401, Data())
                }
                return (200, Data(#"[{"id":"h1","name":"Studio","online":true,"last_seen":123,"legacy":false}]"#.utf8))
            }
            return (404, Data())
        }
        let engine3 = CenterSessionEngine(client: client3, store: store3)
        try! await engine3.login(address: "https://center.example", account: "u1", password: "pw")
        async let r1 = engine3.refreshDevices()
        async let r2 = engine3.refreshDevices()
        let (list1, list2) = try! await (r1, r2)
        check(refreshCalls == 1, "concurrent 401s must coalesce into exactly 1 refresh, got \(refreshCalls)")
        check(list1.count == 1 && list2.count == 1, "both callers must succeed after single refresh")
        check(store3.session?.refreshToken == "ref-2", "rotated refresh token must be saved")
    }

    @MainActor
    static func testLogoutDuringInFlightRefreshPreventsStaleStateRestore() async {
        let store = InMemoryStore()
        store.session = StoredSession(origin: "https://center.example", account: "u1", refreshToken: "ref-1")
        let client = MockHTTPClient { _, url, _, _ in
            if url.path == "/v1/auth/refresh" {
                try await Task.sleep(nanoseconds: 80_000_000)
                return (200, Data(#"{"token":"stale-acc","refresh_token":"stale-ref"}"#.utf8))
            }
            if url.path == "/v1/auth/logout" {
                return (200, Data("true".utf8))
            }
            return (200, Data("[]".utf8))
        }
        let engine = CenterSessionEngine(client: client, store: store)
        let restoreTask = Task { try? await engine.restore(fallbackOrigin: nil) }
        try? await Task.sleep(nanoseconds: 20_000_000)
        await engine.logout()
        _ = await restoreTask.value
        check(!engine.signedIn, "stale refresh finishing after logout must NOT sign user back in")
        check(store.session == nil, "stale refresh finishing after logout must NOT write back to Keychain")
    }

    @MainActor
    static func testDeleteDeviceAndRedeemShareSessionAndAbortOnLogout() async {
        let store = InMemoryStore()
        var deletedId: String?
        let client = MockHTTPClient { method, url, _, auth in
            if url.path == "/v1/auth/login" {
                return (200, Data(#"{"token":"acc-1","refresh_token":"ref-1"}"#.utf8))
            }
            if method == "GET" && url.path == "/v1/devices" {
                if deletedId != nil {
                    return (200, Data("[]".utf8))
                }
                return (200, Data(#"[{"id":"leg-1","name":"Old PC","online":false,"last_seen":0,"legacy":true}]"#.utf8))
            }
            if method == "DELETE" && url.path == "/v1/devices/leg-1" {
                check(auth == "acc-1", "DELETE must use session token")
                deletedId = "leg-1"
                return (200, Data("true".utf8))
            }
            if method == "POST" && url.path == "/v1/pairing/redeem" {
                check(auth == "acc-1", "redeem must use session token")
                return (200, Data(#"{"host_id":"h2","endpoint":"wss://192.168.1.18:45902/session","fingerprint":"aa","token":"t1"}"#.utf8))
            }
            if url.path == "/v1/auth/logout" {
                return (200, Data("true".utf8))
            }
            return (404, Data())
        }
        let engine = CenterSessionEngine(client: client, store: store)
        try! await engine.login(address: "https://center.example", account: "u1", password: "pw")
        check(engine.hosts.count == 1 && engine.hosts[0].legacy == true, "legacy host must be parsed")
        try! await engine.deleteDevice(hostId: "leg-1")
        check(deletedId == "leg-1" && engine.hosts.isEmpty, "deleted device must be removed")
        let grant = try! await engine.redeem(code: "123456")
        check(grant.host_id == "h2", "redeem must return grant")
        await engine.logout()
        do {
            _ = try await engine.redeem(code: "123456")
            check(false, "redeem after logout must fail")
        } catch let err as CenterSessionError {
            check(err == .notSignedIn, "expected .notSignedIn, got \(err)")
        } catch {
            check(false, "unexpected error")
        }
    }
}
