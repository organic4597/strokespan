use std::path::PathBuf;
use std::sync::{Arc, mpsc};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result};
use eframe::egui;
use pencil_display::desktop::{self, Monitor};
use pencil_display::host_runtime::{
    AppliedSettings, DEFAULT_HEARTBEAT_INTERVAL, HostSnapshot, RunningHost, build_http_client,
    detect_lan_ipv4,
};
use pencil_display::identity::{self, Identity};
use pencil_display::profile::{
    HostPhase, MAX_FPS, MAX_JPEG_QUALITY, MAX_MAX_DIM, MIN_FPS, MIN_JPEG_QUALITY, MIN_MAX_DIM,
    Profile, normalize_origin, validate_listen_ip,
};
use pencil_display::registration::{self, AccountSession};
use pencil_display::usb::{self, UsbDevice, UsbProbe};
use pencil_display::usb_runtime::{RunningUsbSession, UsbPhase, valid_token};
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
    UsbProbed(Result<UsbProbe, String>),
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

#[derive(Default)]
struct UsbPanel {
    probe: Option<Result<UsbProbe, String>>,
    selected: Option<UsbDevice>,
    code: String,
    phase: UsbPhase,
    cancel: Option<oneshot::Sender<()>>,
    worker: Option<tokio::task::JoinHandle<()>>,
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
            _ => None,
        };
        self.select(selected);
        self.probe = Some(result);
    }

    fn cancel(&mut self) {
        if let Some(cancel) = self.cancel.take() {
            let _ = cancel.send(());
        }
    }
}

struct StrokeSpanApp {
    usb: UsbPanel,
    rt: Arc<tokio::runtime::Runtime>,
    data_dir: PathBuf,
    profile: Profile,
    monitors: Vec<Monitor>,
    running: Option<RunningHost>,
    snapshot: HostSnapshot,
    events_tx: mpsc::Sender<WorkerEvent>,
    events_rx: mpsc::Receiver<WorkerEvent>,
    busy: bool,
    status_notice: Option<String>,
    error_notice: Option<String>,
    setup: SetupView,
    password_input: String,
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
        let data_dir = identity::default_dir()?;

        let mut error_notice = None;
        let mut profile = match Profile::load(&data_dir) {
            Ok(Some(p)) => p,
            Ok(None) => Profile {
                device_name: default_device_name(),
                ..Default::default()
            },
            Err(err) => {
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

        let detected_ip = detect_lan_ipv4().map(|ip| ip.to_string());
        let listen_ip_input = profile
            .listen_ip
            .clone()
            .filter(|s| !s.trim().is_empty())
            .or(detected_ip)
            .unwrap_or_default();

        let has_saved_identity = match Identity::load(&data_dir) {
            Ok(Some(_)) => true,
            Ok(None) => false,
            Err(err) => {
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

        let mut app = Self {
            usb: UsbPanel::default(),
            rt,
            data_dir,
            profile,
            monitors,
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
        self.monitors
            .get(self.profile.monitor_index)
            .or_else(|| self.monitors.first())
    }

    fn make_backend(&self) -> Arc<DesktopBackend> {
        Arc::new(DesktopBackend {
            max_edge: self.profile.max_dim as u16,
            quality: self.profile.jpeg_quality,
            layered: false,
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
        if self.busy || self.running.is_some() {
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
        let _ = self.profile.save(&self.data_dir);
        self.busy = true;
        self.error_notice = None;
        self.status_notice = Some("호스트를 시작하는 중...".into());
        self.snapshot.phase = HostPhase::Preparing;

        let dir = self.data_dir.clone();
        let profile = self.profile.clone();
        let backend = self.make_backend();
        let tx = self.events_tx.clone();
        self.rt.spawn(async move {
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
        self.status_notice = Some("호스트를 중지하는 중...".into());
        let tx = self.events_tx.clone();
        self.rt.spawn(async move {
            host.stop().await;
            let _ = tx.send(WorkerEvent::Stopped);
        });
    }

    fn restart_with_settings(&mut self) {
        if let Err(err) = self.sync_profile_listen_ip() {
            self.error_notice = Some(err.to_string());
            return;
        }
        if let Err(err) = self.profile.save(&self.data_dir) {
            self.error_notice = Some(format!("설정 저장 실패: {err}"));
            return;
        }
        if let Some(host) = self.running.take() {
            let Some(monitor) = self.selected_monitor().cloned() else {
                self.error_notice = Some("사용 가능한 모니터를 찾지 못했습니다.".into());
                return;
            };
            self.busy = true;
            self.error_notice = None;
            self.status_notice = Some("설정을 적용하기 위해 호스트를 재시작하는 중...".into());
            self.snapshot.phase = HostPhase::Preparing;

            let dir = self.data_dir.clone();
            let profile = self.profile.clone();
            let backend = self.make_backend();
            let tx = self.events_tx.clone();
            self.rt.spawn(async move {
                host.stop().await;
                match RunningHost::start_saved(
                    &dir,
                    &profile,
                    backend,
                    monitor.rect,
                    DEFAULT_HEARTBEAT_INTERVAL,
                )
                .await
                {
                    Ok(restarted) => {
                        let _ = tx.send(WorkerEvent::Started(Box::new(restarted)));
                    }
                    Err(err) => {
                        let _ = tx.send(WorkerEvent::Error(err.to_string()));
                    }
                }
            });
        } else {
            self.status_notice = Some("설정을 저장했습니다. 호스트 시작 시 적용됩니다.".into());
        }
    }

    fn begin_login(&mut self) {
        if self.busy {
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
        if self.busy {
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
        let _ = self.profile.save(&self.data_dir);
        let existing_running = self.running.take();
        let dir = self.data_dir.clone();
        let profile = self.profile.clone();
        let backend = self.make_backend();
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

    fn start_usb(&mut self) {
        let Some(device) = self.usb.selected.clone() else {
            return;
        };
        if self.busy || !valid_token(&self.usb.code) {
            return;
        }
        let Some(display) = self.selected_monitor().map(|m| m.rect) else {
            self.error_notice = Some("사용 가능한 모니터가 없습니다.".into());
            return;
        };
        let backend = self.make_backend();
        let interval = Duration::from_secs(1) / self.profile.fps.max(1);
        let token = std::mem::take(&mut self.usb.code);
        let host = self.running.take();
        let tx = self.events_tx.clone();
        let (cancel, mut cancelled) = oneshot::channel();
        self.usb.cancel = Some(cancel);
        self.usb.phase = UsbPhase::Connecting;
        self.busy = true;
        self.status_notice = None;
        self.error_notice = None;
        self.snapshot = HostSnapshot::default();
        self.usb.worker = Some(self.rt.spawn(async move {
            if let Some(host) = host {
                host.stop().await;
            }
            let start = RunningUsbSession::start(
                device.device_id,
                device.serial,
                token,
                backend,
                display,
                interval,
            );
            let result = tokio::select! {
                _ = &mut cancelled => Ok(()),
                session = start => match session {
                    Ok(session) => {
                        let _ = tx.send(WorkerEvent::UsbStreaming(session.phase.clone()));
                        session.wait_or_stop(cancelled).await
                    }
                    Err(err) => Err(err),
                }
            };
            let _ = tx.send(WorkerEvent::UsbEnded(result.map_err(|e| e.to_string())));
        }));
    }

    fn usb_card(&mut self, ui: &mut egui::Ui) {
        ui.strong("유선(USB) 연결");
        match &self.usb.phase {
            UsbPhase::Connecting => {
                ui.label("USB 연결 중…");
            }
            UsbPhase::Streaming { serial } => {
                ui.label(format!("화면 공유 중 · {serial}"));
            }
            UsbPhase::Disconnected { reason } => {
                ui.label(reason);
            }
            UsbPhase::Error { message } => {
                ui.label(format!("USB 연결 종료 · {message}"));
            }
            UsbPhase::Idle => {}
        }
        if self.usb.worker.is_some() {
            if self.usb.cancel.is_none() {
                ui.label("연결을 정리하는 중…");
            } else if ui.button("USB 연결 끊기").clicked() {
                self.usb.cancel();
            }
            return;
        }
        match &self.usb.probe {
            None => {
                ui.label("USB 기기를 확인하는 중…");
            }
            Some(Err(error)) => {
                ui.label(format!("Apple 기기 조회 실패 · {error}"));
            }
            Some(Ok(UsbProbe::ServiceUnavailable)) => {
                ui.label("Apple 기기 서비스에 연결할 수 없습니다. Microsoft Store에서 Apple Devices를 설치하거나 iTunes의 Apple Mobile Device Service를 확인하세요.");
            }
            Some(Ok(UsbProbe::Ready(devices))) if devices.is_empty() => {
                ui.label("USB 기기가 없습니다. 데이터 케이블을 연결하고 iPad 잠금을 푼 뒤 ‘이 컴퓨터를 신뢰’를 허용하세요.");
            }
            Some(Ok(UsbProbe::Ready(devices))) => {
                let mut selected = self.usb.selected.clone();
                let label = |d: &UsbDevice| format!("USB #{} · {}", d.device_id, d.serial);
                egui::ComboBox::from_id_salt("usb_select")
                    .selected_text(
                        selected
                            .as_ref()
                            .map(label)
                            .unwrap_or_else(|| "기기 선택".into()),
                    )
                    .show_ui(ui, |ui| {
                        for device in devices {
                            ui.selectable_value(&mut selected, Some(device.clone()), label(device));
                        }
                    });
                self.usb.select(selected);
                ui.label("iPad에서 Listen over USB를 누르고 32자리 코드를 입력하세요.");
                ui.add(egui::TextEdit::singleline(&mut self.usb.code).password(true));
                if self.running.is_some() {
                    ui.label(
                        "연결하면 무선 호스트가 중지됩니다. 해제 후 호스트 시작으로 복구하세요.",
                    );
                }
                let ready =
                    !self.busy && self.usb.selected.is_some() && valid_token(&self.usb.code);
                if ui
                    .add_enabled(ready, egui::Button::new("USB로 연결"))
                    .clicked()
                {
                    self.start_usb();
                }
            }
        }
    }

    fn shutdown_and_quit(&mut self, ctx: &egui::Context) {
        self.quitting = true;
        self.usb.cancel();
        if let Some(worker) = self.usb.worker.take() {
            let _ = self.rt.block_on(worker);
        }
        if let Some(host) = self.running.take() {
            self.rt.block_on(host.stop());
        }
        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
    }

    fn poll_events(&mut self, ctx: &egui::Context) {
        while let Ok(ev) = self.events_rx.try_recv() {
            match ev {
                WorkerEvent::UsbProbed(result) => self.usb.update(result),
                WorkerEvent::UsbStreaming(phase) => self.usb.phase = phase,
                WorkerEvent::UsbEnded(result) => {
                    self.busy = false;
                    self.usb.worker = None;
                    self.usb.cancel = None;
                    self.usb.phase = match result {
                        Ok(()) => UsbPhase::Disconnected {
                            reason: "USB 연결이 해제되었습니다.".into(),
                        },
                        Err(message) => UsbPhase::Error { message },
                    };
                }
                WorkerEvent::Started(host) => {
                    self.busy = false;
                    self.snapshot = host.snapshot();
                    self.running = Some(*host);
                    self.setup = SetupView::None;
                    self.error_notice = None;
                    self.status_notice = Some("호스트가 실행 중입니다.".into());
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

fn phase_label_and_color(phase: &HostPhase) -> (&str, egui::Color32) {
    match phase {
        HostPhase::Stopped => ("중지됨", egui::Color32::from_rgb(110, 118, 129)),
        HostPhase::Preparing => ("준비 중", egui::Color32::from_rgb(59, 130, 246)),
        HostPhase::PendingApproval { .. } => ("승인 대기", egui::Color32::from_rgb(217, 119, 6)),
        HostPhase::WaitingForIpad => ("iPad 연결 대기", egui::Color32::from_rgb(16, 185, 129)),
        HostPhase::Connected { .. } => ("연결됨", egui::Color32::from_rgb(34, 197, 94)),
        HostPhase::RetryingNetwork { .. } => {
            ("네트워크 재시도", egui::Color32::from_rgb(234, 179, 8))
        }
        HostPhase::ReauthRequired { .. } => {
            ("다시 로그인 필요", egui::Color32::from_rgb(239, 68, 68))
        }
        HostPhase::Error { .. } => ("오류", egui::Color32::from_rgb(220, 38, 38)),
    }
}

impl eframe::App for StrokeSpanApp {
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.poll_events(ctx);
        ctx.request_repaint_after(Duration::from_millis(250));

        if ctx.input(|i| i.viewport().close_requested()) && !self.quitting {
            if self.profile.minimize_to_tray && self.tray.is_some() {
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
            } else {
                self.shutdown_and_quit(ctx);
            }
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        egui::Frame::central_panel(ui.style()).show(ui, |ui| {
            egui::ScrollArea::vertical().show(ui, |ui| {
                // Header
                ui.horizontal(|ui| {
                    ui.heading("StrokeSpan Host");
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let (label, color) = match self.usb.phase {
                            UsbPhase::Connecting => ("USB 연결 중", egui::Color32::BLUE),
                            UsbPhase::Streaming { .. } => ("USB 연결됨", egui::Color32::DARK_GREEN),
                            _ => phase_label_and_color(&self.snapshot.phase),
                        };
                        egui::Frame::NONE
                            .fill(color)
                            .corner_radius(6.0)
                            .inner_margin(egui::Margin::symmetric(10, 4))
                            .show(ui, |ui| {
                                ui.label(
                                    egui::RichText::new(label)
                                        .color(egui::Color32::WHITE)
                                        .strong(),
                                );
                            });
                    });
                });
                if let Some(addr) = &self.snapshot.listen_addr {
                    ui.label(
                        egui::RichText::new(format!("호스트 주소: {addr}"))
                            .small()
                            .weak(),
                    );
                }
                ui.separator();

                if let Some(err) = &self.error_notice {
                    egui::Frame::NONE
                        .fill(egui::Color32::from_rgb(69, 26, 26))
                        .corner_radius(6.0)
                        .inner_margin(8.0)
                        .show(ui, |ui| {
                            ui.label(egui::RichText::new(err).color(egui::Color32::from_rgb(254, 202, 202)));
                        });
                    ui.add_space(6.0);
                } else if let Some(notice) = &self.status_notice {
                    ui.label(egui::RichText::new(notice).small());
                    ui.add_space(4.0);
                }

                egui::Frame::group(ui.style()).show(ui, |ui| self.usb_card(ui));
                if self.usb.worker.is_some() {
                    if ui.button("완전 종료").clicked() {
                        self.shutdown_and_quit(&ctx);
                    }
                    return;
                }
                ui.add_space(8.0);

                // Pending Approval Card
                if let HostPhase::PendingApproval {
                    code,
                    expires_at_unix,
                } = self.snapshot.phase.clone()
                {
                    egui::Frame::group(ui.style())
                        .inner_margin(12.0)
                        .show(ui, |ui| {
                            ui.label(egui::RichText::new("최초 기기 승인 필요").strong());
                            ui.label("iPad 앱의 계정 화면에서 아래 6자리 코드를 입력해 이 PC를 승인하세요.");
                            ui.add_space(6.0);
                            if code.is_empty() {
                                ui.label("승인 코드를 가져오려면 아래 버튼을 누르세요.");
                            } else {
                                let remaining = expires_at_unix.saturating_sub(unix_now());
                                ui.horizontal(|ui| {
                                    ui.label(
                                        egui::RichText::new(&code)
                                            .size(28.0)
                                            .monospace()
                                            .strong(),
                                    );
                                    if ui.button("복사").clicked() {
                                        ctx.copy_text(code.clone());
                                        self.status_notice = Some("승인 코드를 클립보드에 복사했습니다.".into());
                                    }
                                });
                                ui.label(
                                    egui::RichText::new(format!("남은 시간: {remaining}초"))
                                        .small()
                                        .weak(),
                                );
                            }
                            ui.add_space(6.0);
                            if ui
                                .add_enabled(!self.busy, egui::Button::new("새 승인 코드 받기"))
                                .clicked()
                            {
                                self.renew_approval_code();
                            }
                        });
                    ui.add_space(8.0);
                }

                // Setup / Login or Device Selection
                let mut take_session_to_register: Option<AccountSession> = None;
                let mut take_session_to_cancel: Option<AccountSession> = None;
                match &self.setup {
                    SetupView::Credentials => {
                        egui::Frame::group(ui.style())
                            .inner_margin(12.0)
                            .show(ui, |ui| {
                                ui.label(egui::RichText::new("센터 계정 로그인 및 PC 등록").strong());
                                ui.label(
                                    egui::RichText::new("비밀번호는 저장되지 않으며 등록 요청 후 즉시 메모리에서 삭제됩니다.")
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

                                        ui.label("비밀번호");
                                        ui.add(
                                            egui::TextEdit::singleline(&mut self.password_input)
                                                .password(true),
                                        );
                                        ui.end_row();

                                        ui.label("PC 이름");
                                        ui.text_edit_singleline(&mut self.profile.device_name);
                                        ui.end_row();

                                        ui.label("LAN IPv4");
                                        ui.horizontal(|ui| {
                                            ui.text_edit_singleline(&mut self.listen_ip_input);
                                            if ui.button("자동 감지").clicked() {
                                                if let Some(ip) = detect_lan_ipv4() {
                                                    self.listen_ip_input = ip.to_string();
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
                                if ui
                                    .add_enabled(!self.busy, egui::Button::new("로그인하여 기기 확인"))
                                    .clicked()
                                {
                                    self.begin_login();
                                }
                            });
                        ui.add_space(8.0);
                    }
                    SetupView::SelectDevice(session) => {
                        egui::Frame::group(ui.style())
                            .inner_margin(12.0)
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
                                        .add_enabled(!self.busy, egui::Button::new("등록하고 시작"))
                                        .clicked()
                                    {
                                        take_session_to_register = Some(session.clone());
                                    }
                                    if ui.button("취소").clicked() {
                                        take_session_to_cancel = Some(session.clone());
                                    }
                                });
                            });
                        ui.add_space(8.0);
                    }
                    SetupView::None => {}
                }
                if let Some(session) = take_session_to_register {
                    self.complete_registration(session);
                } else if let Some(session) = take_session_to_cancel {
                    self.cancel_device_selection(session);
                }

                // Connected Account Banner (shown when already linked to an account)
                if matches!(self.setup, SetupView::None) {
                    egui::Frame::group(ui.style())
                        .inner_margin(10.0)
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.vertical(|ui| {
                                    let acct = if self.profile.account.trim().is_empty() {
                                        "저장된 기기 신원으로 연결됨"
                                    } else {
                                        self.profile.account.trim()
                                    };
                                    ui.label(egui::RichText::new(format!("연결된 계정: {acct}")).strong());
                                    ui.label(
                                        egui::RichText::new(format!("센터: {}", self.profile.center_origin))
                                            .small()
                                            .weak(),
                                    );
                                });
                                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                    if ui
                                        .add_enabled(!self.busy, egui::Button::new("계정 변경 / 다시 로그인"))
                                        .clicked()
                                    {
                                        self.setup = SetupView::Credentials;
                                    }
                                });
                            });
                        });
                    ui.add_space(8.0);
                }

                // Controls & Display Settings (hidden on initial clean login screen until connected)
                let show_controls = matches!(self.setup, SetupView::None) || self.running.is_some();
                if show_controls {
                egui::Frame::group(ui.style())
                    .inner_margin(12.0)
                    .show(ui, |ui| {
                        ui.label(egui::RichText::new("PC 및 화면 설정").strong());
                        ui.add_space(4.0);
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
                                        format!("모니터 {}: {}×{}{}", self.profile.monitor_index + 1, w, h, p)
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

                                ui.label("LAN IPv4");
                                ui.horizontal(|ui| {
                                    ui.text_edit_singleline(&mut self.listen_ip_input);
                                    if ui.button("재감지").clicked()
                                        && let Some(ip) = detect_lan_ipv4()
                                    {
                                        self.listen_ip_input = ip.to_string();
                                    }
                                });
                                ui.end_row();

                                ui.label("FPS");
                                ui.add(egui::Slider::new(&mut self.profile.fps, MIN_FPS..=MAX_FPS));
                                ui.end_row();

                                ui.label("최대 해상도 변");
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

                                ui.label("창 닫기 동작");
                                ui.checkbox(&mut self.profile.minimize_to_tray, "닫기 시 트레이로 숨기기");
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
                                .add_enabled(!self.busy, egui::Button::new("설정 저장 및 적용"))
                                .clicked()
                            {
                                self.restart_with_settings();
                            }
                            if self.running.is_some() {
                                if applied_matches {
                                    ui.label(egui::RichText::new("현재 엔진에 적용됨").small().weak());
                                } else {
                                    ui.label(egui::RichText::new("변경됨 — 적용 시 호스트가 재시작됩니다").small());
                                }
                            }
                        });
                    });

                ui.add_space(8.0);
                // Bottom Action Bar
                ui.horizontal(|ui| {
                    if self.running.is_some() {
                        if ui.add_enabled(!self.busy, egui::Button::new("호스트 중지")).clicked() {
                            self.stop_host();
                        }
                    } else if matches!(self.setup, SetupView::None)
                        && ui.add_enabled(!self.busy, egui::Button::new("호스트 시작")).clicked()
                    {
                        self.start_saved_host();
                    }

                    if ui
                        .add_enabled(!self.busy, egui::Button::new("다시 로그인 / 기기 재등록"))
                        .clicked()
                    {
                        self.setup = SetupView::Credentials;
                    }

                    if self.tray.is_some() && ui.button("트레이로 숨기기").clicked() {
                        ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
                    }

                    if ui.button("완전 종료").clicked() {
                        self.shutdown_and_quit(&ctx);
                    }
                });
                } // end if show_controls
            });
        });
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
            .with_inner_size([480.0, 560.0])
            .with_min_inner_size([420.0, 440.0])
            .with_icon(Arc::new(window_icon)),
        ..Default::default()
    };

    let app = StrokeSpanApp::new(rt, single_instance)?;
    eframe::run_native(
        "StrokeSpan Host",
        options,
        Box::new(|_cc| Ok(Box::new(app))),
    )
    .map_err(|err| anyhow::anyhow!("GUI exited with error: {err}"))
}
