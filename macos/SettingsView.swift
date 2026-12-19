import SwiftUI

struct PermissionsView: View {
    @ObservedObject var host: Host

    var body: some View {
        VStack(alignment: .leading, spacing: 16) {
            permission("화면 기록", "선택한 화면을 iPad로 전송합니다.", host.screenAllowed, screen: true)
            Divider()
            permission("손쉬운 사용", "iPad에서 Mac을 조작할 때만 필요합니다.", host.inputAllowed, screen: false)
            Toggle("iPad에서 Mac 조작 허용", isOn: $host.prefs.input).disabled(host.active)
            Text("화면 기록을 허용한 뒤에는 ⌘Q로 앱을 완전히 종료하고 다시 여세요. 여러 StrokeSpan이 표시되면 현재 설치한 앱의 권한을 켜 주세요.")
                .font(.callout).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
            Button("권한 다시 확인") { host.refresh() }
        }
    }

    private func permission(_ title: String, _ description: String, _ granted: Bool, screen: Bool) -> some View {
        HStack {
            VStack(alignment: .leading, spacing: 5) {
                Text(title).font(.headline)
                Text(description).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
            }
            Spacer()
            if granted {
                Label("허용됨", systemImage: "checkmark.circle.fill").foregroundStyle(.green)
            } else {
                Button("허용하기") {
                    let approved: Bool
                    if screen {
                        approved = CGRequestScreenCaptureAccess()
                    } else {
                        let options = [kAXTrustedCheckOptionPrompt.takeUnretainedValue() as String: true] as CFDictionary
                        approved = AXIsProcessTrustedWithOptions(options) || CGPreflightPostEventAccess()
                    }
                    if !approved {
                        let pane = screen ? "ScreenCapture" : "Accessibility"
                        if let url = URL(string: "x-apple.systempreferences:com.apple.preference.security?Privacy_" + pane) {
                            NSWorkspace.shared.open(url)
                        }
                    }
                    host.refresh()
                }
            }
        }
    }
}

struct DiagnosticsView: View {
    @ObservedObject var host: Host
    var body: some View {
        VStack(alignment: .leading, spacing: 13) {
            LabeledContent(host.wireless ? "Wi-Fi" : "USB", value: host.phase)
            LabeledContent("감지된 기기", value: "\(host.devices.count)대")
            LabeledContent("화면 기록", value: host.screenAllowed ? "허용됨" : "권한 필요")
            LabeledContent("Mac 조작", value: !host.prefs.input ? "보기 전용" : host.inputAllowed ? "허용됨" : "권한 필요")
            LabeledContent("선택한 화면", value: host.screen?.name ?? "선택 필요")
            LabeledContent("영상 형식", value: host.format ?? "대기 중")
            if let problem = host.message ?? host.scanError.map(Host.explain) {
                Text(problem).foregroundStyle(.orange)
            }
            Button("다시 확인") { host.refresh(); host.scan() }
        }
    }
}

private struct UpdateSettings: View {
    @ObservedObject var updates: Updates
    var body: some View {
        Section("업데이트 · " + updates.version) {
            Toggle("앱을 열 때와 매일 새 버전 확인", isOn: $updates.automatic)
            HStack {
                Button("업데이트 확인") { updates.check(manual: true) }.disabled(updates.busy)
                if updates.busy { ProgressView().controlSize(.small) }
                Spacer()
                Text(updates.note).foregroundStyle(.secondary)
            }
        }
    }
}

struct SettingsView: View {
    @ObservedObject var host: Host
    @Environment(\.dismiss) private var dismiss
    @AppStorage("appLanguage") private var appLanguage = Locale.preferredLanguages.first?.hasPrefix("ko") == true ? "ko" : "en"
    @State private var confirmLogout = false

    var body: some View {
        VStack(spacing: 0) {
            HStack {
                Text("StrokeSpan 설정").font(.title2.bold())
                Spacer()
                Button("완료") { dismiss() }.keyboardShortcut(.defaultAction)
            }.padding(22)
            Form {
                Section("StrokeSpan 계정") {
                    HStack {
                        Text(host.signedIn ? "계정 Wi-Fi 사용 가능" : "로그인하지 않음")
                        Spacer()
                        Button(host.signedIn ? "로그아웃…" : "로그인") {
                            if host.signedIn { confirmLogout = true }
                            else { host.showingLogin = true; dismiss() }
                        }.disabled(host.active || host.authenticating)
                    }
                    .confirmationDialog("이 Mac에서 로그아웃할까요?", isPresented: $confirmLogout) {
                        Button("로그아웃", role: .destructive) { host.signOut(); dismiss() }
                        Button("취소", role: .cancel) {}
                    } message: {
                        Text("이 앱의 Wi-Fi 등록 정보를 지웁니다. USB 페어링과 센터의 기기 목록은 유지됩니다.")
                    }
                }
                Section("화면 전송") {
                    Picker("공유할 화면", selection: $host.prefs.screenKey) {
                        if host.screen == nil { Text("선택 필요").tag(host.prefs.screenKey) }
                        ForEach(host.screens) { screen in
                            Text(screen.name + " · " + screen.size).tag(screen.key)
                        }
                    }
                    Picker("화질", selection: $host.prefs.preset) {
                        ForEach(Preset.allCases, id: \.self) { preset in
                            Text(preset.summary).tag(preset)
                        }
                    }
                    Picker("최대 프레임 속도", selection: $host.prefs.fps) {
                        ForEach(Preferences.rates, id: \.self) { rate in Text("\(rate) FPS").tag(rate) }
                    }.pickerStyle(.segmented)
                    Toggle("하드웨어 영상 인코딩", isOn: $host.prefs.hardware)
                    Text(host.prefs.hardware
                         ? "H.264 또는 HEVC를 사용하고, 지원되지 않으면 JPEG로 전환합니다."
                         : "JPEG 품질 \(host.prefs.preset.jpeg)로 전송합니다. 화면이 깨질 때 비교해 보세요.")
                        .font(.callout).foregroundStyle(.secondary)
                }.disabled(host.active)
                Section("입력과 앱 동작") {
                    Toggle("iPad에서 Mac 조작 허용", isOn: $host.prefs.input).disabled(host.active)
                    if host.prefs.input && !host.inputAllowed {
                        Text("연결 창의 권한 탭에서 손쉬운 사용을 허용하세요.").foregroundStyle(.orange)
                    }
                    Toggle("창을 닫아도 메뉴 막대에서 공유 유지", isOn: $host.prefs.stayOpen)
                    Text("⌘Q로 종료하면 연결과 화면 전송이 모두 중지됩니다.")
                        .font(.callout).foregroundStyle(.secondary)
                }
                Section("언어 / Language") {
                    Picker("언어 / Language", selection: $appLanguage) {
                        Text("한국어").tag("ko")
                        Text("English").tag("en")
                    }.pickerStyle(.segmented)
                }
                UpdateSettings(updates: host.updates)
                HStack {
                    Button("기본값 복원") {
                        host.prefs = Preferences(screenKey: host.prefs.screenKey)
                    }.disabled(host.active)
                    Spacer()
                    Text(host.active ? "공유 중에는 전송 설정이 잠깁니다." : "변경 사항은 자동 저장됩니다.")
                        .font(.callout).foregroundStyle(.secondary)
                }
            }.formStyle(.grouped)
        }.frame(width: 560, height: 655)
    }
}
