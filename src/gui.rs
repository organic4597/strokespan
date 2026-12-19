use std::path::PathBuf;
use std::sync::{Arc, mpsc};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result};
use eframe::egui::{self, Color32, RichText, Stroke, vec2};
use pencil_display::desktop::{self, Monitor};
use pencil_display::host_runtime::{
    AppliedSettings, ConnectionPolicy, DEFAULT_HEARTBEAT_INTERVAL, HostSnapshot, RunningHost,
    build_http_client, detect_lan_ipv4,
};
use pencil_display::identity::{self, Identity};
use pencil_display::profile::{
    HostPhase, MAX_FPS, MAX_JPEG_QUALITY, MAX_MAX_DIM, MIN_FPS, MIN_JPEG_QUALITY, MIN_MAX_DIM,
    Profile, QualityPreset, normalize_origin, validate_listen_ip,
};
use pencil_display::registration::{self, AccountSession};
use pencil_display::usb::{self, UsbDevice, UsbProbe};
use pencil_display::usb_auth::{UsbAuthFailure, valid_pair_code};
use pencil_display::usb_pairing_store::{self, PairingCredential};
use pencil_display::usb_runtime::{RunningUsbSession, UsbPhase};
use tokio::sync::oneshot;
use tray_icon::menu::{Menu, MenuEvent, MenuId, MenuItem};
use tray_icon::{Icon, TrayIcon, TrayIconBuilder, TrayIconEvent};
use windows_sys::Win32::Foundation::{CloseHandle, ERROR_ALREADY_EXISTS, GetLastError, HANDLE};
use windows_sys::Win32::System::Console::FreeConsole;
use windows_sys::Win32::System::Threading::CreateMutexW;

use crate::host::DesktopBackend;

struct SingleInstanceGuard(HANDLE);

impl Drop for SingleInstanceGuard {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                CloseHandle(self.0);
            }
        }
    }
}

fn acquire_single_instance() -> Result<Option<SingleInstanceGuard>> {
    let mut wide: Vec<u16> = "Local\\StrokeSpanHostSingleInstance"
        .encode_utf16()
        .collect();
    wide.push(0);
    // SAFETY: wide is null-terminated UTF-16.
    let handle = unsafe { CreateMutexW(std::ptr::null(), 0, wide.as_ptr()) };
    if handle.is_null() {
        anyhow::bail!("failed to create single-instance mutex");
    }
    let already_exists = unsafe { GetLastError() } == ERROR_ALREADY_EXISTS;
    if already_exists {
        unsafe {
            CloseHandle(handle);
        }
        return Ok(None);
    }
    Ok(Some(SingleInstanceGuard(handle)))
}

enum WorkerEvent {
    LanDetected(Option<std::net::Ipv4Addr>),
    Reauth(HostSnapshot),
    UsbProbed(Result<UsbProbe, String>),
    UsbPaired(PairingCredential),
    UsbPairingRevoked(String),
    UsbStreaming(UsbPhase),
    UsbEnded(Result<(), String>),
    Started(Box<RunningHost>),
    Stopped,
    LoggedIn(AccountSession),
    ApprovalRenewed(Result<registration::ApprovalCode, String>),
    Error(String),
}

enum SetupView {
    None,
    Credentials,
    SelectDevice(AccountSession),
}

struct TrayBundle {
    _tray: TrayIcon,
    id_show: MenuId,
    id_toggle: MenuId,
    id_quit: MenuId,
}

fn build_tray() -> Option<TrayBundle> {
    let menu = Menu::new();
    let item_show = MenuItem::new("열기 (Show)", true, None);
    let item_toggle = MenuItem::new("호스트 시작/중지", true, None);
    let item_quit = MenuItem::new("종료 (Quit)", true, None);
    let id_show = item_show.id().clone();
    let id_toggle = item_toggle.id().clone();
    let id_quit = item_quit.id().clone();
    let _ = menu.append(&item_show);
    let _ = menu.append(&item_toggle);
    let _ = menu.append(&item_quit);

    let rgba = include_bytes!("../assets/tray-icon-64.rgba").to_vec();
    let icon = Icon::from_rgba(rgba, 64, 64).ok()?;
    let tray = TrayIconBuilder::new()
        .with_menu(Box::new(menu))
        .with_tooltip("StrokeSpan Host")
        .with_icon(icon)
        .build()
        .ok()?;
    Some(TrayBundle {
        _tray: tray,
        id_show,
        id_toggle,
        id_quit,
    })
}

fn default_device_name() -> String {
    std::env::var("COMPUTERNAME")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "My PC".to_string())
}

fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

#[derive(Debug, PartialEq, Eq)]
enum AddressSource {
    Live,
    Configured,
    Detected,
    Checking,
    Unavailable,
}

#[derive(Debug, PartialEq, Eq)]
struct DisplayAddress {
    source: AddressSource,
    ip: Option<std::net::Ipv4Addr>,
    port: u16,
}

fn display_address(
    live: Option<&str>,
    running_or_starting: bool,
    profile: &Profile,
    detected: Option<std::net::Ipv4Addr>,
) -> DisplayAddress {
    if running_or_starting {
        let parsed = live
            .and_then(|address| address.parse::<std::net::SocketAddrV4>().ok())
            .filter(|address| validate_listen_ip(&address.ip().to_string()).is_ok());
        return match parsed {
            Some(address) => DisplayAddress {
                source: AddressSource::Live,
                ip: Some(*address.ip()),
                port: address.port(),
            },
            None => DisplayAddress {
                source: AddressSource::Checking,
                ip: None,
                port: profile.listen_port,
            },
        };
    }
    let (source, ip) = match profile.listen_ip.as_deref() {
        Some(ip) => (AddressSource::Configured, validate_listen_ip(ip).ok()),
        None => (
            AddressSource::Detected,
            detected.filter(|ip| validate_listen_ip(&ip.to_string()).is_ok()),
        ),
    };
    DisplayAddress {
        source: if ip.is_some() {
            source
        } else {
            AddressSource::Unavailable
        },
        ip,
        port: profile.listen_port,
    }
}

fn address_hint(ip: Option<std::net::Ipv4Addr>) -> &'static str {
    match ip {
        Some(ip) if ip.is_loopback() => "이 PC 전용 주소입니다. 다른 기기에서 접속할 수 없습니다.",
        Some(ip) if ip.is_link_local() => "같은 링크에서만 사용할 수 있는 주소입니다.",
        Some(ip) if ip.octets()[0] == 100 && (64..=127).contains(&ip.octets()[1]) => {
            "공유 주소 대역입니다. 네트워크 구성을 확인하세요."
        }
        Some(_) => {
            "공유기의 내부 대상 주소와 일치하는지 확인하세요. 공인 IP와 외부 포트는 공유기에서 확인하세요."
        }
        None => "내부 IPv4를 확인할 수 없습니다. 설정에서 재감지하거나 직접 입력하세요.",
    }
}

#[derive(Clone)]
enum UsbConnectAction {
    Pair {
        device: UsbDevice,
        code6: String,
    },
    Resume {
        device: UsbDevice,
        credential: PairingCredential,
    },
}

impl UsbConnectAction {
    fn device(&self) -> &UsbDevice {
        match self {
            Self::Pair { device, .. } | Self::Resume { device, .. } => device,
        }
    }
}

#[derive(Default)]
struct UsbPanel {
    probe: Option<Result<UsbProbe, String>>,
    selected: Option<UsbDevice>,
    code: String,
    phase: UsbPhase,
    cancel: Option<oneshot::Sender<()>>,
    worker: Option<tokio::task::JoinHandle<()>>,
    pairings: Vec<PairingCredential>,
    pairings_corrupt: Option<String>,
    last_connected_hint: Option<String>,
    manual_disconnect_suppressed: bool,
    auto_attempted_serial: Option<String>,
}

impl UsbPanel {
    fn select(&mut self, device: Option<UsbDevice>) {
        if self.selected != device {
            self.code.clear();
            self.selected = device;
        }
    }

    fn update(&mut self, result: Result<UsbProbe, String>) {
        let selected = match &result {
            Ok(UsbProbe::Ready(devices)) if devices.len() == 1 => devices.first().cloned(),
            Ok(UsbProbe::Ready(devices)) => self
                .selected
                .clone()
                .filter(|device| devices.contains(device)),
            // A temporary discovery failure does not mean the selected device was unplugged.
            _ => self.selected.clone(),
        };
        if let Ok(UsbProbe::Ready(devices)) = &result
            && devices.is_empty()
        {
            self.auto_attempted_serial = None;
        }
        self.select(selected);
        self.probe = Some(result);
    }

    fn cancel(&mut self) {
        if let Some(cancel) = self.cancel.take() {
            let _ = cancel.send(());
        }
    }

    fn unique_pairing_for_serial(&self, serial: &str) -> Option<&PairingCredential> {
        if serial.is_empty() {
            return None;
        }
        let mut matches = self
            .pairings
            .iter()
            .filter(|cred| !cred.device_hint.is_empty() && cred.device_hint == serial);
        let first = matches.next()?;
        if matches.next().is_some() {
            return None;
        }
        Some(first)
    }
}

struct StrokeSpanApp {
    active_tab: NavTab,
    dark_mode: bool,
    lang_en: bool,
    settings_open: bool,
    confirm_usb_switch: bool,
    switch_action: Option<UsbConnectAction>,
    resume_wireless_after_usb: bool,
    confirm_settings_restart: bool,
    saved_profile: Profile,
    detected_ip: Option<std::net::Ipv4Addr>,
    profile_load_failed: bool,
    identity_load_failed: bool,
    logo: Option<egui::TextureHandle>,
    usb: UsbPanel,
    rt: Arc<tokio::runtime::Runtime>,
    data_dir: PathBuf,
    profile: Profile,
    monitors: Vec<Monitor>,
    mic_devices: Vec<pencil_display::audio::MicOutputDevice>,
    running: Option<RunningHost>,
    snapshot: HostSnapshot,
    events_tx: mpsc::Sender<WorkerEvent>,
    events_rx: mpsc::Receiver<WorkerEvent>,
    busy: bool,
    status_notice: Option<String>,
    error_notice: Option<String>,
    setup: SetupView,
    password_input: String,
    password_confirm_input: String,
    signup_mode: bool,
    listen_ip_input: String,
    selected_existing_host: Option<String>,
    tray: Option<TrayBundle>,
    quitting: bool,
    _single_instance: SingleInstanceGuard,
}

impl StrokeSpanApp {
    fn new(rt: Arc<tokio::runtime::Runtime>, single_instance: SingleInstanceGuard) -> Result<Self> {
        desktop::initialize()?;
        let monitors = desktop::monitors().unwrap_or_default();
        let mic_devices = pencil_display::audio::list_mic_output_devices();
        let data_dir = identity::default_dir()?;

        let mut error_notice = None;
        let mut profile_load_failed = false;
        let mut profile = match Profile::load(&data_dir) {
            Ok(Some(p)) => p,
            Ok(None) => Profile {
                device_name: default_device_name(),
                ..Default::default()
            },
            Err(err) => {
                profile_load_failed = true;
                error_notice = Some(format!(
                    "저장된 설정(profile.json)을 읽지 못했습니다. 원본 파일은 보존되었습니다: {err}"
                ));
                Profile {
                    device_name: default_device_name(),
                    ..Default::default()
                }
            }
        };
        if profile.device_name.trim().is_empty() {
            profile.device_name = default_device_name();
        }

        let detected_ip = detect_lan_ipv4();
        let listen_ip_input = profile
            .listen_ip
            .clone()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_default();

        let mut identity_load_failed = false;
        let has_saved_identity = match Identity::load(&data_dir) {
            Ok(Some(_)) => true,
            Ok(None) => false,
            Err(err) => {
                identity_load_failed = true;
                error_notice = Some(format!(
                    "저장된 기기 신원(identity.bin)을 읽지 못했습니다. 자동 삭제하지 않았습니다: {err}"
                ));
                false
            }
        };

        let (events_tx, events_rx) = mpsc::channel();
        let tray = build_tray();
        let tx = events_tx.clone();
        rt.spawn(async move {
            // Allow for the UI's 250 ms repaint delay within the 3 second discovery target.
            let mut timer = tokio::time::interval(Duration::from_millis(2500));
            timer.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            loop {
                timer.tick().await;
                let result = usb::probe_devices().await.map_err(|e| e.to_string());
                if tx.send(WorkerEvent::UsbProbed(result)).is_err() {
                    break;
                }
            }
        });

        let tx = events_tx.clone();
        rt.spawn(async move {
            loop {
                tokio::time::sleep(Duration::from_secs(5)).await;
                if tx
                    .send(WorkerEvent::LanDetected(detect_lan_ipv4()))
                    .is_err()
                {
                    break;
                }
            }
        });

        let mut usb = UsbPanel::default();
        match usb_pairing_store::load(&data_dir) {
            Ok(pairings) => {
                usb.last_connected_hint = pairings.last().map(|p| p.device_hint.clone());
                usb.pairings = pairings;
            }
            Err(err) => {
                usb.pairings_corrupt = Some(err.to_string());
            }
        }

        let mut app = Self {
            usb,
            active_tab: NavTab::Usb,
            dark_mode: false,
            lang_en: false,
            settings_open: false,
            confirm_usb_switch: false,
            switch_action: None,
            resume_wireless_after_usb: false,
            confirm_settings_restart: false,
            saved_profile: profile.clone(),
            detected_ip,
            profile_load_failed,
            identity_load_failed,
            logo: None,
            rt,
            data_dir,
            profile,
            monitors,
            mic_devices,
            running: None,
            snapshot: HostSnapshot::default(),
            events_tx,
            events_rx,
            busy: false,
            status_notice: None,
            error_notice,
            setup: if has_saved_identity {
                SetupView::None
            } else {
                SetupView::Credentials
            },
            password_input: String::new(),
            password_confirm_input: String::new(),
            signup_mode: false,
            listen_ip_input,
            selected_existing_host: None,
            tray,
            quitting: false,
            _single_instance: single_instance,
        };

        if has_saved_identity && app.error_notice.is_none() {
            app.start_saved_host();
        }
        Ok(app)
    }

    fn selected_monitor(&self) -> Option<&Monitor> {
        self.monitors.get(self.profile.monitor_index)
    }

    fn connection_policy(&self) -> ConnectionPolicy {
        ConnectionPolicy::new(
            self.quitting || self.busy,
            self.usb.worker.is_some(),
            self.running.is_some(),
        )
    }

    fn make_backend(profile: &Profile) -> Arc<DesktopBackend> {
        Arc::new(DesktopBackend {
            max_edge: profile.max_dim as u16,
            quality: profile.jpeg_quality,
            layered: false,
            audio_mirror: profile.audio_mirror,
            mic_input_enabled: profile.mic_input_enabled,
            mic_output_device: profile.mic_output_device.clone(),
            halftone: profile.quality_preset.use_halftone(),
            chroma_444: profile.quality_preset.use_444(),
        })
    }

    fn sync_profile_listen_ip(&mut self) -> Result<()> {
        let trimmed = self.listen_ip_input.trim();
        if trimmed.is_empty() {
            self.profile.listen_ip = None;
        } else {
            validate_listen_ip(trimmed)?;
            self.profile.listen_ip = Some(trimmed.to_string());
        }
        self.profile.center_origin = normalize_origin(&self.profile.center_origin)?;
        self.profile.validate()?;
        Ok(())
    }

    fn start_saved_host(&mut self) {
        if !self.connection_policy().can_start() {
            return;
        }
        if self.settings_open {
            self.error_notice =
                Some("설정을 저장하거나 기기 연결 화면으로 돌아간 뒤 호스트를 시작하세요.".into());
            return;
        }
        if !matches!(self.setup, SetupView::None) {
            self.error_notice = Some("먼저 계정 로그인과 PC 등록을 완료하세요.".into());
            return;
        }
        if self.profile_load_failed {
            self.error_notice = Some("기존 설정 파일을 읽을 수 없어 저장과 호스트 시작을 중단했습니다. 파일을 확인하세요.".into());
            return;
        }
        if let Err(err) = self.sync_profile_listen_ip() {
            self.error_notice = Some(err.to_string());
            return;
        }
        let Some(monitor) = self.selected_monitor().cloned() else {
            self.error_notice = Some("사용 가능한 모니터를 찾지 못했습니다.".into());
            return;
        };
        if let Err(err) = self.profile.save(&self.data_dir) {
            self.error_notice = Some(format!("설정 저장 실패: {err}"));
            return;
        }
        self.saved_profile = self.profile.clone();
        self.launch_saved(monitor, "호스트를 시작하는 중...");
    }

    fn launch_saved(&mut self, monitor: Monitor, notice: &str) {
        let previous = self.running.take();
        self.busy = true;
        self.error_notice = None;
        self.status_notice = Some(notice.into());
        self.snapshot.phase = HostPhase::Preparing;
        let dir = self.data_dir.clone();
        let profile = self.saved_profile.clone();
        let backend = Self::make_backend(&profile);
        let tx = self.events_tx.clone();
        self.rt.spawn(async move {
            if let Some(host) = previous {
                let rx = host.snapshot_rx();
                host.stop().await;
                let snapshot = rx.borrow().clone();
                if matches!(snapshot.phase, HostPhase::ReauthRequired { .. }) {
                    let _ = tx.send(WorkerEvent::Reauth(snapshot));
                    return;
                }
            }
            match RunningHost::start_saved(
                &dir,
                &profile,
                backend,
                monitor.rect,
                DEFAULT_HEARTBEAT_INTERVAL,
            )
            .await
            {
                Ok(host) => {
                    let _ = tx.send(WorkerEvent::Started(Box::new(host)));
                }
                Err(err) => {
                    let _ = tx.send(WorkerEvent::Error(err.to_string()));
                }
            }
        });
    }

    fn stop_host(&mut self) {
        if self.busy {
            return;
        }
        let Some(host) = self.running.take() else {
            return;
        };
        self.busy = true;
        self.snapshot.phase = HostPhase::Preparing;
        self.status_notice = Some("호스트를 중지하는 중...".into());
        let tx = self.events_tx.clone();
        self.rt.spawn(async move {
            host.stop().await;
            let _ = tx.send(WorkerEvent::Stopped);
        });
    }

    fn restart_with_settings(&mut self) {
        if !self.connection_policy().can_replace() {
            return;
        }
        if self.profile_load_failed {
            self.error_notice = Some(
                "기존 설정 파일을 읽을 수 없어 덮어쓰지 않았습니다. 파일을 확인하세요.".into(),
            );
            return;
        }
        if let Err(err) = self.sync_profile_listen_ip() {
            self.error_notice = Some(err.to_string());
            return;
        }
        match desktop::monitors() {
            Ok(monitors) => self.monitors = monitors,
            Err(err) => {
                self.error_notice = Some(format!("모니터 목록을 확인하지 못했습니다: {err}"));
                return;
            }
        }
        let Some(monitor) = self.selected_monitor().cloned() else {
            self.error_notice = Some("선택한 모니터를 찾을 수 없습니다.".into());
            return;
        };
        if let Err(err) = self.profile.save(&self.data_dir) {
            self.error_notice = Some(format!("설정 저장 실패: {err}"));
            return;
        }
        self.saved_profile = self.profile.clone();
        if self.running.is_some() {
            self.launch_saved(monitor, "설정을 적용하기 위해 호스트를 재시작하는 중...");
        } else {
            self.status_notice = Some("설정을 저장했습니다. 호스트 시작 시 적용됩니다.".into());
        }
    }

    fn begin_signup(&mut self) {
        if !self.connection_policy().can_replace() {
            return;
        }
        if let Err(err) = self.sync_profile_listen_ip() {
            self.error_notice = Some(err.to_string());
            return;
        }
        if self.profile.account.trim().is_empty() || self.password_input.len() < 8 {
            self.error_notice = Some("계정과 8자 이상의 비밀번호를 입력하세요.".into());
            return;
        }
        if self.password_input != self.password_confirm_input {
            self.error_notice = Some("비밀번호와 비밀번호 확인이 일치하지 않습니다.".into());
            return;
        }
        let origin = self.profile.center_origin.clone();
        let account = self.profile.account.trim().to_string();
        let password = std::mem::take(&mut self.password_input);
        self.password_confirm_input.clear();
        self.busy = true;
        self.error_notice = None;
        self.status_notice = Some("센터 계정을 생성하는 중...".into());

        let tx = self.events_tx.clone();
        self.rt.spawn(async move {
            let result = async {
                let client = build_http_client()?;
                registration::signup_and_list_devices(&client, &origin, &account, &password).await
            }
            .await;
            match result {
                Ok(session) => {
                    let _ = tx.send(WorkerEvent::LoggedIn(session));
                }
                Err(err) => {
                    let _ = tx.send(WorkerEvent::Error(err.to_string()));
                }
            }
        });
    }

    fn begin_login(&mut self) {
        if !self.connection_policy().can_replace() {
            return;
        }
        if let Err(err) = self.sync_profile_listen_ip() {
            self.error_notice = Some(err.to_string());
            return;
        }
        if self.profile.account.trim().is_empty() || self.password_input.is_empty() {
            self.error_notice = Some("계정과 비밀번호를 입력하세요.".into());
            return;
        }
        let origin = self.profile.center_origin.clone();
        let account = self.profile.account.trim().to_string();
        let password = std::mem::take(&mut self.password_input);
        self.busy = true;
        self.error_notice = None;
        self.status_notice = Some("로그인 센터에 인증하는 중...".into());

        let tx = self.events_tx.clone();
        self.rt.spawn(async move {
            let result = async {
                let client = build_http_client()?;
                registration::login_and_list_devices(&client, &origin, &account, &password).await
            }
            .await;
            match result {
                Ok(session) => {
                    let _ = tx.send(WorkerEvent::LoggedIn(session));
                }
                Err(err) => {
                    let _ = tx.send(WorkerEvent::Error(err.to_string()));
                }
            }
        });
    }

    fn complete_registration(&mut self, session: AccountSession) {
        if !self.connection_policy().can_replace() {
            return;
        }
        if self.profile_load_failed {
            self.error_notice = Some(
                "기존 설정 파일을 읽을 수 없어 덮어쓰지 않았습니다. 파일을 확인하세요.".into(),
            );
            return;
        }
        if self.identity_load_failed {
            self.error_notice = Some(
                "기존 신원 파일을 읽을 수 없어 재등록을 중단했습니다. identity.bin을 확인하세요."
                    .into(),
            );
            return;
        }
        if let Err(err) = self.sync_profile_listen_ip() {
            self.error_notice = Some(err.to_string());
            return;
        }
        let Some(monitor) = self.selected_monitor().cloned() else {
            self.error_notice = Some("사용 가능한 모니터를 찾지 못했습니다.".into());
            return;
        };
        if let Err(err) = self.profile.save(&self.data_dir) {
            self.error_notice = Some(format!("설정 저장 실패: {err}"));
            return;
        }
        self.saved_profile = self.profile.clone();
        let existing_running = self.running.take();
        let dir = self.data_dir.clone();
        let profile = self.profile.clone();
        let backend = Self::make_backend(&self.profile);
        let adopt_id = self.selected_existing_host.clone();
        let tx = self.events_tx.clone();

        self.busy = true;
        self.error_notice = None;
        self.status_notice = Some("기기를 등록하고 호스트를 시작하는 중...".into());
        self.snapshot.phase = HostPhase::Preparing;
        self.setup = SetupView::None;

        self.rt.spawn(async move {
            if let Some(old) = existing_running {
                old.stop().await;
            }
            match RunningHost::register_and_start(
                &dir,
                &profile,
                &session.access_token,
                adopt_id.as_deref(),
                backend,
                monitor.rect,
                DEFAULT_HEARTBEAT_INTERVAL,
            )
            .await
            {
                Ok(host) => {
                    let _ = tx.send(WorkerEvent::Started(Box::new(host)));
                }
                Err(err) => {
                    let _ = tx.send(WorkerEvent::Error(err.to_string()));
                }
            }
        });
    }

    fn cancel_device_selection(&mut self, session: AccountSession) {
        self.setup = SetupView::Credentials;
        self.selected_existing_host = None;
        self.rt.spawn(async move {
            if let Ok(client) = build_http_client() {
                registration::logout(&client, &session.origin, &session.access_token).await;
            }
        });
    }

    fn renew_approval_code(&mut self) {
        if self.busy {
            return;
        }
        let Some(host) = self.running.as_ref() else {
            return;
        };
        self.busy = true;
        self.error_notice = None;
        self.status_notice = Some("새 승인 코드를 요청하는 중...".into());
        let renewer = host.approval_renewer();
        let tx = self.events_tx.clone();
        self.rt.spawn(async move {
            let res = renewer.renew().await.map_err(|e| e.to_string());
            let _ = tx.send(WorkerEvent::ApprovalRenewed(res));
        });
    }

    fn queue_usb_action(&mut self, action: UsbConnectAction) {
        if self.running.is_some() {
            self.switch_action = Some(action);
            self.confirm_usb_switch = true;
        } else {
            self.start_usb_action(action, false);
        }
    }

    fn start_usb_action(&mut self, action: UsbConnectAction, is_auto: bool) {
        if !self.connection_policy().can_replace() {
            return;
        }
        if let UsbConnectAction::Pair { code6, .. } = &action {
            if !valid_pair_code(code6) {
                return;
            }
            if self.usb.pairings_corrupt.is_some() {
                self.error_notice = Some(
                    "USB 등록 저장소가 손상되어 새 등록을 저장할 수 없습니다. 아래에서 저장소를 확인하세요.".into(),
                );
                return;
            }
        }
        let Some(display) = self.selected_monitor().map(|m| m.rect) else {
            self.error_notice = Some("사용 가능한 모니터가 없습니다.".into());
            return;
        };
        if !is_auto {
            self.usb.manual_disconnect_suppressed = false;
            self.usb.auto_attempted_serial = None;
        }
        if matches!(action, UsbConnectAction::Pair { .. }) {
            self.usb.code.clear();
        }
        let backend = Self::make_backend(&self.profile);
        let interval = Duration::from_secs(1) / self.profile.fps.max(1);
        let data_dir = self.data_dir.clone();
        let host = self.running.take();
        if host.is_some() {
            self.resume_wireless_after_usb = true;
        }
        let tx = self.events_tx.clone();
        let (cancel, mut cancelled) = oneshot::channel();
        self.usb.cancel = Some(cancel);
        self.usb.phase = UsbPhase::Connecting;
        self.busy = true;
        self.status_notice = None;
        self.error_notice = None;
        if !matches!(self.snapshot.phase, HostPhase::ReauthRequired { .. }) {
            self.snapshot = HostSnapshot::default();
        }
        self.usb.worker = Some(self.rt.spawn(async move {
            let failure_tx = tx.clone();
            let worker = tokio::spawn(async move {
                if let Some(host) = host {
                    host.stop().await;
                }
                if cancelled.try_recv().is_ok() {
                    let _ = tx.send(WorkerEvent::UsbEnded(Ok(())));
                    return;
                }
                let result = match action {
                    UsbConnectAction::Pair { device, code6 } => {
                        let start = RunningUsbSession::start_pair_v2(
                            device.device_id,
                            device.serial,
                            code6,
                            &data_dir,
                            backend,
                            display,
                            interval,
                        );
                        tokio::select! {
                            biased;
                            _ = &mut cancelled => Ok(()),
                            res = start => match res {
                                Ok((session, cred)) => {
                                    let _ = tx.send(WorkerEvent::UsbPaired(cred));
                                    let _ = tx.send(WorkerEvent::UsbStreaming(session.phase.clone()));
                                    session.wait_or_stop(cancelled).await
                                }
                                Err(err) => Err(err),
                            }
                        }
                    }
                    UsbConnectAction::Resume { device, credential } => {
                        let pairing_id = credential.pairing_id.clone();
                        let start = RunningUsbSession::start_resume_v2(
                            device.device_id,
                            device.serial,
                            &credential,
                            backend,
                            display,
                            interval,
                        );
                        tokio::select! {
                            biased;
                            _ = &mut cancelled => Ok(()),
                            res = start => match res {
                                Ok(session) => {
                                    let _ = tx.send(WorkerEvent::UsbStreaming(session.phase.clone()));
                                    session.wait_or_stop(cancelled).await
                                }
                                Err(err) => {
                                    if err.downcast_ref::<UsbAuthFailure>()
                                        == Some(&UsbAuthFailure::UnknownPairing)
                                    {
                                        let _ = tx.send(WorkerEvent::UsbPairingRevoked(pairing_id));
                                    }
                                    Err(err)
                                }
                            }
                        }
                    }
                };
                let _ = tx.send(WorkerEvent::UsbEnded(result.map_err(|e| e.to_string())));
            });
            if worker.await.is_err() {
                let _ = failure_tx.send(WorkerEvent::UsbEnded(Err(
                    "USB 작업이 예기치 않게 종료되었습니다.".into(),
                )));
            }
        }));
    }

    fn maybe_auto_connect_usb(&mut self) {
        if !self.connection_policy().can_start()
            || self.confirm_usb_switch
            || self.confirm_settings_restart
            || self.usb.pairings_corrupt.is_some()
        {
            return;
        }
        let Some(Ok(UsbProbe::Ready(devices))) = &self.usb.probe else {
            return;
        };
        let Some(device) = usb_pairing_store::automatic_candidate(
            devices,
            self.usb.last_connected_hint.as_deref(),
            self.usb.manual_disconnect_suppressed,
            false,
        )
        .cloned() else {
            return;
        };
        if self.usb.auto_attempted_serial.as_deref() == Some(device.serial.as_str()) {
            return;
        }
        let Some(credential) = self.usb.unique_pairing_for_serial(&device.serial).cloned() else {
            return;
        };
        self.usb.auto_attempted_serial = Some(device.serial.clone());
        self.start_usb_action(UsbConnectAction::Resume { device, credential }, true);
    }

    fn usb_card(&mut self, ui: &mut egui::Ui) {
        let p = self.palette();
        let active = self.usb.worker.is_some();
        let count = match &self.usb.probe {
            Some(Ok(UsbProbe::Ready(devices))) => devices.len(),
            _ => 0,
        };
        let (label, color) = match &self.usb.phase {
            _ if active && self.usb.cancel.is_none() => ("종료 중".into(), MUTED),
            UsbPhase::Connecting => ("연결 중".into(), BLUE),
            UsbPhase::Streaming { .. } => ("화면 공유 중".into(), GREEN),
            _ if count > 0 => (format!("{count}대 감지"), GREEN),
            _ if self.usb.probe.is_none() => ("검색 중".into(), MUTED),
            _ => ("연결 대기".into(), MUTED),
        };
        section_title(ui, "USB 연결", &label, color);
        if active {
            if let UsbPhase::Streaming { serial } = &self.usb.phase {
                ui.label(format!(
                    "{}  ·  모니터 {}  ·  최대 {} FPS",
                    short_device(serial),
                    self.profile.monitor_index + 1,
                    self.profile.fps
                ));
            } else {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label("USB 상호 인증 및 연결을 진행하고 있습니다.");
                });
            }
            let action = if matches!(self.usb.phase, UsbPhase::Connecting) {
                "연결 취소"
            } else {
                "USB 연결 끊기"
            };
            if self.usb.cancel.is_some() && ui.button(action).clicked() {
                self.usb.manual_disconnect_suppressed = true;
                self.usb.cancel();
            }
            return;
        }
        if let Some(corrupt) = self.usb.pairings_corrupt.clone() {
            ui.colored_label(
                WARN,
                "저장된 USB 기기 자격(usb_pairings.bin)을 읽지 못했습니다. 자동 덮어쓰기를 중단했습니다.",
            );
            ui.collapsing("저장소 오류 세부 정보", |ui| {
                ui.label(corrupt);
            });
            if ui.button("손상된 USB 저장소 초기화").clicked() {
                match usb_pairing_store::save(&self.data_dir, &[]) {
                    Ok(()) => {
                        self.usb.pairings.clear();
                        self.usb.pairings_corrupt = None;
                        self.status_notice = Some("USB 등록 저장소를 초기화했습니다.".into());
                    }
                    Err(err) => {
                        self.error_notice = Some(format!("USB 저장소 초기화 실패: {err}"));
                    }
                }
            }
        }
        if let UsbPhase::Error { message } = &self.usb.phase {
            ui.colored_label(
                WARN,
                "USB 인증 또는 연결에 실패했습니다. iPad의 USB 대기 상태와 코드를 확인하세요.",
            );
            ui.collapsing("오류 세부 정보", |ui| {
                ui.label(message);
            });
        } else if let UsbPhase::Disconnected { reason } = &self.usb.phase {
            ui.label(reason);
        }

        let detected_devices: Vec<UsbDevice> = match &self.usb.probe {
            Some(Ok(UsbProbe::Ready(devices))) => devices.clone(),
            _ => Vec::new(),
        };

        // Registered USB device cards (always visible, supports offline deletion and 1-click resume)
        if !self.usb.pairings.is_empty() {
            ui.add_space(4.0);
            ui.strong("등록된 USB 기기");
            let pairings_snapshot = self.usb.pairings.clone();
            let mut remove_id: Option<String> = None;
            let mut resume_req: Option<UsbConnectAction> = None;
            for cred in &pairings_snapshot {
                let matched_device = detected_devices
                    .iter()
                    .find(|d| !cred.device_hint.is_empty() && d.serial == cred.device_hint)
                    .cloned();
                let hint_label = if cred.device_hint.is_empty() {
                    short_device(&cred.pairing_id)
                } else {
                    short_device(&cred.device_hint)
                };
                egui::Frame::new()
                    .fill(p.inset)
                    .stroke(Stroke::new(1.0, p.line))
                    .corner_radius(8)
                    .inner_margin(egui::Margin::symmetric(10, 8))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.vertical(|ui| {
                                ui.strong(hint_label);
                                if matched_device.is_some() {
                                    ui.colored_label(
                                        GREEN,
                                        "감지됨 · 등록 자격으로 바로 연결 가능",
                                    );
                                } else {
                                    ui.weak("오프라인 · 케이블 연결 시 자동/원클릭 재연결");
                                }
                            });
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    if ui.button("삭제").clicked() {
                                        remove_id = Some(cred.pairing_id.clone());
                                    }
                                    if let Some(dev) = matched_device
                                        && ui
                                            .add_enabled(!self.busy, primary("바로 연결"))
                                            .clicked()
                                    {
                                        resume_req = Some(UsbConnectAction::Resume {
                                            device: dev,
                                            credential: cred.clone(),
                                        });
                                    }
                                },
                            );
                        });
                    });
            }
            if let Some(id) = remove_id {
                match usb_pairing_store::remove(&self.data_dir, &id) {
                    Ok(updated) => {
                        self.usb.pairings = updated;
                        self.status_notice = Some("등록된 USB 기기를 삭제했습니다.".into());
                    }
                    Err(err) => {
                        self.error_notice = Some(format!("USB 기기 삭제 실패: {err}"));
                    }
                }
            }
            if let Some(action) = resume_req {
                self.queue_usb_action(action);
                return;
            }
            ui.add_space(6.0);
        }

        match &self.usb.probe {
            None => {
                ui.spinner();
            }
            Some(Err(err)) => {
                ui.colored_label(
                    WARN,
                    "Apple 기기가 응답하지 않습니다. 자동으로 다시 확인합니다.",
                )
                .on_hover_text(err);
            }
            Some(Ok(UsbProbe::ServiceUnavailable)) => {
                ui.label("Apple 기기 서비스에 연결할 수 없습니다. Apple 기기 앱을 설치하거나 서비스를 시작하세요.");
            }
            Some(Ok(UsbProbe::Ready(devices))) if devices.is_empty() => {
                ui.label("데이터 케이블로 iPad를 연결하고 잠금을 해제하세요.");
                ui.weak("신뢰 창이 나타나면 ‘이 컴퓨터를 신뢰’를 선택하세요.");
            }
            Some(Ok(UsbProbe::Ready(devices))) => {
                let devices = devices.clone();
                let mut selected = self.usb.selected.clone();
                for device in &devices {
                    let picked = selected.as_ref() == Some(device);
                    let name = if device.serial.is_empty() {
                        format!("USB 기기 #{}", device.device_id)
                    } else {
                        short_device(&device.serial)
                    };
                    let duplicate_suffix = devices
                        .iter()
                        .filter(|other| short_device(&other.serial) == name)
                        .count()
                        > 1;
                    let name = if duplicate_suffix {
                        format!("{name} · #{}", device.device_id)
                    } else {
                        name
                    };
                    let paired_tag = if self.usb.unique_pairing_for_serial(&device.serial).is_some()
                    {
                        "  ·  등록됨"
                    } else {
                        ""
                    };
                    let text = if picked {
                        format!("{name}{paired_tag}     ·     선택됨")
                    } else {
                        format!("{name}{paired_tag}")
                    };
                    let response = ui.add_sized(
                        [ui.available_width(), 40.0],
                        egui::Button::new(RichText::new(text).strong().color(if picked {
                            p.accent
                        } else {
                            p.ink
                        }))
                        .fill(if picked { p.selected_bg } else { p.inset })
                        .stroke(Stroke::new(1.0, if picked { p.accent } else { p.line }))
                        .corner_radius(6),
                    );
                    if response.clicked() {
                        selected = Some(device.clone());
                    }
                    response.on_hover_text(format!("USB #{}", device.device_id));
                }
                self.usb.select(selected);
                let Some(selected_device) = self.usb.selected.clone() else {
                    ui.weak("연결할 기기를 선택하세요.");
                    return;
                };
                if let Some(cred) = self
                    .usb
                    .unique_pairing_for_serial(&selected_device.serial)
                    .cloned()
                {
                    if ui
                        .add_sized(
                            [ui.available_width(), 38.0],
                            primary("등록된 기기로 바로 연결"),
                        )
                        .clicked()
                    {
                        self.queue_usb_action(UsbConnectAction::Resume {
                            device: selected_device,
                            credential: cred,
                        });
                        return;
                    }
                    ui.weak("또는 iPad에서 새 6자리 코드를 발급해 다시 등록할 수 있습니다.");
                } else {
                    ui.label("iPad의 ‘USB 대기’ 화면에 표시된 6자리 숫자 코드를 입력하세요.");
                    ui.weak("무선 PC 승인용 6자리 코드와 다른 USB 전용 코드입니다. 앞자리 0을 유지해 입력하세요.");
                }
                let mut submit = false;
                ui.horizontal(|ui| {
                    let width = ui.available_width() - 132.0;
                    let input = ui.add_sized(
                        [width, 38.0],
                        egui::TextEdit::singleline(&mut self.usb.code)
                            .hint_text("USB 6자리 숫자 (예: 004219)")
                            .char_limit(6)
                            .margin(egui::Margin::symmetric(10, 9)),
                    );
                    let ready = !self.busy
                        && self.usb.pairings_corrupt.is_none()
                        && valid_pair_code(&self.usb.code);
                    submit = ui
                        .add_enabled(ready, primary("6자리로 등록·연결"))
                        .clicked()
                        || (ready
                            && input.lost_focus()
                            && ui.input(|i| i.key_pressed(egui::Key::Enter)));
                });
                if !self.usb.code.is_empty() && !valid_pair_code(&self.usb.code) {
                    if self.usb.code.len() > 6 || !self.usb.code.bytes().all(|b| b.is_ascii_digit())
                    {
                        ui.colored_label(WARN, "숫자 6자리(0–9)만 입력하세요.");
                    } else {
                        ui.weak(format!("{} / 6자리 입력", self.usb.code.len()));
                    }
                } else if self.running.is_some() {
                    ui.weak("USB 연결을 시작하면 무선 호스트가 중지됩니다.");
                }
                if submit {
                    let action = UsbConnectAction::Pair {
                        device: selected_device,
                        code6: self.usb.code.clone(),
                    };
                    self.queue_usb_action(action);
                }
            }
        }
    }

    fn shutdown_and_quit(&mut self, ctx: &egui::Context) {
        self.quitting = true;
        ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
        self.usb.cancel();
        self.status_notice = Some("연결을 정리하고 종료하는 중입니다.".into());
    }

    fn poll_events(&mut self, ctx: &egui::Context) {
        while let Ok(ev) = self.events_rx.try_recv() {
            match ev {
                WorkerEvent::LanDetected(ip) => {
                    self.detected_ip = ip;
                    if !self.confirm_usb_switch
                        && !self.confirm_settings_restart
                        && matches!(self.setup, SetupView::None)
                        && self.connection_policy().should_rebind(
                            &self.saved_profile,
                            &self.snapshot,
                            ip,
                        )
                        && let Some(monitor) =
                            self.monitors.get(self.saved_profile.monitor_index).cloned()
                    {
                        self.launch_saved(monitor, "LAN 주소가 변경되어 호스트를 재시작하는 중...");
                    }
                }
                WorkerEvent::Reauth(snapshot) => {
                    self.busy = false;
                    self.snapshot = snapshot;
                }
                WorkerEvent::UsbProbed(result) => {
                    self.usb.update(result);
                    self.maybe_auto_connect_usb();
                }
                WorkerEvent::UsbPaired(cred) => {
                    self.usb.last_connected_hint = Some(cred.device_hint.clone());
                    self.usb
                        .pairings
                        .retain(|existing| existing.pairing_id != cred.pairing_id);
                    self.usb.pairings.push(cred);
                }
                WorkerEvent::UsbPairingRevoked(pairing_id) => {
                    if self.usb.pairings_corrupt.is_none()
                        && let Ok(updated) = usb_pairing_store::remove(&self.data_dir, &pairing_id)
                    {
                        self.usb.pairings = updated;
                    }
                }
                WorkerEvent::UsbStreaming(phase) => {
                    if self.usb.cancel.is_some() {
                        if let UsbPhase::Streaming { serial } = &phase
                            && !serial.is_empty()
                        {
                            self.usb.last_connected_hint = Some(serial.clone());
                        }
                        self.usb.phase = phase;
                    }
                }
                WorkerEvent::UsbEnded(result) => {
                    let cancelled = self.usb.cancel.is_none();
                    self.busy = false;
                    self.usb.worker = None;
                    self.usb.cancel = None;
                    self.usb.phase = match result {
                        _ if cancelled => UsbPhase::Idle,
                        Ok(()) => UsbPhase::Disconnected {
                            reason: "USB 연결이 끊겼습니다. 케이블과 iPad를 확인하세요.".into(),
                        },
                        Err(message) => UsbPhase::Error { message },
                    };
                    if !self.quitting && self.resume_wireless_after_usb {
                        self.resume_wireless_after_usb = false;
                        self.start_saved_host();
                    }
                }
                WorkerEvent::Started(host) => {
                    self.busy = false;
                    self.snapshot = host.snapshot();
                    self.running = Some(*host);
                    self.setup = SetupView::None;
                    self.error_notice = None;
                    self.status_notice = None;
                }
                WorkerEvent::Stopped => {
                    self.busy = false;
                    self.snapshot.phase = HostPhase::Stopped;
                    self.status_notice = Some("호스트가 중지되었습니다.".into());
                }
                WorkerEvent::LoggedIn(session) => {
                    self.busy = false;
                    self.selected_existing_host = None;
                    self.setup = SetupView::SelectDevice(session);
                    self.status_notice = Some(
                        "로그인 성공: 이어받을 기존 기기를 선택하거나 새 PC로 등록하세요.".into(),
                    );
                }
                WorkerEvent::ApprovalRenewed(res) => {
                    self.busy = false;
                    match res {
                        Ok(_) => self.status_notice = Some("승인 코드를 갱신했습니다.".into()),
                        Err(e) => self.error_notice = Some(e),
                    }
                }
                WorkerEvent::Error(msg) => {
                    self.busy = false;
                    self.error_notice = Some(msg.clone());
                    if self.running.is_none() {
                        self.snapshot.phase = HostPhase::Error { message: msg };
                    }
                }
            }
        }

        if let Some(host) = &self.running {
            self.snapshot = host.snapshot();
        }
        if matches!(self.snapshot.phase, HostPhase::ReauthRequired { .. }) {
            self.running = None;
            self.status_notice = None;
            if matches!(self.setup, SetupView::None) {
                self.setup = SetupView::Credentials;
            }
        }

        if self.quitting {
            return;
        }

        if let Some((id_show, id_toggle, id_quit)) = self
            .tray
            .as_ref()
            .map(|t| (t.id_show.clone(), t.id_toggle.clone(), t.id_quit.clone()))
        {
            while let Ok(event) = MenuEvent::receiver().try_recv() {
                if event.id == id_show {
                    ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
                    ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
                } else if event.id == id_toggle {
                    if self.running.is_some() {
                        self.stop_host();
                    } else {
                        self.start_saved_host();
                    }
                } else if event.id == id_quit {
                    self.shutdown_and_quit(ctx);
                }
            }
            while let Ok(event) = TrayIconEvent::receiver().try_recv() {
                if matches!(event, TrayIconEvent::DoubleClick { .. }) {
                    ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
                    ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
                }
            }
        }
    }
}

fn phase_label_and_color(phase: &HostPhase, en: bool) -> (&'static str, egui::Color32) {
    match phase {
        HostPhase::Stopped => (
            tr(en, "중지됨", "Stopped"),
            egui::Color32::from_rgb(110, 118, 129),
        ),
        HostPhase::Preparing => (
            tr(en, "준비 중", "Preparing"),
            egui::Color32::from_rgb(59, 130, 246),
        ),
        HostPhase::PendingApproval { .. } => (
            tr(en, "승인 대기", "Awaiting approval"),
            egui::Color32::from_rgb(217, 119, 6),
        ),
        HostPhase::WaitingForIpad => (
            tr(en, "iPad 연결 대기", "Waiting for iPad"),
            egui::Color32::from_rgb(16, 185, 129),
        ),
        HostPhase::Connected { .. } => (
            tr(en, "연결됨", "Connected"),
            egui::Color32::from_rgb(34, 197, 94),
        ),
        HostPhase::RetryingNetwork { .. } => (
            tr(en, "네트워크 재시도", "Retrying network"),
            egui::Color32::from_rgb(234, 179, 8),
        ),
        HostPhase::ReauthRequired { .. } => (
            tr(en, "다시 로그인 필요", "Sign-in required"),
            egui::Color32::from_rgb(239, 68, 68),
        ),
        HostPhase::Error { .. } => (
            tr(en, "오류", "Error"),
            egui::Color32::from_rgb(220, 38, 38),
        ),
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum NavTab {
    Usb,
    Wireless,
    Settings,
}

#[derive(Clone, Copy)]
struct Palette {
    canvas: Color32,
    sidebar: Color32,
    surface: Color32,
    inset: Color32,
    line: Color32,
    ink: Color32,
    muted: Color32,
    accent: Color32,
    selected_bg: Color32,
    warn: Color32,
}

impl Palette {
    const fn light() -> Self {
        Self {
            canvas: Color32::from_rgb(247, 247, 248),      // #F7F7F8
            sidebar: Color32::from_rgb(235, 235, 239),     // #EBEBEF
            surface: Color32::from_rgb(255, 255, 255),     // #FFFFFF
            inset: Color32::from_rgb(242, 242, 245),       // #F2F2F5
            line: Color32::from_rgb(220, 220, 224),        // #DCDCE0
            ink: Color32::from_rgb(17, 17, 20),            // #111114
            muted: Color32::from_rgb(98, 98, 107),         // #62626B
            accent: Color32::from_rgb(29, 78, 216),        // #1D4ED8
            selected_bg: Color32::from_rgb(232, 238, 252), // #E8EEFC
            warn: Color32::from_rgb(217, 119, 6),          // #D97706
        }
    }

    const fn dark() -> Self {
        Self {
            canvas: Color32::from_rgb(17, 17, 19),      // #111113
            sidebar: Color32::from_rgb(20, 20, 23),     // #141417
            surface: Color32::from_rgb(24, 24, 27),     // #18181B
            inset: Color32::from_rgb(31, 31, 35),       // #1F1F23
            line: Color32::from_rgb(39, 39, 42),        // #27272A
            ink: Color32::from_rgb(250, 250, 250),      // #FAFAFA
            muted: Color32::from_rgb(161, 161, 170),    // #A1A1AA
            accent: Color32::from_rgb(59, 130, 246),    // #3B82F6
            selected_bg: Color32::from_rgb(30, 41, 59), // #1E293B
            warn: Color32::from_rgb(245, 158, 11),      // #F59E0B
        }
    }
}

// Semantic aliases kept for inline widgets (resolved dynamically via Palette in UI).
const MUTED: Color32 = Color32::from_rgb(107, 106, 102);
const BLUE: Color32 = Color32::from_rgb(37, 99, 235);
const GREEN: Color32 = Color32::from_rgb(22, 163, 74);
const WARN: Color32 = Color32::from_rgb(217, 119, 6);

fn tr<'a>(en: bool, ko: &'a str, en_text: &'a str) -> &'a str {
    if en { en_text } else { ko }
}

fn short_device(serial: &str) -> String {
    let tail = serial
        .chars()
        .rev()
        .take(6)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect::<String>();
    format!("iPad · {tail}")
}

fn primary(label: &str) -> egui::Button<'_> {
    egui::Button::new(RichText::new(label).strong().color(Color32::WHITE))
        .fill(BLUE)
        .stroke(Stroke::NONE)
        .min_size(vec2(108.0, 34.0))
        .corner_radius(6)
}

fn card_with(p: Palette) -> egui::Frame {
    egui::Frame::NONE
        .fill(p.surface)
        .stroke(Stroke::new(1.0, p.line))
        .corner_radius(10)
        .inner_margin(18)
}

fn section_title(ui: &mut egui::Ui, title: &str, status: &str, color: Color32) {
    ui.set_min_width(ui.available_width());
    ui.horizontal(|ui| {
        ui.label(RichText::new(title).size(16.0).strong());
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.label(RichText::new(status).size(12.5).weak());
            let (r, _) = ui.allocate_exact_size(vec2(8.0, 8.0), egui::Sense::hover());
            ui.painter().circle_filled(r.center(), 3.5, color);
        });
    });
    ui.add_space(6.0);
}

fn apply_theme(ctx: &egui::Context, dark: bool) {
    let p = if dark {
        Palette::dark()
    } else {
        Palette::light()
    };
    let mut visuals = if dark {
        egui::Visuals::dark()
    } else {
        egui::Visuals::light()
    };
    visuals.panel_fill = p.canvas;
    visuals.window_fill = p.surface;
    visuals.extreme_bg_color = p.inset;
    visuals.faint_bg_color = p.sidebar;
    visuals.selection.bg_fill = p.selected_bg;
    visuals.selection.stroke = Stroke::new(1.0, p.accent);
    visuals.widgets.noninteractive.fg_stroke.color = p.ink;
    visuals.widgets.noninteractive.bg_stroke.color = p.line;
    visuals.widgets.inactive.weak_bg_fill = p.inset;
    visuals.widgets.inactive.bg_stroke = Stroke::new(1.0, p.line);
    visuals.widgets.inactive.fg_stroke.color = p.ink;
    visuals.widgets.hovered.weak_bg_fill = p.selected_bg;
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.0, p.accent);
    visuals.widgets.hovered.fg_stroke.color = p.ink;
    visuals.widgets.active.weak_bg_fill = p.selected_bg;
    visuals.widgets.active.fg_stroke.color = p.ink;
    for w in [
        &mut visuals.widgets.inactive,
        &mut visuals.widgets.hovered,
        &mut visuals.widgets.active,
    ] {
        w.corner_radius = egui::CornerRadius::same(6);
    }
    visuals.weak_text_color = Some(p.muted);

    ctx.set_theme(if dark {
        egui::Theme::Dark
    } else {
        egui::Theme::Light
    });
    ctx.set_visuals(visuals);
    ctx.global_style_mut(|s| {
        s.spacing.item_spacing = vec2(8.0, 8.0);
        s.spacing.button_padding = vec2(12.0, 6.0);
        s.spacing.interact_size.y = 30.0;
        s.spacing.text_edit_width = 220.0;
        s.spacing.slider_width = 180.0;
        for (kind, font) in &mut s.text_styles {
            font.size = match kind {
                egui::TextStyle::Small => 12.0,
                egui::TextStyle::Heading => 18.0,
                _ => 13.5,
            };
        }
    });
}

impl eframe::App for StrokeSpanApp {
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.poll_events(ctx);
        ctx.request_repaint_after(Duration::from_millis(250));

        if self.quitting && !self.busy {
            if self.running.is_some() {
                self.stop_host();
            } else if self.usb.worker.is_none() {
                self.tray.take();
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                return;
            }
        }

        if ctx.input(|i| i.viewport().close_requested()) && !self.quitting {
            if self.saved_profile.minimize_to_tray && self.tray.is_some() {
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
            } else {
                self.shutdown_and_quit(ctx);
            }
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        if self.quitting {
            ui.disable();
        }
        if self.confirm_usb_switch {
            if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
                self.confirm_usb_switch = false;
                self.switch_action = None;
            }
            egui::Modal::new(egui::Id::unique("confirm_usb_switch"))
                .show(&ctx, |ui| {
                    ui.heading("무선 연결 중단 확인");
                    ui.label("무선 호스트를 중지하고 선택한 기기에 USB로 연결합니다.");
                    ui.horizontal(|ui| {
                        if ui.button("취소").clicked() {
                            self.confirm_usb_switch = false;
                            self.switch_action = None;
                        }
                        if ui.button("중지하고 USB 연결").clicked() {
                            self.confirm_usb_switch = false;
                            if let Some(action) = self.switch_action.take() {
                                let still_present = matches!(
                                    &self.usb.probe,
                                    Some(Ok(UsbProbe::Ready(devices))) if devices.contains(action.device())
                                );
                                if still_present {
                                    self.start_usb_action(action, false);
                                } else {
                                    self.error_notice = Some("선택한 USB 기기를 다시 확인하세요.".into());
                                }
                            } else {
                                self.error_notice = Some("선택한 USB 기기를 다시 확인하세요.".into());
                            }
                        }
                    });
                });
        }
        if self.confirm_settings_restart {
            if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
                self.confirm_settings_restart = false;
            }
            egui::Modal::new(egui::Id::unique("confirm_settings_restart")).show(&ctx, |ui| {
                ui.heading("설정 적용 확인");
                ui.label("저장 후 무선 호스트가 재시작되며 현재 연결이 끊어집니다.");
                ui.horizontal(|ui| {
                    if ui.button("취소").clicked() {
                        self.confirm_settings_restart = false;
                    }
                    if ui.button("저장하고 재시작").clicked() {
                        self.confirm_settings_restart = false;
                        self.restart_with_settings();
                    }
                });
            });
        }
        let p = self.palette();
        self.settings_open = self.active_tab == NavTab::Settings;

        egui::Frame::central_panel(ui.style())
            .fill(p.canvas)
            .inner_margin(egui::Margin::symmetric(20, 18))
            .show(ui, |ui| {
                // Clean single-row header
                ui.horizontal(|ui| {
                    let logo = self.logo.get_or_insert_with(|| {
                        ctx.load_texture(
                            "StrokeSpan",
                            egui::ColorImage::from_rgba_unmultiplied(
                                [64, 64],
                                include_bytes!("../assets/tray-icon-64.rgba"),
                            ),
                            egui::TextureOptions::LINEAR,
                        )
                    });
                    ui.image((logo.id(), vec2(28.0, 28.0)));
                    ui.label(RichText::new("StrokeSpan").size(18.0).strong().color(p.ink));
                    ui.label(
                        RichText::new(concat!("v", env!("CARGO_PKG_VERSION")))
                            .size(12.0)
                            .color(p.muted),
                    );
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.button("종료").clicked() {
                            self.shutdown_and_quit(&ctx);
                        }
                        if self.tray.is_some()
                            && ui
                                .button(if self.lang_en { "Tray" } else { "트레이" })
                                .clicked()
                        {
                            ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
                        }
                        let theme_btn = match (self.lang_en, self.dark_mode) {
                            (true, true) => "Light",
                            (true, false) => "Dark",
                            (false, true) => "라이트",
                            (false, false) => "다크",
                        };
                        if ui.button(theme_btn).clicked() {
                            self.dark_mode = !self.dark_mode;
                            apply_theme(&ctx, self.dark_mode);
                        }
                        let lang_btn = if self.lang_en { "한국어" } else { "EN" };
                        if ui.button(lang_btn).clicked() {
                            self.lang_en = !self.lang_en;
                        }
                    });
                });

                ui.add_space(10.0);

                // Pixel-exact 3-tab segmented control using egui::Ui::columns(3)
                egui::Frame::NONE
                    .fill(p.sidebar)
                    .stroke(Stroke::new(1.0, p.line))
                    .corner_radius(8)
                    .inner_margin(4)
                    .show(ui, |ui| {
                        let usb_live = self.usb.worker.is_some();
                        let wifi_live = self.running.is_some();
                        let tabs = [
                            (
                                NavTab::Usb,
                                match (self.lang_en, usb_live) {
                                    (true, true) => "● USB",
                                    (true, false) => "USB",
                                    (false, true) => "● USB 유선",
                                    (false, false) => "USB 유선",
                                },
                                true,
                            ),
                            (
                                NavTab::Wireless,
                                match (self.lang_en, wifi_live) {
                                    (true, true) => "● Wi-Fi",
                                    (true, false) => "Wi-Fi",
                                    (false, true) => "● 무선 (Wi-Fi)",
                                    (false, false) => "무선 (Wi-Fi)",
                                },
                                true,
                            ),
                            (
                                NavTab::Settings,
                                if self.lang_en { "Settings" } else { "설정" },
                                self.usb.worker.is_none(),
                            ),
                        ];
                        ui.columns(3, |cols| {
                            for (idx, (tab, label, enabled)) in tabs.into_iter().enumerate() {
                                let selected = self.active_tab == tab;
                                let text_color = if selected { p.accent } else { p.ink };
                                let btn = egui::Button::new(
                                    RichText::new(label).size(13.5).strong().color(text_color),
                                )
                                .fill(if selected {
                                    p.surface
                                } else {
                                    Color32::TRANSPARENT
                                })
                                .stroke(if selected {
                                    Stroke::new(1.0, p.line)
                                } else {
                                    Stroke::NONE
                                })
                                .corner_radius(6)
                                .min_size(vec2(cols[idx].available_width(), 32.0));
                                if cols[idx].add_enabled(enabled, btn).clicked() {
                                    if self.active_tab == NavTab::Settings
                                        && tab != NavTab::Settings
                                    {
                                        self.profile = self.saved_profile.clone();
                                        self.listen_ip_input =
                                            self.profile.listen_ip.clone().unwrap_or_default();
                                    }
                                    self.active_tab = tab;
                                    self.settings_open = tab == NavTab::Settings;
                                }
                            }
                        });
                    });

                ui.add_space(12.0);

                // Main scrollable workspace (single focused view, zero clipping)
                egui::ScrollArea::vertical()
                    .id_salt(self.active_tab as u8)
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        let mut clear_error = false;
                        let mut clear_notice = false;
                        if let Some(err) = self.error_notice.clone() {
                            egui::Frame::NONE
                                .fill(p.inset)
                                .stroke(Stroke::new(1.0, p.warn))
                                .corner_radius(8)
                                .inner_margin(10)
                                .show(ui, |ui| {
                                    ui.set_min_width(ui.available_width());
                                    ui.horizontal(|ui| {
                                        ui.colored_label(p.warn, err);
                                        ui.with_layout(
                                            egui::Layout::right_to_left(egui::Align::Center),
                                            |ui| {
                                                if ui
                                                    .small_button(tr(self.lang_en, "닫기", "Close"))
                                                    .clicked()
                                                {
                                                    clear_error = true;
                                                }
                                            },
                                        );
                                    });
                                });
                            ui.add_space(10.0);
                        } else if let Some(notice) = self.status_notice.clone() {
                            egui::Frame::NONE
                                .fill(p.inset)
                                .stroke(Stroke::new(1.0, p.line))
                                .corner_radius(8)
                                .inner_margin(egui::Margin::symmetric(10, 7))
                                .show(ui, |ui| {
                                    ui.set_min_width(ui.available_width());
                                    ui.horizontal(|ui| {
                                        ui.label(RichText::new(notice).size(12.5).color(p.muted));
                                        ui.with_layout(
                                            egui::Layout::right_to_left(egui::Align::Center),
                                            |ui| {
                                                if ui
                                                    .small_button(tr(self.lang_en, "닫기", "Close"))
                                                    .clicked()
                                                {
                                                    clear_notice = true;
                                                }
                                            },
                                        );
                                    });
                                });
                            ui.add_space(14.0);
                        }
                        if clear_error {
                            self.error_notice = None;
                        }
                        if clear_notice {
                            self.status_notice = None;
                        }

                        match self.active_tab {
                            NavTab::Usb => {
                                card_with(p).show(ui, |ui| self.usb_card(ui));
                            }
                            NavTab::Wireless => {
                                card_with(p).show(ui, |ui| self.network(ui));
                                if self.usb.worker.is_none() {
                                    ui.add_space(16.0);
                                    self.account(ui);
                                }
                            }
                            NavTab::Settings => {
                                self.settings(ui);
                            }
                        }
                    });
            });
    }
}

impl StrokeSpanApp {
    fn palette(&self) -> Palette {
        if self.dark_mode {
            Palette::dark()
        } else {
            Palette::light()
        }
    }

    fn network(&mut self, ui: &mut egui::Ui) {
        let p = self.palette();
        let (label, color) = phase_label_and_color(&self.snapshot.phase, self.lang_en);
        section_title(
            ui,
            tr(self.lang_en, "무선 연결", "Wi-Fi Connection"),
            label,
            color,
        );
        let address = display_address(
            self.running
                .as_ref()
                .and(self.snapshot.listen_addr.as_deref()),
            self.running.is_some() || (self.busy && self.usb.worker.is_none()),
            &self.saved_profile,
            self.detected_ip,
        );
        let ip = address.ip;
        let port = address.port;
        egui::Frame::NONE
            .fill(p.inset)
            .stroke(Stroke::new(1.0, p.line))
            .inner_margin(12)
            .corner_radius(9)
            .show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 3.0;
                        ui.weak(match address.source {
                            AddressSource::Live => tr(self.lang_en, "내부 IPv4 · 사용 중", "Local IPv4 · Active"),
                            AddressSource::Configured => tr(self.lang_en, "내부 IPv4 · 설정값", "Local IPv4 · Configured"),
                            AddressSource::Detected => tr(self.lang_en, "내부 IPv4 · 자동 감지", "Local IPv4 · Detected"),
                            AddressSource::Checking => tr(self.lang_en, "내부 IPv4 · 확인 중", "Local IPv4 · Checking"),
                            AddressSource::Unavailable => tr(self.lang_en, "내부 IPv4 · 미설정", "Local IPv4 · Unset"),
                        });
                        ui.label(
                            RichText::new(ip.map_or_else(
                                || tr(self.lang_en, "미설정", "Unset").into(),
                                |a| a.to_string(),
                            ))
                                .monospace()
                                .size(17.0),
                        );
                    });
                    ui.add_space(12.0);
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 3.0;
                        ui.weak(tr(self.lang_en, "TCP 포트", "TCP Port"));
                        ui.label(RichText::new(port.to_string()).monospace().size(17.0));
                    });
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui
                            .add_enabled(
                                ip.is_some(),
                                egui::Button::new(tr(self.lang_en, "주소 복사", "Copy Address")),
                            )
                            .on_hover_text(tr(self.lang_en, "IPv4:포트 복사", "Copy IPv4:Port"))
                            .clicked()
                            && let Some(ip) = ip
                        {
                            ui.ctx().copy_text(format!("{ip}:{port}"));
                            self.status_notice = Some(format!("{ip}:{port} 복사 완료"));
                        }
                        if ui
                            .button(tr(self.lang_en, "방화벽 허용 복사", "Copy Firewall Cmd"))
                            .on_hover_text(tr(
                                self.lang_en,
                                "관리자 PowerShell용 인바운드 허용 명령 복사",
                                "Copy elevated PowerShell rule command",
                            ))
                            .clicked()
                        {
                            let cmd = format!(
                                "New-NetFirewallRule -DisplayName \"StrokeSpan TCP {port}\" -Direction Inbound -Action Allow -Protocol TCP -LocalPort {port} -Profile Any"
                            );
                            ui.ctx().copy_text(cmd);
                            self.status_notice = Some(format!(
                                "관리자 PowerShell 방화벽 명령(TCP {port})을 복사했습니다."
                            ));
                        }
                    });
                });
            });
        ui.weak(address_hint(ip));
        if self.usb.worker.is_some() {
            return;
        }
        ui.horizontal_wrapped(|ui| {
            if self.running.is_some() {
                if ui
                    .add_enabled(!self.busy, egui::Button::new("무선 호스트 중지"))
                    .clicked()
                {
                    self.stop_host();
                }
            } else if matches!(self.setup, SetupView::None)
                && ui
                    .add_enabled(!self.busy, primary("무선 호스트 시작"))
                    .clicked()
            {
                self.start_saved_host();
            }
            if matches!(self.setup, SetupView::None)
                && ui
                    .add_enabled(!self.busy, egui::Button::new("계정 변경"))
                    .clicked()
            {
                self.setup = SetupView::Credentials;
            }
        });
    }

    fn account(&mut self, ui: &mut egui::Ui) {
        // Pending Approval Card
        if let HostPhase::PendingApproval {
            code,
            expires_at_unix,
        } = self.snapshot.phase.clone()
        {
            card_with(self.palette()).show(ui, |ui| {
                ui.label(egui::RichText::new("최초 기기 승인 필요").strong());
                ui.label("iPad 앱의 계정 화면에서 아래 6자리 코드를 입력해 이 PC를 승인하세요.");
                ui.add_space(6.0);
                if code.is_empty() {
                    ui.label("승인 코드를 가져오려면 아래 버튼을 누르세요.");
                } else {
                    let remaining = expires_at_unix.saturating_sub(unix_now());
                    ui.horizontal(|ui| {
                        ui.label(egui::RichText::new(&code).size(28.0).monospace().strong());
                        if ui
                            .add_enabled(remaining > 0, egui::Button::new("복사"))
                            .clicked()
                        {
                            ui.ctx().copy_text(code.clone());
                            self.status_notice =
                                Some("승인 코드를 클립보드에 복사했습니다.".into());
                        }
                    });
                    ui.label(
                        egui::RichText::new(format!("남은 시간: {remaining}초"))
                            .small()
                            .weak(),
                    );
                    if remaining == 0 {
                        ui.colored_label(WARN, "승인 코드가 만료되었습니다. 새 코드를 요청하세요.");
                    }
                }
                ui.add_space(6.0);
                if ui
                    .add_enabled(!self.busy, egui::Button::new("새 승인 코드 받기"))
                    .clicked()
                {
                    self.renew_approval_code();
                }
            });
            ui.add_space(16.0);
        }

        // Setup / Login or Device Selection
        let mut take_session_to_register: Option<AccountSession> = None;
        let mut take_session_to_cancel: Option<AccountSession> = None;
        match &self.setup {
            SetupView::Credentials => {
                card_with(self.palette())

                            .show(ui, |ui| {
                                let p = self.palette();
                                ui.label(egui::RichText::new(if self.signup_mode {
                                    "센터 회원가입 및 PC 등록"
                                } else {
                                    "센터 계정 로그인 및 PC 등록"
                                }).strong());
                                ui.add_space(4.0);
                                egui::Frame::NONE
                                    .fill(p.sidebar)
                                    .stroke(Stroke::new(1.0, p.line))
                                    .corner_radius(7)
                                    .inner_margin(3)
                                    .show(ui, |ui| {
                                        ui.columns(2, |cols| {
                                            for (idx, (is_signup, label)) in
                                                [(false, "로그인"), (true, "회원가입")].into_iter().enumerate()
                                            {
                                                let selected = self.signup_mode == is_signup;
                                                let btn = egui::Button::new(
                                                    RichText::new(label)
                                                        .size(13.0)
                                                        .strong()
                                                        .color(if selected { p.accent } else { p.ink }),
                                                )
                                                .fill(if selected { p.surface } else { Color32::TRANSPARENT })
                                                .stroke(if selected { Stroke::new(1.0, p.line) } else { Stroke::NONE })
                                                .corner_radius(5)
                                                .min_size(vec2(cols[idx].available_width(), 28.0));
                                                if cols[idx].add(btn).clicked() {
                                                    self.signup_mode = is_signup;
                                                    self.password_confirm_input.clear();
                                                    self.error_notice = None;
                                                }
                                            }
                                        });
                                    });
                                ui.label(
                                    egui::RichText::new("비밀번호는 저장되지 않으며 요청 후 즉시 메모리에서 삭제됩니다.")
                                        .small()
                                        .weak(),
                                );
                                ui.add_space(6.0);
                                egui::Grid::new("login_grid")
                                    .num_columns(2)
                                    .spacing([10.0, 6.0])
                                    .show(ui, |ui| {
                                        ui.label("센터 주소");
                                        ui.text_edit_singleline(&mut self.profile.center_origin);
                                        ui.end_row();

                                        ui.label("계정");
                                        ui.text_edit_singleline(&mut self.profile.account);
                                        ui.end_row();

                                        ui.label(if self.signup_mode { "비밀번호 (8자 이상)" } else { "비밀번호" });
                                        ui.add(
                                            egui::TextEdit::singleline(&mut self.password_input)
                                                .password(true),
                                        );
                                        ui.end_row();

                                        if self.signup_mode {
                                            ui.label("비밀번호 확인");
                                            ui.add(
                                                egui::TextEdit::singleline(&mut self.password_confirm_input)
                                                    .password(true),
                                            );
                                            ui.end_row();
                                        }

                                        ui.label("PC 이름");
                                        ui.text_edit_singleline(&mut self.profile.device_name);
                                        ui.end_row();

                                        ui.label("LAN IPv4");
                                        ui.horizontal(|ui| {
                                            ui.add(egui::TextEdit::singleline(&mut self.listen_ip_input).hint_text("자동 감지"));
                                            if ui.button("자동 감지").clicked() {
                                                if let Some(ip) = detect_lan_ipv4() {
                                                    self.detected_ip = Some(ip);
                                                    self.listen_ip_input.clear();
                                                    self.error_notice = None;
                                                } else {
                                                    self.error_notice = Some(
                                                        "LAN IPv4를 자동 감지하지 못했습니다. PC의 내부 IP를 직접 입력하세요.".into(),
                                                    );
                                                }
                                            }
                                        });
                                        ui.end_row();
                                    });
                                ui.add_space(8.0);
                                let action_label = if self.signup_mode {
                                    "회원가입 및 기기 등록"
                                } else {
                                    "로그인하여 기기 확인"
                                };
                                if ui
                                    .add_enabled(!self.busy, primary(action_label))
                                    .clicked()
                                {
                                    if self.signup_mode {
                                        self.begin_signup();
                                    } else {
                                        self.begin_login();
                                    }
                                }
                            });
                ui.add_space(16.0);
            }
            SetupView::SelectDevice(session) => {
                card_with(self.palette())

                            .show(ui, |ui| {
                                ui.label(egui::RichText::new("등록 방식 선택").strong());
                                ui.label("기존 등록을 이어받거나 새 PC로 등록할 수 있습니다. 이름·IP만으로 자동 병합하지 않습니다.");
                                ui.add_space(6.0);
                                ui.radio_value(
                                    &mut self.selected_existing_host,
                                    None,
                                    "새 PC로 등록",
                                );
                                for dev in &session.devices {
                                    let tag = if dev.legacy {
                                        "구버전 등록"
                                    } else if dev.online {
                                        "온라인"
                                    } else {
                                        "오프라인"
                                    };
                                    ui.radio_value(
                                        &mut self.selected_existing_host,
                                        Some(dev.id.clone()),
                                        format!("기존 기기 이어받기: {} ({})", dev.name, tag),
                                    );
                                }
                                ui.add_space(8.0);
                                ui.horizontal(|ui| {
                                    if ui
                                        .add_enabled(!self.busy, primary("등록하고 시작"))
                                        .clicked()
                                    {
                                        take_session_to_register = Some(session.clone());
                                    }
                                    if ui.button("취소").clicked() {
                                        take_session_to_cancel = Some(session.clone());
                                    }
                                });
                            });
                ui.add_space(16.0);
            }
            SetupView::None => {}
        }
        if let Some(session) = take_session_to_register {
            self.complete_registration(session);
        } else if let Some(session) = take_session_to_cancel {
            self.cancel_device_selection(session);
        }
    }
    fn settings(&mut self, ui: &mut egui::Ui) {
        card_with(self.palette()).show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.label(RichText::new("PC 및 화면 설정").size(18.0).strong());
            ui.add_space(6.0);
            let p = self.palette();
            ui.label(RichText::new("화질 · 성능 프리셋").size(13.0).strong());
            egui::Frame::NONE
                .fill(p.sidebar)
                .stroke(Stroke::new(1.0, p.line))
                .corner_radius(8)
                .inner_margin(4)
                .show(ui, |ui| {
                    ui.columns(4, |cols| {
                        for (idx, preset) in QualityPreset::ALL.into_iter().enumerate() {
                            let selected = self.profile.quality_preset == preset;
                            let btn = egui::Button::new(
                                RichText::new(preset.label())
                                    .size(13.0)
                                    .strong()
                                    .color(if selected { p.accent } else { p.ink }),
                            )
                            .fill(if selected {
                                p.surface
                            } else {
                                Color32::TRANSPARENT
                            })
                            .stroke(if selected {
                                Stroke::new(1.0, p.line)
                            } else {
                                Stroke::NONE
                            })
                            .corner_radius(6)
                            .min_size(vec2(cols[idx].available_width(), 30.0));
                            if cols[idx].add(btn).clicked() {
                                preset.apply_to(&mut self.profile);
                            }
                        }
                    });
                });
            ui.label(
                RichText::new(self.profile.quality_preset.summary())
                    .size(12.0)
                    .color(p.muted),
            );
            ui.add_space(8.0);
            egui::Grid::new("settings_grid")
                .num_columns(2)
                .spacing([10.0, 6.0])
                .show(ui, |ui| {
                    ui.label("PC 이름");
                    ui.text_edit_singleline(&mut self.profile.device_name);
                    ui.end_row();

                    ui.label("모니터");
                    let current_label = self
                        .monitors
                        .get(self.profile.monitor_index)
                        .map(|m| {
                            let (w, h) = m.rect.size();
                            let p = if m.primary { " (주 모니터)" } else { "" };
                            format!(
                                "모니터 {}: {}×{}{}",
                                self.profile.monitor_index + 1,
                                w,
                                h,
                                p
                            )
                        })
                        .unwrap_or_else(|| "기본 모니터".into());
                    egui::ComboBox::from_id_salt("monitor_select")
                        .selected_text(current_label)
                        .show_ui(ui, |ui| {
                            for (idx, m) in self.monitors.iter().enumerate() {
                                let (w, h) = m.rect.size();
                                let p = if m.primary { " (주 모니터)" } else { "" };
                                ui.selectable_value(
                                    &mut self.profile.monitor_index,
                                    idx,
                                    format!("모니터 {}: {}×{}{}", idx + 1, w, h, p),
                                );
                            }
                        });
                    ui.end_row();

                    ui.label("내부 IPv4");
                    ui.horizontal(|ui| {
                        ui.add(
                            egui::TextEdit::singleline(&mut self.listen_ip_input)
                                .hint_text("자동 감지"),
                        );
                        if ui.button("재감지").clicked()
                            && let Some(ip) = detect_lan_ipv4()
                        {
                            self.detected_ip = Some(ip);
                            self.listen_ip_input.clear();
                        }
                    });
                    ui.end_row();

                    ui.label("TCP 포트");
                    ui.add(egui::DragValue::new(&mut self.profile.listen_port).range(1..=65535));
                    ui.end_row();
                    ui.label("최대 FPS");
                    ui.add(egui::Slider::new(&mut self.profile.fps, MIN_FPS..=MAX_FPS));
                    ui.end_row();

                    ui.label("긴 변 (px)");
                    ui.add(
                        egui::Slider::new(&mut self.profile.max_dim, MIN_MAX_DIM..=MAX_MAX_DIM)
                            .step_by(64.0),
                    );
                    ui.end_row();

                    ui.label("JPEG 품질");
                    ui.add(egui::Slider::new(
                        &mut self.profile.jpeg_quality,
                        MIN_JPEG_QUALITY..=MAX_JPEG_QUALITY,
                    ));
                    ui.end_row();

                    ui.label("오디오 미러링");
                    ui.checkbox(
                        &mut self.profile.audio_mirror,
                        "PC 시스템 소리를 iPad로 실시간 전달 (WASAPI)",
                    );
                    ui.end_row();

                    ui.label("iPad 마이크 입력");
                    ui.vertical(|ui| {
                        ui.checkbox(
                            &mut self.profile.mic_input_enabled,
                            "iPad 마이크를 PC 입력으로 전달 (VB-CABLE)",
                        );
                        if self.profile.mic_input_enabled {
                            ui.horizontal(|ui| {
                                let selected_label = self
                                    .profile
                                    .mic_output_device
                                    .as_deref()
                                    .filter(|s| !s.trim().is_empty())
                                    .unwrap_or("자동 (VB-CABLE 감지)");
                                egui::ComboBox::from_id_salt("mic_output_device_combo")
                                    .selected_text(selected_label)
                                    .width(240.0)
                                    .show_ui(ui, |ui| {
                                        ui.selectable_value(
                                            &mut self.profile.mic_output_device,
                                            None,
                                            "자동 (VB-CABLE 감지)",
                                        );
                                        for dev in &self.mic_devices {
                                            let label = if dev.is_virtual_cable {
                                                format!("{} [가상 케이블]", dev.name)
                                            } else {
                                                dev.name.clone()
                                            };
                                            ui.selectable_value(
                                                &mut self.profile.mic_output_device,
                                                Some(dev.name.clone()),
                                                label,
                                            );
                                        }
                                    });
                                if ui.small_button("새로고침").clicked() {
                                    self.mic_devices =
                                        pencil_display::audio::list_mic_output_devices();
                                }
                            });
                            match pencil_display::audio::select_mic_output_name(
                                &self.mic_devices,
                                self.profile.mic_output_device.as_deref(),
                            ) {
                                pencil_display::audio::MicSelection::Selected(name) => {
                                    ui.label(
                                        egui::RichText::new(format!(
                                            "준비됨: {name} · 녹음 앱에서 'CABLE Output' 선택"
                                        ))
                                        .small()
                                        .color(self.palette().accent),
                                    );
                                }
                                pencil_display::audio::MicSelection::BlockedDefaultOutput(name) => {
                                    ui.label(
                                        egui::RichText::new(format!(
                                            "에코 방지 차단: '{name}'이 Windows 기본 출력 장치입니다. 기본 스피커를 원래 장치로 되돌리세요."
                                        ))
                                        .small()
                                        .color(self.palette().warn),
                                    );
                                }
                                pencil_display::audio::MicSelection::NotFound => {
                                    ui.label(
                                        egui::RichText::new(
                                            "VB-CABLE 미감지 (선택 기능 · 미설치 시 화면/펜/PC 오디오만 동작)",
                                        )
                                        .small()
                                        .weak(),
                                    );
                                }
                            }
                        }
                    });
                    ui.end_row();

                    ui.label("창 닫기 동작");
                    ui.checkbox(
                        &mut self.profile.minimize_to_tray,
                        "닫기 시 트레이로 숨기기",
                    );
                    ui.end_row();
                });

            let desired = AppliedSettings {
                monitor_index: self.profile.monitor_index,
                fps: self.profile.fps,
                max_dim: self.profile.max_dim,
                jpeg_quality: self.profile.jpeg_quality,
            };
            let applied_matches = self.snapshot.applied_settings.as_ref() == Some(&desired);
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                if ui
                    .add_enabled(!self.busy, primary("저장 및 적용"))
                    .clicked()
                {
                    if self.running.is_some() {
                        self.confirm_settings_restart = true;
                    } else {
                        self.restart_with_settings();
                    }
                }
                if self.running.is_some() {
                    if applied_matches {
                        ui.label(egui::RichText::new("화면 설정 적용됨").small().weak());
                    } else {
                        ui.label(egui::RichText::new("저장하면 호스트를 재시작합니다").small());
                    }
                }
            });
        });

        ui.add_space(16.0);

        if matches!(self.setup, SetupView::None) {
            card_with(self.palette()).show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                ui.strong(format!("연결 계정  ·  {}", self.profile.account));
                ui.weak(&self.profile.center_origin);
                if ui
                    .add_enabled(!self.busy, egui::Button::new("다시 로그인 / 기기 재등록"))
                    .clicked()
                {
                    self.setup = SetupView::Credentials;
                    self.active_tab = NavTab::Wireless;
                    self.settings_open = false;
                }
            });
        }
    }
}

pub fn run() -> Result<()> {
    // Detach console window when launched by double-click without CLI arguments.
    unsafe {
        FreeConsole();
    }

    let Some(single_instance) = acquire_single_instance()? else {
        return Ok(());
    };

    let rt = Arc::new(
        tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .context("create async runtime")?,
    );

    let window_icon = egui::IconData {
        rgba: include_bytes!("../assets/tray-icon-64.rgba").to_vec(),
        width: 64,
        height: 64,
    };
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([560.0, 620.0])
            .with_min_inner_size([480.0, 440.0])
            .with_icon(Arc::new(window_icon)),
        ..Default::default()
    };

    let app = StrokeSpanApp::new(rt, single_instance)?;
    eframe::run_native(
        concat!("StrokeSpan Host v", env!("CARGO_PKG_VERSION")),
        options,
        Box::new(|cc| {
            apply_theme(&cc.egui_ctx, false);
            Ok(Box::new(app))
        }),
    )
    .map_err(|err| anyhow::anyhow!("GUI exited with error: {err}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::Ipv4Addr;

    fn device(id: u64) -> UsbDevice {
        UsbDevice {
            device_id: id,
            serial: format!("serial-{id}"),
            product_id: None,
        }
    }

    #[test]
    fn usb_selection_keeps_code_on_reorder_and_clears_it_on_change() {
        let (a, b) = (device(1), device(2));
        let mut panel = UsbPanel::default();
        panel.update(Ok(UsbProbe::Ready(vec![a.clone()])));
        panel.code = "a".repeat(32);
        panel.update(Ok(UsbProbe::Ready(vec![b.clone(), a.clone()])));
        assert_eq!(panel.selected, Some(a.clone()));
        assert_eq!(panel.code.len(), 32);
        panel.update(Err("temporary failure".into()));
        assert_eq!(panel.selected, Some(a));
        assert_eq!(panel.code.len(), 32);
        panel.select(Some(b));
        assert!(panel.code.is_empty());
        panel.update(Ok(UsbProbe::Ready(vec![])));
        assert!(panel.selected.is_none());
    }

    #[test]
    fn usb_multiple_initial_devices_require_explicit_selection() {
        let mut panel = UsbPanel::default();
        panel.update(Ok(UsbProbe::Ready(vec![device(1), device(2)])));
        assert!(panel.selected.is_none());
    }

    #[test]
    fn usb_v2_pair_code_requires_six_ascii_digits_and_keeps_leading_zeros() {
        assert!(valid_pair_code("000000"));
        assert!(valid_pair_code("004219"));
        assert!(valid_pair_code("987654"));
        for value in ["00421", "0042190", "00421a", "00421 ", "００４２１９"] {
            assert!(!valid_pair_code(value));
        }
    }

    #[test]
    fn address_uses_live_pair_or_saved_pair_without_mixing() {
        let profile = Profile {
            listen_ip: Some("192.168.0.90".into()),
            listen_port: 51000,
            ..Default::default()
        };
        let live = display_address(Some("192.168.0.24:45902"), true, &profile, None);
        assert_eq!(
            live,
            DisplayAddress {
                source: AddressSource::Live,
                ip: Some(Ipv4Addr::new(192, 168, 0, 24)),
                port: 45902
            }
        );
        let saved = display_address(None, false, &profile, None);
        assert_eq!(saved.ip, Some(Ipv4Addr::new(192, 168, 0, 90)));
        assert_eq!(saved.port, 51000);
        for bad in [
            None,
            Some("invalid"),
            Some("0.0.0.0:45902"),
            Some("[::1]:45902"),
        ] {
            assert_eq!(display_address(bad, true, &profile, None).ip, None);
        }
    }

    #[test]
    fn address_auto_detection_and_special_ranges_are_distinguished() {
        let profile = Profile::default();
        let detected = Ipv4Addr::new(192, 168, 1, 7);
        assert_eq!(
            display_address(None, false, &profile, Some(detected)).source,
            AddressSource::Detected
        );
        assert_eq!(
            display_address(None, false, &profile, None).source,
            AddressSource::Unavailable
        );
        assert!(address_hint(Some(Ipv4Addr::LOCALHOST)).contains("이 PC"));
        assert!(address_hint(Some(Ipv4Addr::new(169, 254, 1, 2))).contains("링크"));
        assert!(address_hint(Some(Ipv4Addr::new(100, 64, 1, 2))).contains("공유 주소"));
    }
}
