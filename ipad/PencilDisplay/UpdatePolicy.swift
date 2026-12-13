import Foundation

enum UpdatePolicy {
    // Older centers carry only the verified IPA label in the release title.
    static func label(in notes: String) -> (String, Int)? {
        guard let range = notes.range(of: "iPad ") else { return nil }
        let fields = notes[range.upperBound...].split(separator: " ", maxSplits: 2)
        guard fields.count >= 2, fields[1].first == "(", fields[1].last == ")",
              let number = Int(fields[1].dropFirst().dropLast()), number > 0 else { return nil }
        return (String(fields[0]), number)
    }

    static func isNewer(_ remote: String, _ remoteBuild: Int?, than current: String, build: Int) -> Bool {
        func components(_ version: String) -> [Int]? {
            let parts = version.dropFirst(version.hasPrefix("v") ? 1 : 0).split(separator: ".", omittingEmptySubsequences: false)
            guard parts.count == 3 else { return nil }
            let values = parts.compactMap { Int($0) }
            return values.count == 3 && values.allSatisfy { $0 >= 0 } ? values : nil
        }
        guard let next = components(remote), let installed = components(current) else { return false }
        if installed == next { return (remoteBuild ?? 0) > build }
        return installed.lexicographicallyPrecedes(next)
    }
}
