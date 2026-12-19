import SwiftUI

enum StudioTheme {
    static func canvas(_ dark: Bool) -> Color {
        dark ? Color(red: 17/255, green: 17/255, blue: 19/255) : Color(red: 247/255, green: 247/255, blue: 248/255)
    }
    static func rail(_ dark: Bool) -> Color {
        dark ? Color(red: 20/255, green: 20/255, blue: 23/255) : Color(red: 235/255, green: 235/255, blue: 239/255)
    }
    static func surface(_ dark: Bool) -> Color {
        dark ? Color(red: 24/255, green: 24/255, blue: 27/255) : .white
    }
    static func inset(_ dark: Bool) -> Color {
        dark ? Color(red: 31/255, green: 31/255, blue: 35/255) : Color(red: 242/255, green: 242/255, blue: 245/255)
    }
    static func line(_ dark: Bool) -> Color {
        dark ? Color(red: 39/255, green: 39/255, blue: 42/255) : Color(red: 220/255, green: 220/255, blue: 224/255)
    }
    static func ink(_ dark: Bool) -> Color {
        dark ? Color(red: 250/255, green: 250/255, blue: 250/255) : Color(red: 17/255, green: 17/255, blue: 20/255)
    }
    static func muted(_ dark: Bool) -> Color {
        dark ? Color(red: 161/255, green: 161/255, blue: 170/255) : Color(red: 98/255, green: 98/255, blue: 107/255)
    }
    static func accent(_ dark: Bool) -> Color {
        dark ? Color(red: 59/255, green: 130/255, blue: 246/255) : Color(red: 29/255, green: 78/255, blue: 216/255)
    }
}

private struct ActionStyle: ButtonStyle {
    @Environment(\.isEnabled) var enabled
    @Environment(\.colorScheme) var scheme
    func makeBody(configuration: Configuration) -> some View {
        configuration.label.font(.system(size: 14, weight: .semibold))
            .frame(maxWidth: .infinity).frame(height: 40)
            .foregroundStyle(.white)
            .background(StudioTheme.accent(scheme == .dark), in: RoundedRectangle(cornerRadius: 6))
            .opacity(!enabled ? 0.45 : configuration.isPressed ? 0.82 : 1)
    }
}

struct ConnectionView: View {
    @ObservedObject var host: Host
    @Environment(\.colorScheme) private var colorScheme
    @AppStorage("appLanguage") private var appLanguage = Locale.preferredLanguages.first?.hasPrefix("ko") == true ? "ko" : "en"
    @FocusState private var editing: Bool
    private func L(_ ko: String, _ en: String) -> String { appLanguage == "en" ? en : ko }
    @State private var tab = 0
    @State private var connectionTab = 0
    @State private var username = ""
    @State private var password = ""
    @State private var choosingScreen = false

    private var dark: Bool { colorScheme == .dark }
    private var accent: Color { StudioTheme.accent(dark) }
    private var surface: Color { StudioTheme.surface(dark) }

    var body: some View {
        HStack(spacing: 0) {
            sidebar.frame(width: 300)
            VStack(alignment: .leading, spacing: 20) {
                HStack {
                    Text(host.showingLogin ? L("로그인", "Sign in") : L("iPad 연결", "Connect iPad")).font(.system(size: 22, weight: .semibold))
                    Spacer()
                    if !host.showingLogin {
                        Circle().fill(host.format != nil ? Color.green : Color.secondary.opacity(0.6))
                        .frame(width: 8, height: 8)
                        Text(tab == 3 && !host.active && host.allowed ? "연결 전" : host.phase).foregroundStyle(.secondary)
                    }
                    Button { host.showingSettings = true } label: {
                        Image(systemName: "gearshape").font(.system(size: 17))
                    }.buttonStyle(.plain).padding(.leading, 10).help("설정 (⌘,)")
                        .accessibilityLabel("설정")
                }
                if host.showingLogin {
                    login
                } else {
                    HStack(spacing: 4) {
                        tabButton(0, "USB", "cable.connector")
                        tabButton(3, "Wi-Fi", "wifi")
                        tabButton(1, L("권한", "Permissions"), "checkmark.shield")
                        tabButton(2, L("진단", "Diagnostics"), "waveform.path.ecg")
                    }.padding(3).background(StudioTheme.inset(dark), in: RoundedRectangle(cornerRadius: 8))
                     .overlay(RoundedRectangle(cornerRadius: 8).stroke(StudioTheme.line(dark), lineWidth: 1))
                    if tab == 1 {
                        PermissionsView(host: host)
                        if host.allowed {
                            Button("연결 화면으로") { tab = connectionTab }.buttonStyle(ActionStyle())
                        }
                    } else if tab == 2 {
                        DiagnosticsView(host: host)
                    } else if tab == 3 && host.format == nil {
                        wireless
                    } else if host.active {
                        session
                    } else {
                        pairing
                    }
                }
                Spacer(minLength: 0)
                if host.active {
                    Button(host.stopping ? "중지 중…" : host.wireless ? "무선 공유 중지" : host.format == nil ? "연결 취소" : "공유 중지") {
                        host.stop()
                    }.buttonStyle(.borderedProminent).tint(.red).controlSize(.large)
                        .disabled(host.stopping).frame(maxWidth: .infinity)
                }
            }
            .padding(.horizontal, 28).padding(.top, 46).padding(.bottom, 26)
            .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
            .background(StudioTheme.canvas(dark))
        }
        .frame(width: 920, height: 596).ignoresSafeArea()
        .foregroundStyle(StudioTheme.ink(dark))
        .tint(accent)
        .sheet(isPresented: $host.showingSettings) { SettingsView(host: host) }
        .onChange(of: host.showingLogin) { visible in
            password = ""
            username = ""
            host.code = ""
            if !visible { tab = host.signedIn ? 3 : 0 }
        }
        .onChange(of: tab) { next in
            if next == 0 || next == 3 { connectionTab = next }
            host.code = ""
            if !host.active { host.message = nil }
            host.refresh()
        }
    }

    private func tabButton(_ index: Int, _ label: String, _ icon: String) -> some View {
        Button { tab = index } label: {
            Label(label, systemImage: icon)
                .font(.system(size: 14, weight: .medium))
                .frame(maxWidth: .infinity).frame(height: 38)
                .foregroundStyle(tab == index ? accent : Color.secondary)
                .background(tab == index ? Color.white.opacity(dark ? 0.13 : 1) : .clear,
                            in: RoundedRectangle(cornerRadius: 10))
                .contentShape(Rectangle())
        }.buttonStyle(.plain).accessibilityAddTraits(tab == index ? .isSelected : [])
            .disabled(host.active && ((index == 3 && !host.wireless) || (index == 0 && host.wireless)))
    }

    private static let artwork = Bundle.main.url(forResource: "Devices", withExtension: "png")
        .flatMap { NSImage(contentsOf: $0) }

    private var sidebar: some View {
        VStack(alignment: .leading, spacing: 0) {
            HStack(spacing: 10) {
                Image(nsImage: NSApp.applicationIconImage).resizable().frame(width: 49, height: 49)
                Text("StrokeSpan").font(.system(size: 21, weight: .bold)).fixedSize()
                Spacer(minLength: 0)
                if let artwork = Self.artwork {
                    Image(nsImage: artwork).resizable().scaledToFit().frame(width: 166, height: 100)
                        .accessibilityHidden(true)
                }
            }
            Spacer()
            Text("공유할 화면").font(.headline).padding(.bottom, 10)
            Button { choosingScreen = true } label: {
                HStack(spacing: 15) {
                    Image(systemName: "display").font(.system(size: 23)).foregroundStyle(accent)
                    VStack(alignment: .leading, spacing: 4) {
                        Text(host.screen?.name ?? "디스플레이 선택")
                            .font(.system(size: 15, weight: .semibold)).lineLimit(1).truncationMode(.middle)
                        Text(host.screen?.size ?? "연결된 화면을 확인하세요.").foregroundStyle(.secondary)
                    }
                    Spacer()
                    Image(systemName: "chevron.up.chevron.down").foregroundStyle(.secondary)
                }.padding(.horizontal, 17).frame(maxWidth: .infinity).frame(height: 74)
                    .background(surface, in: RoundedRectangle(cornerRadius: 13))
                    .contentShape(Rectangle())
            }.buttonStyle(.plain).disabled(host.active)
            .popover(isPresented: $choosingScreen) {
                VStack(alignment: .leading, spacing: 8) {
                    ForEach(host.screens) { screen in
                        Button {
                            host.prefs.screenKey = screen.key
                            choosingScreen = false
                        } label: {
                            HStack {
                                Image(systemName: screen.id == host.screen?.id ? "checkmark.circle.fill" : "circle")
                                    .foregroundStyle(accent)
                                Text(screen.name).fontWeight(.medium)
                                Spacer()
                                Text(screen.size).foregroundStyle(.secondary)
                            }.padding(10).contentShape(Rectangle())
                        }.buttonStyle(.plain)
                    }
                    Button("디스플레이 다시 확인") { host.refresh() }.padding(8)
                }.padding(10).frame(minWidth: 340)
            }
            Spacer()
            Text("전송 화질").font(.headline).padding(.bottom, 10)
            LazyVGrid(columns: [GridItem(.flexible(), spacing: 10), GridItem(.flexible())], spacing: 10) {
                ForEach(Preset.allCases, id: \.self) { preset in
                    let selected = host.prefs.preset == preset
                    Button { host.prefs.preset = preset } label: {
                        HStack {
                            VStack(alignment: .leading, spacing: 3) {
                                Text(preset.rawValue).font(.system(size: 15, weight: .semibold))
                                Text(String(preset.edge) + " px").foregroundStyle(.secondary)
                            }
                            Spacer()
                            if selected { Image(systemName: "checkmark.circle.fill").foregroundStyle(accent) }
                        }.padding(.horizontal, 15).frame(height: 64)
                            .background(selected ? accent.opacity(0.10) : surface,
                                        in: RoundedRectangle(cornerRadius: 12))
                            .overlay(RoundedRectangle(cornerRadius: 12).stroke(selected ? accent : Color.clear, lineWidth: 1.5))
                            .contentShape(Rectangle())
                    }.buttonStyle(.plain).accessibilityAddTraits(selected ? .isSelected : [])
                }
            }.disabled(host.active)
            Spacer()
            Text("최대 프레임 속도").font(.headline).padding(.bottom, 10)
            Picker("최대 프레임 속도", selection: $host.prefs.fps) {
                ForEach(Preferences.rates, id: \.self) { rate in Text("\(rate) FPS").tag(rate) }
            }.pickerStyle(.segmented).labelsHidden().controlSize(.large).disabled(host.active)
        }
        .padding(.horizontal, 22).padding(.bottom, 26).padding(.top, 26)
        .frame(maxHeight: .infinity)
        .background(StudioTheme.rail(dark))
        .overlay(alignment: .trailing) { Rectangle().fill(StudioTheme.line(dark)).frame(width: 1) }
    }

    private var login: some View {
        VStack(alignment: .leading, spacing: 18) {
            Text("iPad와 같은 StrokeSpan 계정으로 로그인하면 Wi-Fi로 이 Mac을 연결할 수 있습니다.")
                .font(.system(size: 15)).foregroundStyle(.secondary)
                .fixedSize(horizontal: false, vertical: true)
            VStack(alignment: .leading, spacing: 8) {
                Text("계정").font(.headline)
                TextField("이메일 또는 아이디", text: $username).textContentType(.username)
            }
            VStack(alignment: .leading, spacing: 8) {
                Text("비밀번호").font(.headline)
                SecureField("비밀번호 입력", text: $password).textContentType(.password)
                    .onSubmit { submitLogin() }
            }
            if let error = host.loginError {
                Text(error).foregroundStyle(.orange).fixedSize(horizontal: false, vertical: true)
            }
            Button(host.authenticating ? "로그인 중…" : "로그인") { submitLogin() }
                .buttonStyle(ActionStyle()).disabled(username.isEmpty || password.isEmpty)
            HStack {
                Link("회원가입", destination: URL(string: "https://strokespan.pyochang.online/signup")!)
                Spacer()
                Button("로그인 없이 계속") { host.skipLogin() }.buttonStyle(.link)
            }
            Divider()
            Label("USB와 수동 Wi-Fi는 계정 없이 사용할 수 있습니다.", systemImage: "cable.connector")
                .foregroundStyle(.secondary)
        }.controlSize(.large).disabled(host.authenticating)
    }

    private func submitLogin() {
        host.login(account: username, password: password)
        password = ""
    }

    @ViewBuilder private var wireless: some View {
        if host.active && host.accountMode {
            if let code = host.approval {
                Text("iPad에서 같은 계정으로 로그인한 뒤 이 승인 코드를 입력하세요.")
                    .fixedSize(horizontal: false, vertical: true)
                Text(code).font(.system(size: 38, weight: .semibold, design: .monospaced)).tracking(7)
                    .foregroundStyle(accent).frame(maxWidth: .infinity).padding(.vertical, 15)
                    .background(accent.opacity(0.09), in: RoundedRectangle(cornerRadius: 14))
            } else if host.accountPhase == "waiting" {
                Label("iPad에서 StrokeSpan Mac을 선택하세요.", systemImage: "ipad")
            } else {
                ProgressView(host.accountPhase == "retry" ? "로그인 센터에 다시 연결 중…" : "계정 연결 준비 중…")
            }
        } else if host.active {
            if host.linkReady {
                Text("iPad의 Manual LAN pairing link에 링크 전체를 붙여넣으세요. 같은 Apple 계정이면 공통 클립보드를 사용할 수 있습니다.")
                    .fixedSize(horizontal: false, vertical: true)
                Button(host.copied ? "링크 복사됨 · 다시 복사" : "연결 링크 복사") { host.copyLink() }
                    .buttonStyle(ActionStyle())
                Text("링크를 가진 기기가 이 화면에 접근할 수 있습니다. 무선 공유를 중지하면 링크가 만료됩니다.")
                    .foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
            } else {
                ProgressView("무선 연결 준비 중…")
            }
        } else {
            Picker("무선 연결 방법", selection: $host.accountMode) {
                Text("계정 연결").tag(true)
                Text("수동 링크").tag(false)
            }.pickerStyle(.segmented).controlSize(.large).labelsHidden()
            Text(host.accountMode
                 ? "같은 네트워크에서 공유를 시작하면 iPad의 기기 목록에 StrokeSpan Mac으로 표시됩니다."
                 : "Mac과 iPad를 같은 네트워크에 연결하세요. 계정 없이 이 Mac에서 만든 링크로 연결합니다.")
                .fixedSize(horizontal: false, vertical: true)
            HStack {
                Picker("Mac 주소", selection: $host.lanIP) {
                    if host.addresses.isEmpty { Text("연결 없음").tag(UInt32(0)) }
                    ForEach(host.addresses, id: \.self) { item in
                        Text(item.text + " · " + item.interface).tag(item.ip)
                    }
                }
                Button { host.refresh() } label: { Image(systemName: "arrow.clockwise") }.help("주소 다시 확인")
            }
            HStack { Text("포트"); TextField("45902", text: $host.port).frame(width: 85) }
            if !host.allowed {
                Button("공유 권한 확인") { tab = 1 }.buttonStyle(.link)
            } else if let warning = host.message {
                Text(warning).foregroundStyle(.orange)
            } else if host.screen == nil {
                Text("공유할 화면을 선택하세요.").foregroundStyle(.secondary)
            }
            if host.accountMode && !host.signedIn {
                Button("계정 로그인") { host.showingLogin = true }.buttonStyle(ActionStyle())
            } else {
                Button(host.accountMode ? "Wi-Fi 공유 시작" : "무선 연결 링크 만들기") { host.startLAN() }
                    .buttonStyle(ActionStyle()).disabled(host.lanIP == 0 || !host.allowed || host.screen == nil)
            }
        }
    }

    @ViewBuilder private var pairing: some View {
        HStack(spacing: 12) {
            Image(systemName: "ipad").font(.system(size: 24)).foregroundStyle(accent)
                .frame(width: 44, height: 44).background(accent.opacity(0.1), in: RoundedRectangle(cornerRadius: 13))
            if host.devices.count > 1 {
                Picker("기기", selection: $host.selected) {
                    Text("기기 선택").tag(UInt64?.none)
                    ForEach(host.devices) { item in
                        Text("USB 기기 · ••\(item.suffix)").tag(Optional(item.id))
                    }
                }.labelsHidden().accessibilityLabel("USB 기기")
            } else {
                VStack(alignment: .leading, spacing: 3) {
                    Text(host.device == nil ? "iPad를 연결하세요" : "USB 기기 감지됨")
                        .font(.system(size: 16, weight: .semibold))
                    Text(host.device.map { "USB · ••" + $0.suffix } ?? "데이터 전송이 가능한 케이블을 사용하세요.")
                        .foregroundStyle(.secondary)
                }
            }
            Spacer()
            Button { host.scan() } label: { Image(systemName: "arrow.clockwise") }
                .buttonStyle(.plain).disabled(host.scanning).help("USB 다시 검색").accessibilityLabel("USB 다시 검색")
        }
        if !host.allowed {
            Button { tab = 1 } label: {
                HStack {
                    Label(host.screenAllowed ? "손쉬운 사용 권한 필요" : "화면 기록 권한 필요", systemImage: "lock")
                    Spacer()
                    Text("설정 열기").fontWeight(.semibold)
                    Image(systemName: "chevron.right")
                }.padding(12).foregroundStyle(accent)
                    .background(accent.opacity(0.09), in: RoundedRectangle(cornerRadius: 12))
            }.buttonStyle(.plain)
        }
        if let warning = host.message ?? host.scanError.map(Host.explain) {
            Text(warning).foregroundStyle(.orange).fixedSize(horizontal: false, vertical: true)
        }
        if host.device == nil {
            VStack(alignment: .leading, spacing: 16) {
                tip("1", "iPad 잠금을 해제하고 이 Mac을 신뢰하세요.")
                tip("2", "iPad에서 StrokeSpan을 열고 Listen over USB를 누르세요.")
                tip("3", "기기가 표시되면 iPad의 6자리 코드를 입력하세요.")
            }.padding(.top, 6)
        } else {
            Text(host.screen == nil ? "왼쪽에서 공유할 화면을 선택하세요." :
                    "iPad에서 Listen over USB를 누른 뒤\n표시된 6자리 코드를 이 Mac에 입력하세요.")
                .foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
            VStack(spacing: 10) {
                HStack {
                    Text("연결 코드").fontWeight(.medium)
                    Spacer()
                    Button("저장된 연결 사용") { host.start(resume: true) }
                        .buttonStyle(.link).disabled(!host.ready)
                }
                codeField
            }
            Button { host.start(resume: false) } label: {
                Text("USB 연결").frame(maxWidth: .infinity).overlay(alignment: .trailing) {
                    Image(systemName: "arrow.right").padding(.trailing, 16)
                }
            }.buttonStyle(ActionStyle()).disabled(!host.ready || host.code.count != 6)
        }
    }

    private var codeField: some View {
        ZStack {
            HStack(spacing: 9) {
                ForEach(0..<6, id: \.self) { i in
                    let digits = Array(host.code)
                    Text(i < digits.count ? String(digits[i]) : "–")
                        .font(.system(size: 22, weight: .medium, design: .rounded))
                        .opacity(i < digits.count ? 1 : 0.25)
                        .frame(maxWidth: .infinity).frame(height: 49)
                        .background(.secondary.opacity(0.035), in: RoundedRectangle(cornerRadius: 12))
                        .overlay(RoundedRectangle(cornerRadius: 12).stroke(
                            editing && i == min(5, digits.count) ? accent : Color.secondary.opacity(0.22)))
                }
            }.accessibilityHidden(true)
            TextField("", text: Binding(get: { host.code }, set: {
                host.code = String($0.filter { $0.isASCII && $0.isNumber }.prefix(6))
                host.message = nil
            })).accessibilityLabel("연결 코드 6자리").textFieldStyle(.plain).focused($editing).opacity(0.02)
                .font(.system(size: 32)).onSubmit { host.start(resume: false) }
        }.contentShape(Rectangle()).onTapGesture { editing = true }
    }

    private func tip(_ index: String, _ title: String) -> some View {
        HStack(alignment: .firstTextBaseline, spacing: 12) {
            Text(index).fontWeight(.semibold).foregroundStyle(accent)
                .frame(width: 24, height: 24).background(accent.opacity(0.1), in: Circle())
            Text(title).fixedSize(horizontal: false, vertical: true)
        }
    }

    private var session: some View {
        VStack(alignment: .leading, spacing: 16) {
            HStack {
                if host.format == nil { ProgressView().controlSize(.small) }
                Text(host.phase).font(.title2.bold())
                Spacer()
                if let start = host.started { Text(start, style: .timer).monospacedDigit() }
            }
            Divider()
            LabeledContent("공유 화면", value: host.screen?.name ?? "–")
            LabeledContent("전송 형식", value: host.format ?? "첫 화면 대기 중")
            LabeledContent("화질", value: host.prefs.preset.summary)
            LabeledContent("iPad에서 Mac 조작", value: host.prefs.input ? "허용" : "보기 전용")
            Text("공유를 중지하면 화면과 화질을 변경할 수 있습니다.").foregroundStyle(.secondary)
        }
    }
}
