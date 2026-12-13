import Foundation

@main
struct UpdateChecks {
    static func main() {
        func newer(_ version: String, _ build: Int? = nil) -> Bool {
            UpdatePolicy.isNewer(version, build, than: "0.3.0", build: 14)
        }
        precondition(!newer("v0.2.99", 100))
        precondition(!newer("v0.3.0-beta.11"))
        precondition(!newer("0.3.0", 14))
        precondition(newer("0.3.0", 15))
        precondition(newer("0.10.0", 1))
        precondition(!newer("garbage", 99))
        precondition(UpdatePolicy.label(in: "beta · iPad 0.3.0 (14) · USB V2")?.1 == 14)
        precondition(UpdatePolicy.label(in: "beta.9") == nil)
    }
}
