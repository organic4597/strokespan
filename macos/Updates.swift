import AppKit
import CryptoKit

struct Release: Decodable {
    struct Asset: Decodable {
        let id: String
        let filename: String
        let available: Bool
        let sha256: String?
        let size_bytes: Int?
    }
    let version: String
    let assets: [Asset]
    static let file = "strokespan-macos-arm64.dmg"
    private static let center = URL(string: "https://strokespan.pyochang.online/")!

    var mac: Asset? {
        assets.first { item in
            guard item.id == "macos-arm64", item.filename == Self.file, item.available,
                  let digest = item.sha256, digest.utf8.count == 64, digest.allSatisfy(\.isHexDigit),
                  let size = item.size_bytes else { return false }
            return (1...536870912).contains(size)
        }
    }

    func newer(than installed: String) -> Bool {
        func parse(_ value: String) -> (numbers: [UInt], beta: UInt?)? {
            let text = value.hasPrefix("v") ? String(value.dropFirst()) : value
            let parts = text.components(separatedBy: "-beta.")
            guard parts.count <= 2 else { return nil }
            let fields = parts[0].split(separator: ".", omittingEmptySubsequences: false)
            guard fields.count == 3, fields.allSatisfy({ !$0.isEmpty && $0.utf8.allSatisfy { (48...57).contains($0) } }) else { return nil }
            let numbers = fields.compactMap { UInt($0) }
            guard numbers.count == 3 else { return nil }
            if parts.count == 2 {
                guard !parts[1].isEmpty, parts[1].utf8.allSatisfy({ (48...57).contains($0) }), let beta = UInt(parts[1]) else { return nil }
                return (numbers, beta)
            }
            return (numbers, nil)
        }
        guard let current = parse(installed), let next = parse(version) else { return false }
        // Stable installations only receive stable updates. Beta installations may receive either.
        if current.beta == nil && next.beta != nil { return false }
        if current.numbers != next.numbers { return current.numbers.lexicographicallyPrecedes(next.numbers) }
        switch (current.beta, next.beta) {
        case let (.some(old), .some(new)): return old < new
        case (.some, .none): return true
        default: return false
        }
    }

    static func latest() async throws -> Release {
        let url = center.appendingPathComponent("api/releases/latest")
        let request = URLRequest(url: url, cachePolicy: .reloadIgnoringLocalCacheData, timeoutInterval: 12)
        let (data, response) = try await URLSession.shared.data(for: request)
        guard (response as? HTTPURLResponse)?.statusCode == 200, response.url == url, data.count <= 1_048_576 else {
            throw URLError(.badServerResponse)
        }
        return try JSONDecoder().decode(Release.self, from: data)
    }

    func verified(_ bytes: Data) -> Bool {
        guard let mac, bytes.count == mac.size_bytes else { return false }
        let digest = SHA256.hash(data: bytes).map { String(format: "%02x", $0) }.joined()
        return digest == mac.sha256?.lowercased()
    }

    func download() async throws -> URL {
        let url = Self.center.appendingPathComponent("downloads/" + Self.file)
        let (temp, response) = try await URLSession.shared.download(from: url)
        guard (response as? HTTPURLResponse)?.statusCode == 200, response.url == url,
              let mac, response.expectedContentLength == -1 || response.expectedContentLength == Int64(mac.size_bytes ?? 0),
              verified(try Data(contentsOf: temp, options: .mappedIfSafe)) else { throw URLError(.cannotDecodeContentData) }
        let downloads = try FileManager.default.url(for: .downloadsDirectory, in: .userDomainMask, appropriateFor: nil, create: true)
        let destination = downloads.appendingPathComponent("StrokeSpan-\(version)-\(UUID().uuidString.prefix(6)).dmg")
        try FileManager.default.moveItem(at: temp, to: destination)
        return destination
    }
}

@MainActor final class Updates: ObservableObject {
    @Published var busy = false
    @Published var note = ""
    @Published var automatic = !UserDefaults.standard.bool(forKey: "disableUpdateChecks") {
        didSet { UserDefaults.standard.set(!automatic, forKey: "disableUpdateChecks") }
    }
    let version = Bundle.main.object(forInfoDictionaryKey: "StrokeSpanVersion") as? String ?? "0.0.0"
    var canNotify: () -> Bool = { true }
    private var pending: Release?

    func check(manual: Bool = false) {
        guard !busy, manual || automatic else { return }
        busy = true
        note = "새 버전 확인 중…"
        Task {
            do {
                let release = try await Release.latest()
                busy = false
                guard release.mac != nil else { throw URLError(.resourceUnavailable) }
                guard release.newer(than: version) else {
                    note = "새 버전이 없습니다."
                    if manual { alert(note, "현재 버전은 \(version)입니다.") }
                    return
                }
                note = "\(release.version) 사용 가능"
                guard manual || (automatic && UserDefaults.standard.string(forKey: "skippedRelease") != release.version) else { return }
                pending = release
                presentIfReady(manual: manual)
            } catch {
                busy = false
                note = "업데이트를 확인하지 못했습니다."
                if manual { alert(note, "네트워크와 다운로드 센터 상태를 확인한 후 다시 시도하세요.") }
            }
        }
    }

    func presentIfReady(manual: Bool = false) {
        guard let release = pending, manual || (automatic && canNotify()) else { return }
        pending = nil
        switch prompt(for: release).runModal() {
        case .alertFirstButtonReturn:
            busy = true
            note = "업데이트 다운로드 중…"
            Task {
                defer { busy = false }
                do {
                    let url = try await release.download()
                    note = "다운로드 완료"
                    NSWorkspace.shared.activateFileViewerSelecting([url])
                    alert("다운로드와 파일 확인을 마쳤습니다.", "공유를 마치고 StrokeSpan을 종료한 뒤 \(url.lastPathComponent)을 열어 응용 프로그램 폴더로 앱을 옮기세요.")
                } catch {
                    note = "다운로드 또는 파일 확인에 실패했습니다."
                    alert(note, "기존 앱은 변경되지 않았습니다. 설정에서 다시 시도하세요.")
                }
            }
        case .alertThirdButtonReturn:
            UserDefaults.standard.set(release.version, forKey: "skippedRelease")
        default: break
        }
    }

    func prompt(for release: Release) -> NSAlert {
        let dialog = NSAlert()
        dialog.messageText = "StrokeSpan \(release.version) 업데이트"
        dialog.informativeText = "현재 버전은 \(version)입니다. 새 버전을 다운로드하고 파일을 확인한 뒤 Finder에서 보여 드립니다. 실행 중인 앱은 그대로 유지됩니다."
        dialog.addButton(withTitle: "업데이트 다운로드")
        dialog.addButton(withTitle: "나중에").keyEquivalent = "\u{1b}"
        dialog.addButton(withTitle: "이 버전 건너뛰기")
        return dialog
    }

    private func alert(_ title: String, _ details: String) {
        let dialog = NSAlert()
        dialog.messageText = title
        dialog.informativeText = details
        dialog.runModal()
    }
}
