import AppKit
import Combine

enum Preset: String, Codable, CaseIterable {
    case fast = "빠름", balanced = "보통", sharp = "좋음", ultra = "고화질"
    var edge: UInt16 {
        switch self { case .fast: 1280; case .balanced: 1600; case .sharp: 1920; case .ultra: 2560 }
    }
    var jpeg: UInt8 {
        switch self { case .fast: 65; case .balanced: 78; case .sharp: 86; case .ultra: 92 }
    }
    var summary: String { "\(rawValue) · \(edge) px" }
}

// GUI preferences never include USB serials, codes or credentials.
struct Preferences: Codable {
    var screenKey = ""
    var preset = Preset.balanced
    var fps: UInt32 = 60
    var hardware = true
    var input = false
    var stayOpen = true

    static let key = "mac.usb.settings.v1"
    static let rates: [UInt32] = [24, 30, 45, 60]

    static func load(_ defaults: UserDefaults = .standard) -> Preferences {
        guard let data = defaults.data(forKey: key),
              let prefs = try? JSONDecoder().decode(Self.self, from: data),
              rates.contains(prefs.fps) else { return Self() }
        return prefs
    }

    func save(_ defaults: UserDefaults = .standard) {
        defaults.set(try? JSONEncoder().encode(self), forKey: Self.key)
    }
}

struct Screen: Identifiable, Equatable {
    let id: CGDirectDisplayID
    let key: String
    let name: String
    let bounds: CGRect

    var size: String { "\(Int(bounds.width)) × \(Int(bounds.height))" }

    @MainActor static func all() -> [Screen] {
        NSScreen.screens.compactMap { screen in
            guard let id = screen.deviceDescription[NSDeviceDescriptionKey("NSScreenNumber")] as? UInt32,
                  let uuid = CGDisplayCreateUUIDFromDisplayID(id)?.takeRetainedValue() else { return nil }
            let key = CFUUIDCreateString(nil, uuid) as String
            return Screen(id: id, key: key, name: screen.localizedName, bounds: CGDisplayBounds(id))
        }
    }
}

struct Device: Identifiable, Decodable, Equatable, Sendable {
    let id: UInt64
    let suffix: String
}

struct Scan: Decodable, Sendable {
    var devices: [Device]?
    var error: String?
}

struct LANAddress: Hashable {
    let interface: String
    let ip: UInt32
    var text: String { [24, 16, 8, 0].map { String((ip >> $0) & 255) }.joined(separator: ".") }

    static func list() -> [Self] {
        var head: UnsafeMutablePointer<ifaddrs>?
        guard getifaddrs(&head) == 0 else { return [] }
        defer { freeifaddrs(head) }
        var items: [Self] = []
        var next = head
        while let item = next?.pointee {
            next = item.ifa_next
            guard item.ifa_flags & UInt32(IFF_UP) != 0,
                  let addr = item.ifa_addr, Int32(addr.pointee.sa_family) == AF_INET else { continue }
            let ip = addr.withMemoryRebound(to: sockaddr_in.self, capacity: 1) {
                UInt32(bigEndian: $0.pointee.sin_addr.s_addr)
            }
            guard ip >> 24 == 10 || ip >> 20 == 0xac1 || ip >> 16 == 0xc0a8 || ip >> 16 == 0xa9fe else { continue }
            items.append(Self(interface: String(cString: item.ifa_name), ip: ip))
        }
        return items.sorted { $0.interface < $1.interface }
    }
}

struct SessionStatus: Decodable {
    let approval: String?
    let accountPhase: String?
    let lanReady: Bool
    let active: Bool
    let format: String?
    let error: String?
}

func decode<T: Decodable>(_ pointer: UnsafeMutablePointer<CChar>?) -> T? {
    guard let pointer else { return nil }
    defer { ss_free_string(pointer) }
    return try? JSONDecoder().decode(T.self, from: Data(bytes: pointer, count: strlen(pointer)))
}

@MainActor final class Host: ObservableObject {
    @Published var prefs = Preferences.load() { didSet { prefs.save() } }
    let updates = Updates()
    @Published var signedIn = ss_account_ready()
    @Published var showingLogin = !ss_account_ready() && !UserDefaults.standard.bool(forKey: "localOnly")
    @Published var authenticating = false
    @Published var loginError: String?
    @Published var approval: String?
    @Published var accountPhase: String?
    @Published var accountMode = ss_account_ready()

    func login(account: String, password: String) {
        guard !authenticating, !active, !signedIn, !account.isEmpty, !password.isEmpty,
              !account.utf8.contains(0), !password.utf8.contains(0) else { return }
        authenticating = true
        loginError = nil
        Task {
            let result = await Task.detached(priority: .userInitiated) {
                ss_login(account, password)
            }.value
            authenticating = false
            switch result {
            case 0:
                signedIn = true
                accountMode = true
                UserDefaults.standard.set(false, forKey: "localOnly")
                showingLogin = false
            case 1: loginError = "계정과 비밀번호를 확인하세요."
            case 3: loginError = "로그인 시도가 많습니다. 잠시 후 다시 시도하세요."
            case 4: loginError = "로그인 정보를 안전하게 저장하지 못했습니다. Mac 키체인 접근을 확인하세요."
            default: loginError = "로그인 센터에 연결할 수 없습니다. 네트워크를 확인하세요."
            }
        }
    }

    func skipLogin() {
        guard !authenticating else { return }
        UserDefaults.standard.set(true, forKey: "localOnly")
        loginError = nil
        accountMode = false
        showingLogin = false
    }

    func signOut() {
        guard !active, !authenticating else { return }
        authenticating = true
        Task {
            let success = await Task.detached { ss_sign_out() }.value
            authenticating = false
            if success {
                signedIn = false
                accountMode = false
                message = nil
                UserDefaults.standard.set(false, forKey: "localOnly")
                showingLogin = true
            } else {
                message = "이 Mac의 계정 연결을 해제하지 못했습니다."
            }
        }
    }
    @Published var addresses: [LANAddress] = []
    @Published var lanIP: UInt32 = 0
    @Published var port = "45902"
    @Published var wireless = false
    @Published var linkReady = false
    @Published var copied = false
    private var clipboardChange: Int?
    @Published var showingSettings = false
    @Published var screens: [Screen] = []
    @Published var devices: [Device] = []
    @Published var selected: UInt64? { didSet { if oldValue != selected { code = "" } } }
    @Published var code = ""
    @Published var screenAllowed = false
    @Published var inputAllowed = false
    @Published var scanning = false
    @Published var scanError: String?
    @Published var message: String?
    @Published var active = false
    @Published var stopping = false
    @Published var format: String?
    @Published var started: Date?
    private var initialScreen: Screen?
    private var lastScan = Date.distantPast
    private var stoppedReason: String?
    var onStopped: (() -> Void)?

    var screen: Screen? { screens.first { $0.key == prefs.screenKey } }
    var device: Device? { devices.first { $0.id == selected } }
    var allowed: Bool { screenAllowed && (!prefs.input || inputAllowed) }
    var ready: Bool { device != nil && screen != nil && allowed && !active }
    var phase: String {
        if stopping { return "중지 중" }
        if active {
            if format != nil { return "공유 중" }
            if approval != nil { return "승인 대기" }
            if accountPhase == "retry" { return "다시 연결 중" }
            return linkReady || accountPhase == "waiting" ? "iPad 대기 중" : "연결 중"
        }
        if !allowed { return "권한 필요" }
        return device == nil ? "기기 대기" : "연결 전"
    }

    func refresh() {
        let choices = LANAddress.list()
        if addresses != choices {
            addresses = choices
            if !choices.contains(where: { $0.ip == lanIP }) {
                if active && wireless { stop(reason: "네트워크가 변경되어 무선 공유를 중지했습니다.") }
                lanIP = choices.first?.ip ?? 0
            }
        }
        let current = Screen.all()
        if screens != current { screens = current }
        if prefs.screenKey.isEmpty, current.count == 1 { prefs.screenKey = current[0].key }
        let capture = CGPreflightScreenCaptureAccess()
        let input = AXIsProcessTrusted() || CGPreflightPostEventAccess()
        if capture != screenAllowed { screenAllowed = capture }
        if input != inputAllowed { inputAllowed = input }
        if active && (initialScreen != screen || !allowed) {
            stop(reason: "화면 구성 또는 권한이 변경돼 공유를 중지했습니다.")
        }
    }

    func scan() {
        guard !active, !scanning else { return }
        lastScan = Date()
        scanning = true
        Task {
            let result = await Task.detached(priority: .utility) {
                decode(ss_usb_probe()) as Scan?
            }.value
            scanning = false
            guard !active else { return }
            scanError = result == nil ? "probe" : result?.error
            let list = result?.devices ?? []
            if devices != list {
                devices = list
                if device == nil { selected = list.count == 1 ? list[0].id : nil }
            }
        }
    }

    func startLAN() {
        refresh()
        guard !active, !authenticating, !showingLogin, (!accountMode || signedIn), allowed, let screen, lanIP != 0, let number = UInt16(port), number > 0 else {
            message = "네트워크와 포트 번호를 확인하세요."
            return
        }
        start(screen: screen, device: 0, code: -1, address: lanIP, port: number)
    }

    func copyLink() {
        guard linkReady, !stopping, let link: String = decode(ss_lan_link()) else { return }
        let board = NSPasteboard.general
        board.clearContents()
        copied = board.setString(link, forType: .string)
        clipboardChange = copied ? board.changeCount : nil
    }

    private func clearLink() {
        if let clipboardChange, clipboardChange == NSPasteboard.general.changeCount { NSPasteboard.general.clearContents() }
        clipboardChange = nil
        copied = false
        linkReady = false
    }

    func start(resume: Bool) {
        refresh()
        guard ready, !authenticating, !showingLogin, let screen, let device else { return }
        let number: Int32
        if resume {
            number = -1
        } else {
            guard code.utf8.count == 6, code.utf8.allSatisfy({ (48...57).contains($0) }),
                  let value = Int32(code) else { return }
            number = value
        }
        start(screen: screen, device: device.id, code: number, address: 0, port: 0)
    }

    private func start(screen: Screen, device: UInt64, code number: Int32, address: UInt32, port: UInt16) {
        let options = SSOptions(device: device, display: screen.id, code: number,
                                fps: prefs.fps, edge: prefs.preset.edge, quality: prefs.preset.jpeg,
                                input: prefs.input, hardware: prefs.hardware, account: port != 0 && accountMode)
        code = ""
        message = nil
        stoppedReason = nil
        guard ss_host_start(options, address, port) else {
            message = "연결을 시작할 수 없습니다. 잠시 후 다시 시도하세요."
            return
        }
        wireless = port != 0
        initialScreen = screen
        active = true
    }

    func stop(reason: String? = nil) {
        guard active, !stopping else { return }
        stopping = true
        stoppedReason = reason
        ss_host_stop()
    }

    func tick() {
        if !active {
            if Date().timeIntervalSince(lastScan) >= 3 { refresh(); scan() }
            return
        }
        if Date().timeIntervalSince(lastScan) >= 3 {
            lastScan = Date()
            refresh()
        }
        guard let state: SessionStatus = decode(ss_host_status()) else { return }
        if state.active {
            if approval != state.approval { approval = state.approval }
            if accountPhase != state.accountPhase { accountPhase = state.accountPhase }
            if state.lanReady != linkReady { linkReady = state.lanReady }
            if format != state.format {
                format = state.format
                started = format == nil ? nil : Date()
            }
        } else {
            message = stoppedReason ?? state.error.map(Self.explain) ?? (stopping ? nil : "iPad 연결이 종료되었습니다.")
            approval = nil
            accountPhase = nil
            if wireless && accountMode { signedIn = ss_account_ready() }
            clearLink()
            wireless = false
            active = false
            stopping = false
            started = nil
            format = nil
            initialScreen = nil
            onStopped?()
            scan()
        }
    }

    static func explain(_ key: String) -> String {
        switch key {
        case "account": "계정 연결에 실패했습니다. 네트워크와 포트를 확인하고 필요하면 다시 로그인하세요."
        case "reauth": "Mac 등록이 만료되었습니다. 설정에서 로그아웃한 뒤 다시 로그인하세요."
        case "bind": "무선 연결을 열 수 없습니다. 이 Mac의 네트워크 주소와 포트 사용 여부를 확인하세요."
        case "service": "Mac의 USB 기기 서비스를 사용할 수 없습니다. 케이블을 다시 연결하세요."
        case "probe": "USB 기기를 확인할 수 없습니다. iPad 잠금을 풀고 다시 검색하세요."
        case "device": "기기가 분리됐습니다. 데이터 케이블을 확인하세요."
        case "screen": "화면 기록 권한을 허용한 후 다시 실행하세요."
        case "input": "손쉬운 사용 권한을 허용하거나 Mac 조작을 끄세요."
        case "display": "선택한 화면이 변경되었습니다. 공유할 화면을 다시 선택하세요."
        case "invalid": "코드가 일치하지 않습니다. iPad의 여섯 자리를 확인하세요."
        case "expired", "locked": "iPad에서 새 코드를 발급한 뒤 다시 입력하세요."
        case "unknown": "저장된 연결을 사용할 수 없습니다. iPad의 새 코드로 연결하세요."
        case "storage": "Mac 키체인과 페어링 저장소의 접근 권한을 확인하세요."
        case "peerStorage": "iPad 잠금을 풀고 페어링을 다시 시도하세요."
        case "protocol": "USB 인증에 실패했습니다. 두 앱의 버전을 확인하세요."
        case "listen": "iPad에서 이 Mac을 신뢰하고 Listen over USB를 실행하세요."
        case "capture": "첫 화면을 보내지 못했습니다. 권한과 USB 연결을 확인하세요."
        case "disconnected": "전송이 중단됐습니다. 케이블과 iPad 앱을 확인하세요."
        default: "호스트를 시작하지 못했습니다. 앱을 다시 실행하세요."
        }
    }
}
