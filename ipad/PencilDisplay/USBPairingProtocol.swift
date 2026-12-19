import CryptoKit
import Foundation

/// Persisted independently of the centre account. The ID is a lookup hint;
/// the pairing protocol must verify possession of the associated secret.
struct USBPairingCredential: Codable, Equatable {
    let pairingID: String
    let secret: Data
}

protocol USBPairingStorage {
    func load(pairingID: String) throws -> USBPairingCredential?
    func save(_ credential: USBPairingCredential) throws
    func delete(pairingID: String) throws
    func listIDs() throws -> [String]
}

enum USBPairingCrypto {
    static let protocolVersion: UInt8 = 2
    static let maxFailedAttempts = 5
    static let defaultCodeTTL: TimeInterval = 180

    static func isValidPairCode(_ code: String) -> Bool {
        let bytes = Array(code.utf8)
        return bytes.count == 6 && bytes.allSatisfy { $0 >= 48 && $0 <= 57 }
    }

    static func generateSixDigitCode() -> String {
        var rng = SystemRandomNumberGenerator()
        let value = Int.random(in: 0..<1_000_000, using: &rng)
        return String(format: "%06d", value)
    }

    static func randomBytes(_ count: Int) -> Data {
        var rng = SystemRandomNumberGenerator()
        var bytes = [UInt8](repeating: 0, count: count)
        for i in 0..<count {
            bytes[i] = UInt8.random(in: 0...255, using: &rng)
        }
        return Data(bytes)
    }

    static func toHex(_ data: Data) -> String {
        data.map { String(format: "%02x", $0) }.joined()
    }

    static func fromHex(_ hex: String, expectedLength: Int) -> Data? {
        let utf8 = Array(hex.utf8)
        guard utf8.count == expectedLength * 2 else { return nil }
        var out = Data(capacity: expectedLength)
        var i = 0
        while i < utf8.count {
            guard let hi = hexVal(utf8[i]), let lo = hexVal(utf8[i + 1]) else { return nil }
            out.append((hi << 4) | lo)
            i += 2
        }
        return out
    }

    private static func hexVal(_ byte: UInt8) -> UInt8? {
        switch byte {
        case 48...57: return byte - 48
        case 97...102: return byte - 87
        case 65...70: return byte - 55
        default: return nil
        }
    }

    static func constantTimeEqual(_ lhs: Data, _ rhs: Data) -> Bool {
        guard lhs.count == rhs.count else { return false }
        var diff: UInt8 = 0
        for (a, b) in zip(lhs, rhs) {
            diff |= a ^ b
        }
        return diff == 0
    }

    /// Matches Rust `usb_auth::derive_pair_keys` bit-for-bit.
    static func derivePairKeys(
        sharedSecret: Data,
        cPub: Data,
        sPub: Data,
        cNonce: Data,
        sNonce: Data,
        code6: String
    ) -> (authKey: Data, secret: Data) {
        var saltInput = Data("strokespan-usb-v2-salt:".utf8)
        saltInput.append(cNonce)
        saltInput.append(sNonce)
        let saltHash = Data(SHA256.hash(data: saltInput))

        var info = Data("strokespan-usb-v2-pair:".utf8)
        info.append(cPub)
        info.append(sPub)
        info.append(Data(code6.utf8))

        let derived = HKDF<SHA256>.deriveKey(
            inputKeyMaterial: SymmetricKey(data: sharedSecret),
            salt: saltHash,
            info: info,
            outputByteCount: 64
        )
        let okm = derived.withUnsafeBytes { Data($0) }
        return (Data(okm[0..<32]), Data(okm[32..<64]))
    }

    static func pairProof(
        authKey: Data,
        label: String,
        cPub: Data,
        sPub: Data,
        cNonce: Data,
        sNonce: Data
    ) -> Data {
        var msg = Data(label.utf8)
        msg.append(cPub)
        msg.append(sPub)
        msg.append(cNonce)
        msg.append(sNonce)
        let mac = HMAC<SHA256>.authenticationCode(for: msg, using: SymmetricKey(data: authKey))
        return Data(mac)
    }

    static func resumeProof(
        secret: Data,
        label: String,
        pairingID: String,
        cNonce: Data,
        sNonce: Data
    ) -> Data {
        var msg = Data(label.utf8)
        msg.append(Data(pairingID.utf8))
        msg.append(cNonce)
        msg.append(sNonce)
        let mac = HMAC<SHA256>.authenticationCode(for: msg, using: SymmetricKey(data: secret))
        return Data(mac)
    }
}

enum USBHandshakeOutcome {
    case sendAndContinue(Data)
    case authenticated(reply: Data, pairingID: String, paired: Bool)
    case failed(reply: Data?, code: String, message: String)
}

/// Pure Foundation+CryptoKit server-side USB V2 handshake & 6-digit code manager.
final class USBPairingServer {
    var viewOffer: String?
    var supportedCodecs: [String] = []
    private var negotiated: [String] = []
    private(set) var activeCode: String?
    private(set) var expiresAt: Date?
    private(set) var failedAttempts: Int = 0
    private(set) var codeUsed: Bool = false

    private enum PendingHandshake {
        case pair(pairingID: String, expectedClientProof: Data, secret: Data)
        case resume(pairingID: String, expectedClientProof: Data)
    }

    private var pending: PendingHandshake?

    var isLocked: Bool {
        failedAttempts >= USBPairingCrypto.maxFailedAttempts
    }

    @discardableResult
    func issueNewCode(now: Date = Date(), ttl: TimeInterval = USBPairingCrypto.defaultCodeTTL) -> String {
        let code = USBPairingCrypto.generateSixDigitCode()
        activeCode = code
        expiresAt = now.addingTimeInterval(ttl)
        failedAttempts = 0
        codeUsed = false
        pending = nil
        return code
    }

    /// Deterministic code setter for tests.
    func setCodeForTesting(_ code: String, now: Date = Date(), ttl: TimeInterval = USBPairingCrypto.defaultCodeTTL) {
        activeCode = code
        expiresAt = now.addingTimeInterval(ttl)
        failedAttempts = 0
        codeUsed = false
        pending = nil
    }

    func clearCode() {
        activeCode = nil
        expiresAt = nil
        pending = nil
    }

    func resetPending() {
        pending = nil
    }

    func handleFirstMessage(_ data: Data, store: USBPairingStorage, now: Date = Date()) -> USBHandshakeOutcome {
        pending = nil
        guard data.count <= 2048,
              let obj = (try? JSONSerialization.jsonObject(with: data)) as? [String: Any],
              let type = obj["type"] as? String,
              let version = obj["v"] as? Int,
              version == Int(USBPairingCrypto.protocolVersion)
        else {
            return .failed(
                reply: encodeError("unsupported_version"),
                code: "unsupported_version",
                message: "Unsupported USB protocol version. Update Windows StrokeSpan Host."
            )
        }

        let offered = obj["codecs"] as? [String] ?? []
        negotiated = supportedCodecs.filter { offered.contains($0) }
        if offered.contains("view1"), let viewOffer { negotiated.append(viewOffer) }
        switch type {
        case "pair_hello":
            return handlePairHello(obj, now: now)
        case "resume_hello":
            return handleResumeHello(obj, store: store)
        default:
            return .failed(
                reply: encodeError("unexpected_message"),
                code: "unexpected_message",
                message: "Unexpected USB handshake message."
            )
        }
    }

    func handleSecondMessage(_ data: Data, store: USBPairingStorage, now: Date = Date()) -> USBHandshakeOutcome {
        guard let current = pending else {
            return .failed(
                reply: encodeError("unexpected_message"),
                code: "unexpected_message",
                message: "No pending USB handshake."
            )
        }
        pending = nil

        guard data.count <= 2048,
              let obj = (try? JSONSerialization.jsonObject(with: data)) as? [String: Any],
              let type = obj["type"] as? String,
              let version = obj["v"] as? Int,
              version == Int(USBPairingCrypto.protocolVersion),
              let cProofHex = obj["c_proof"] as? String,
              let cProof = USBPairingCrypto.fromHex(cProofHex, expectedLength: 32)
        else {
            return .failed(
                reply: encodeError("invalid_message"),
                code: "invalid_message",
                message: "Malformed USB handshake finish message."
            )
        }

        switch current {
        case .pair(let pairingID, let expectedClientProof, let secret):
            guard type == "pair_finish" else {
                return .failed(
                    reply: encodeError("unexpected_message"),
                    code: "unexpected_message",
                    message: "Expected pair_finish."
                )
            }
            if isLocked {
                return .failed(
                    reply: encodeError("locked"),
                    code: "locked",
                    message: "Too many failed attempts. Issue a new 6-digit USB code."
                )
            }
            if codeUsed || activeCode == nil || (expiresAt != nil && now > expiresAt!) {
                return .failed(
                    reply: encodeError("code_expired"),
                    code: "code_expired",
                    message: "USB 6-digit code expired. Issue a new code."
                )
            }
            guard USBPairingCrypto.constantTimeEqual(cProof, expectedClientProof) else {
                failedAttempts += 1
                if isLocked {
                    activeCode = nil
                    expiresAt = nil
                    return .failed(
                        reply: encodeError("locked"),
                        code: "locked",
                        message: "Too many failed attempts. Issue a new 6-digit USB code."
                    )
                }
                return .failed(
                    reply: encodeError("invalid_code"),
                    code: "invalid_code",
                    message: "Incorrect 6-digit USB code (\(failedAttempts)/\(USBPairingCrypto.maxFailedAttempts))."
                )
            }

            // Persist to Keychain BEFORE reporting Ready.
            do {
                try store.save(USBPairingCredential(pairingID: pairingID, secret: secret))
            } catch {
                return .failed(
                    reply: encodeError("ipad_storage_failed"),
                    code: "ipad_storage_failed",
                    message: "Failed to save USB pairing in iPad Keychain. Unlock iPad and retry."
                )
            }

            codeUsed = true
            activeCode = nil
            expiresAt = nil
            return .authenticated(
                reply: encodeReady(paired: true, pairingID: pairingID),
                pairingID: pairingID,
                paired: true
            )

        case .resume(let pairingID, let expectedClientProof):
            guard type == "resume_finish" else {
                return .failed(
                    reply: encodeError("unexpected_message"),
                    code: "unexpected_message",
                    message: "Expected resume_finish."
                )
            }
            guard USBPairingCrypto.constantTimeEqual(cProof, expectedClientProof) else {
                return .failed(
                    reply: encodeError("invalid_proof"),
                    code: "invalid_proof",
                    message: "USB credential verification failed."
                )
            }
            return .authenticated(
                reply: encodeReady(paired: true, pairingID: pairingID),
                pairingID: pairingID,
                paired: true
            )
        }
    }

    private func handlePairHello(_ obj: [String: Any], now: Date) -> USBHandshakeOutcome {
        if isLocked {
            return .failed(
                reply: encodeError("locked"),
                code: "locked",
                message: "Too many failed attempts. Tap New Code to issue a fresh 6-digit code."
            )
        }
        guard let code = activeCode, !codeUsed else {
            return .failed(
                reply: encodeError("no_code"),
                code: "no_code",
                message: "No active 6-digit USB code. Tap New Code on iPad."
            )
        }
        if let exp = expiresAt, now > exp {
            activeCode = nil
            expiresAt = nil
            return .failed(
                reply: encodeError("code_expired"),
                code: "code_expired",
                message: "USB 6-digit code expired. Tap New Code on iPad."
            )
        }
        guard let cPubHex = obj["c_pub"] as? String,
              let cNonceHex = obj["c_nonce"] as? String,
              let cPub = USBPairingCrypto.fromHex(cPubHex, expectedLength: 32),
              let cNonce = USBPairingCrypto.fromHex(cNonceHex, expectedLength: 16),
              let clientKey = try? Curve25519.KeyAgreement.PublicKey(rawRepresentation: cPub)
        else {
            return .failed(
                reply: encodeError("invalid_message"),
                code: "invalid_message",
                message: "Malformed pair_hello message."
            )
        }

        let serverPriv = Curve25519.KeyAgreement.PrivateKey()
        let sPub = serverPriv.publicKey.rawRepresentation
        let sNonce = USBPairingCrypto.randomBytes(16)
        guard let shared = try? serverPriv.sharedSecretFromKeyAgreement(with: clientKey) else {
            return .failed(
                reply: encodeError("key_agreement_failed"),
                code: "key_agreement_failed",
                message: "USB key agreement failed."
            )
        }
        let sharedData = shared.withUnsafeBytes { Data($0) }
        let (authKey, secret) = USBPairingCrypto.derivePairKeys(
            sharedSecret: sharedData,
            cPub: cPub,
            sPub: sPub,
            cNonce: cNonce,
            sNonce: sNonce,
            code6: code
        )
        let sProof = USBPairingCrypto.pairProof(
            authKey: authKey,
            label: "server-proof:",
            cPub: cPub,
            sPub: sPub,
            cNonce: cNonce,
            sNonce: sNonce
        )
        let expectedClientProof = USBPairingCrypto.pairProof(
            authKey: authKey,
            label: "client-proof:",
            cPub: cPub,
            sPub: sPub,
            cNonce: cNonce,
            sNonce: sNonce
        )
        let pairingID = UUID().uuidString.lowercased()
        pending = .pair(pairingID: pairingID, expectedClientProof: expectedClientProof, secret: secret)

        let challenge: [String: Any] = [
            "type": "pair_challenge",
            "v": Int(USBPairingCrypto.protocolVersion),
            "s_pub": USBPairingCrypto.toHex(sPub),
            "s_nonce": USBPairingCrypto.toHex(sNonce),
            "s_proof": USBPairingCrypto.toHex(sProof),
            "pairing_id": pairingID,
        ]
        guard let reply = try? JSONSerialization.data(withJSONObject: challenge) else {
            pending = nil
            return .failed(reply: encodeError("internal_error"), code: "internal_error", message: "Encoding error.")
        }
        return .sendAndContinue(reply)
    }

    private func handleResumeHello(_ obj: [String: Any], store: USBPairingStorage) -> USBHandshakeOutcome {
        guard let pairingID = obj["pairing_id"] as? String,
              !pairingID.isEmpty,
              let cNonceHex = obj["c_nonce"] as? String,
              let cNonce = USBPairingCrypto.fromHex(cNonceHex, expectedLength: 16)
        else {
            return .failed(
                reply: encodeError("invalid_message"),
                code: "invalid_message",
                message: "Malformed resume_hello message."
            )
        }

        let credential: USBPairingCredential?
        do {
            credential = try store.load(pairingID: pairingID)
        } catch {
            return .failed(
                reply: encodeError("ipad_storage_failed"),
                code: "ipad_storage_failed",
                message: "Cannot read iPad Keychain for USB resume. Unlock iPad and retry."
            )
        }

        guard let cred = credential else {
            return .failed(
                reply: encodeError("unknown_pairing"),
                code: "unknown_pairing",
                message: "PC is not registered on this iPad. Pair with a 6-digit USB code."
            )
        }

        let sNonce = USBPairingCrypto.randomBytes(16)
        let sProof = USBPairingCrypto.resumeProof(
            secret: cred.secret,
            label: "resume-server:",
            pairingID: pairingID,
            cNonce: cNonce,
            sNonce: sNonce
        )
        let expectedClientProof = USBPairingCrypto.resumeProof(
            secret: cred.secret,
            label: "resume-client:",
            pairingID: pairingID,
            cNonce: cNonce,
            sNonce: sNonce
        )
        pending = .resume(pairingID: pairingID, expectedClientProof: expectedClientProof)

        let challenge: [String: Any] = [
            "type": "resume_challenge",
            "v": Int(USBPairingCrypto.protocolVersion),
            "s_nonce": USBPairingCrypto.toHex(sNonce),
            "s_proof": USBPairingCrypto.toHex(sProof),
        ]
        guard let reply = try? JSONSerialization.data(withJSONObject: challenge) else {
            pending = nil
            return .failed(reply: encodeError("internal_error"), code: "internal_error", message: "Encoding error.")
        }
        return .sendAndContinue(reply)
    }

    private func encodeReady(paired: Bool, pairingID: String) -> Data {
        var obj: [String: Any] = [
            "type": "ready",
            "v": Int(USBPairingCrypto.protocolVersion),
            "paired": paired,
            "pairing_id": pairingID,
        ]
        if !negotiated.isEmpty { obj["codecs"] = negotiated }
        return (try? JSONSerialization.data(withJSONObject: obj)) ?? Data()
    }

    private func encodeError(_ code: String) -> Data {
        let obj: [String: Any] = [
            "type": "error",
            "v": Int(USBPairingCrypto.protocolVersion),
            "code": code,
        ]
        return (try? JSONSerialization.data(withJSONObject: obj)) ?? Data()
    }
}
