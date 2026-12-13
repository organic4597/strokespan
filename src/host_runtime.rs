use std::net::{IpAddr, Ipv4Addr, SocketAddrV4, UdpSocket};
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, bail};
use tokio::sync::watch;
use tokio::task::JoinHandle;

use crate::authorization::{DirectVerifier, TicketStore};
use crate::heartbeat::{self, Beat, Reporter};
use crate::identity::Identity;
use crate::profile::{
    HostPhase, Profile, is_allowed_private_ipv4, normalize_origin, validate_listen_ip,
};
use crate::protocol::DisplayRect;
use crate::registration::{self, ApprovalCode};
use crate::session::{
    BoundSessionServer, SessionBackend, SessionServerOptions, create_identity_tls, prepare_host_tls,
};

pub const DEFAULT_HEARTBEAT_INTERVAL: Duration = Duration::from_secs(30);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppliedSettings {
    pub monitor_index: usize,
    pub fps: u32,
    pub max_dim: u32,
    pub jpeg_quality: u8,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostSnapshot {
    pub phase: HostPhase,
    pub host_id: Option<String>,
    pub listen_addr: Option<String>,
    pub approved: Option<bool>,
    pub last_error: Option<String>,
    pub applied_settings: Option<AppliedSettings>,
}

impl Default for HostSnapshot {
    fn default() -> Self {
        Self {
            phase: HostPhase::Stopped,
            host_id: None,
            listen_addr: None,
            approved: None,
            last_error: None,
            applied_settings: None,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ConnectionPolicy {
    Idle,
    Wireless,
    Blocked,
}

impl ConnectionPolicy {
    pub fn new(busy: bool, usb_active: bool, wireless_active: bool) -> Self {
        if busy || usb_active {
            Self::Blocked
        } else if wireless_active {
            Self::Wireless
        } else {
            Self::Idle
        }
    }

    pub fn can_start(self) -> bool {
        self == Self::Idle
    }

    // A confirmed switch must stop the previous wireless host before starting its replacement.
    pub fn can_replace(self) -> bool {
        self != Self::Blocked
    }

    pub fn should_rebind(
        self,
        profile: &Profile,
        snapshot: &HostSnapshot,
        detected: Option<Ipv4Addr>,
    ) -> bool {
        let Some(ip) = detected else { return false };
        self == Self::Wireless
            && profile
                .listen_ip
                .as_deref()
                .is_none_or(|s| s.trim().is_empty())
            && is_allowed_private_ipv4(ip)
            && !ip.is_loopback()
            && matches!(
                snapshot.phase,
                HostPhase::WaitingForIpad
                    | HostPhase::Connected { .. }
                    | HostPhase::PendingApproval { .. }
                    | HostPhase::RetryingNetwork { .. }
            )
            && snapshot
                .listen_addr
                .as_deref()
                .and_then(|s| s.parse::<SocketAddrV4>().ok())
                .is_some_and(|addr| *addr.ip() != ip)
    }
}

/// Detects the machine primary private LAN IPv4 address using a non-transmitting UDP route lookup.
/// Returns `None` if no valid non-loopback private/Tailscale IPv4 address is found.
pub fn detect_lan_ipv4() -> Option<Ipv4Addr> {
    for target in ["1.1.1.1:80", "192.168.1.1:80", "10.0.0.1:80"] {
        let Ok(socket) = UdpSocket::bind("0.0.0.0:0") else {
            continue;
        };
        if socket.connect(target).is_err() {
            continue;
        }
        if let Ok(addr) = socket.local_addr()
            && let IpAddr::V4(v4) = addr.ip()
            && !v4.is_unspecified()
            && !v4.is_loopback()
            && is_allowed_private_ipv4(v4)
        {
            return Some(v4);
        }
    }
    None
}

pub fn resolve_listen_addr(profile: &Profile) -> Result<SocketAddrV4> {
    profile.validate()?;
    let ip = match profile
        .listen_ip
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(explicit) => validate_listen_ip(explicit)?,
        None => detect_lan_ipv4().context(
            "could not auto-detect a LAN IPv4 address; enter this PC IP address manually",
        )?,
    };
    Ok(SocketAddrV4::new(ip, profile.listen_port))
}

pub fn build_http_client() -> Result<reqwest::Client> {
    reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(15))
        .build()
        .context("build HTTP client")
}

fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

pub struct RunningHost {
    client: reqwest::Client,
    identity: Identity,
    snapshot_tx: Arc<watch::Sender<HostSnapshot>>,
    snapshot_rx: watch::Receiver<HostSnapshot>,
    control: crate::session::SessionControl,
    server_handle: axum_server::Handle<std::net::SocketAddr>,
    shutdown_tx: watch::Sender<bool>,
    monitor_task: JoinHandle<()>,
}

impl RunningHost {
    pub fn snapshot_rx(&self) -> watch::Receiver<HostSnapshot> {
        self.snapshot_rx.clone()
    }

    pub fn snapshot(&self) -> HostSnapshot {
        self.snapshot_rx.borrow().clone()
    }

    pub fn host_id(&self) -> &str {
        &self.identity.host_id
    }

    /// Starts the host using an existing saved identity in `dir`.
    /// Never creates a new registration and never deletes or overwrites a mismatched/corrupt identity.
    pub async fn start_saved(
        dir: &Path,
        profile: &Profile,
        backend: Arc<dyn SessionBackend>,
        display: DisplayRect,
        heartbeat_interval: Duration,
    ) -> Result<Self> {
        let origin = normalize_origin(&profile.center_origin)?;
        let listen = resolve_listen_addr(profile)?;
        let listen_ip = listen.ip().to_string();

        let (saved, tls) = prepare_host_tls(Some(&origin), dir, &listen_ip)?;
        let identity =
            saved.context("no saved host identity found; sign in to register this PC")?;

        std::fs::create_dir_all(dir)?;
        let tickets = TicketStore::open(&dir.join("used_tickets"))?;
        let mut server = BoundSessionServer::bind_with_tls(
            SessionServerOptions::new(listen, display, Duration::from_secs(1) / profile.fps),
            backend,
            tls,
        )?;
        let verifier = DirectVerifier::new(
            &identity.center_key,
            &identity.host_id,
            server.fingerprint(),
        )?
        .with_store(tickets);
        server.use_center(verifier);

        let client = build_http_client()?;
        let endpoint = format!("wss://{}/session", server.address());
        let host_name = Some(profile.device_name.trim().to_string()).filter(|s| !s.is_empty());
        let reporter = Reporter {
            origin: origin.clone(),
            host_id: identity.host_id.clone(),
            token: identity.host_token.clone(),
            endpoints: vec![endpoint],
            fingerprint: Some(server.fingerprint().to_string()),
            name: host_name,
        };

        let initial_beat = heartbeat::beat(&client, &reporter).await;
        if initial_beat == Beat::Unauthorized {
            heartbeat::revoke_before_serve(&server).await;
        }
        let (initial_phase, initial_approved, initial_error) = match initial_beat {
            Beat::Ok {
                approved: Some(false),
            } => match registration::request_approval(
                &client,
                &origin,
                &identity.host_id,
                &identity.host_token,
            )
            .await
            {
                Ok(approval) if approval.approved => (HostPhase::WaitingForIpad, Some(true), None),
                Ok(approval) => (
                    HostPhase::PendingApproval {
                        code: approval.code,
                        expires_at_unix: unix_now() + approval.expires_in,
                    },
                    Some(false),
                    None,
                ),
                Err(error) => (
                    HostPhase::RetryingNetwork {
                        reason: error.to_string(),
                    },
                    Some(false),
                    Some(error.to_string()),
                ),
            },
            Beat::Ok { approved } => (HostPhase::WaitingForIpad, approved.or(Some(true)), None),
            Beat::Unauthorized => (
                HostPhase::ReauthRequired {
                    reason: "Host authorization was rejected by the center. Sign in again to re-authorize this PC.".into(),
                },
                None,
                Some("Host authorization rejected".into()),
            ),
            Beat::Unsupported => (
                HostPhase::Error {
                    message: "This center does not support persistent host heartbeat.".into(),
                },
                None,
                Some("Legacy center unsupported in GUI mode".into()),
            ),
            Beat::Retry => (
                HostPhase::RetryingNetwork {
                    reason: "Unable to reach the login center; retrying automatically.".into(),
                },
                None,
                Some("Center unreachable".into()),
            ),
        };

        Ok(Self::spawn_running(
            client,
            identity,
            profile,
            server,
            reporter,
            initial_phase,
            initial_approved,
            initial_error,
            heartbeat_interval,
        ))
    }

    /// Registers this PC using a short-lived `access_token` obtained from `login_and_list_devices`.
    /// When `existing_host_id` is `Some(id)`, explicitly adopts that device on the same account.
    /// Always logs out `access_token` before returning.
    #[allow(clippy::too_many_arguments)]
    pub async fn register_and_start(
        dir: &Path,
        profile: &Profile,
        access_token: &str,
        existing_host_id: Option<&str>,
        backend: Arc<dyn SessionBackend>,
        display: DisplayRect,
        heartbeat_interval: Duration,
    ) -> Result<Self> {
        let origin = normalize_origin(&profile.center_origin)?;
        let listen = resolve_listen_addr(profile)?;
        let listen_ip = listen.ip().to_string();
        let client = build_http_client()?;

        let tls = create_identity_tls(&listen_ip)?;
        std::fs::create_dir_all(dir)?;
        let tickets = TicketStore::open(&dir.join("used_tickets"))?;
        let mut server = BoundSessionServer::bind_with_tls(
            SessionServerOptions::new(listen, display, Duration::from_secs(1) / profile.fps),
            backend,
            tls,
        )?;

        let device_name = if profile.device_name.trim().is_empty() {
            "Desktop"
        } else {
            profile.device_name.trim()
        };
        let endpoint = format!("wss://{}/session", server.address());
        let reg_result = registration::register_with_token(
            &client,
            &origin,
            access_token,
            device_name,
            &endpoint,
            server.fingerprint(),
            existing_host_id,
        )
        .await;
        registration::logout(&client, &origin, access_token).await;
        let outcome = reg_result?;

        let Some(host_token) = outcome.host_token else {
            bail!("This center does not support persistent host identity (missing host_token).");
        };

        let identity = Identity {
            host_id: outcome.host_id,
            host_token,
            origin: origin.clone(),
            center_key: outcome.public_key,
            fingerprint: server.fingerprint().to_string(),
            cert_der: server.cert_der().to_vec(),
            key_der: server.key_der().to_vec(),
            cert_ip: listen_ip,
        };
        identity.save(dir)?;

        let verifier = DirectVerifier::new(
            &identity.center_key,
            &identity.host_id,
            server.fingerprint(),
        )?
        .with_store(tickets);
        server.use_center(verifier);

        let host_name = Some(profile.device_name.trim().to_string()).filter(|s| !s.is_empty());
        let reporter = Reporter {
            origin: origin.clone(),
            host_id: identity.host_id.clone(),
            token: identity.host_token.clone(),
            endpoints: vec![endpoint],
            fingerprint: Some(server.fingerprint().to_string()),
            name: host_name,
        };

        let (initial_phase, initial_approved) =
            if outcome.approved == Some(true) || outcome.code.is_empty() {
                (HostPhase::WaitingForIpad, Some(true))
            } else {
                (
                    HostPhase::PendingApproval {
                        code: outcome.code,
                        expires_at_unix: unix_now() + 300,
                    },
                    Some(false),
                )
            };

        Ok(Self::spawn_running(
            client,
            identity,
            profile,
            server,
            reporter,
            initial_phase,
            initial_approved,
            None,
            heartbeat_interval,
        ))
    }

    #[allow(clippy::too_many_arguments)]
    fn spawn_running(
        client: reqwest::Client,
        identity: Identity,
        profile: &Profile,
        server: BoundSessionServer,
        reporter: Reporter,
        initial_phase: HostPhase,
        initial_approved: Option<bool>,
        initial_error: Option<String>,
        heartbeat_interval: Duration,
    ) -> Self {
        let control = server.control.clone();
        let server_handle = server.handle();
        let mut connected_rx = server.connected_rx();
        let listen_addr = server.address().to_string();

        let rejected = matches!(initial_phase, HostPhase::ReauthRequired { .. });
        let server = (!rejected).then_some(server);
        let initial_snapshot = HostSnapshot {
            phase: initial_phase,
            host_id: Some(identity.host_id.clone()),
            listen_addr: (!rejected).then_some(listen_addr),
            approved: initial_approved,
            last_error: initial_error,
            applied_settings: Some(AppliedSettings {
                monitor_index: profile.monitor_index,
                fps: profile.fps,
                max_dim: profile.max_dim,
                jpeg_quality: profile.jpeg_quality,
            }),
        };
        let (snapshot_tx, snapshot_rx) = watch::channel(initial_snapshot);
        let snapshot_tx = Arc::new(snapshot_tx);
        let (shutdown_tx, mut shutdown_rx) = watch::channel(false);

        let server_snapshot_tx = Arc::clone(&snapshot_tx);
        let server_task = tokio::spawn(async move {
            let Some(server) = server else { return };
            if let Err(error) = server.serve().await {
                server_snapshot_tx.send_modify(|snap| {
                    snap.phase = HostPhase::Error {
                        message: format!("Host server stopped: {error}"),
                    };
                    snap.last_error = Some(error.to_string());
                });
            }
        });

        let bg_control = control.clone();
        let bg_handle = server_handle.clone();
        let bg_client = client.clone();
        let bg_snapshot_tx = Arc::clone(&snapshot_tx);
        let monitor_task = tokio::spawn(async move {
            let mut attempt: u32 = 0;
            let mut next_beat = tokio::time::Instant::now() + heartbeat_interval;
            loop {
                let stop_heartbeat = matches!(
                    bg_snapshot_tx.borrow().phase,
                    HostPhase::ReauthRequired { .. } | HostPhase::Error { .. }
                );
                tokio::select! {
                    _ = shutdown_rx.changed() => {
                        if *shutdown_rx.borrow() {
                            break;
                        }
                    }
                    changed = connected_rx.changed() => {
                        if changed.is_err() {
                            break;
                        }
                        let is_connected = *connected_rx.borrow();
                        bg_snapshot_tx.send_modify(|snap| {
                            if is_connected {
                                snap.phase = HostPhase::Connected { peer: None };
                                snap.approved = Some(true);
                                snap.last_error = None;
                            } else if matches!(snap.phase, HostPhase::Connected { .. }) {
                                snap.phase = HostPhase::WaitingForIpad;
                            }
                        });
                    }
                    _ = tokio::time::sleep_until(next_beat), if !stop_heartbeat => {
                        match heartbeat::beat(&bg_client, &reporter).await {
                            Beat::Ok { approved } => {
                                attempt = 0;
                                let is_connected = *connected_rx.borrow();
                                bg_snapshot_tx.send_modify(|snap| {
                                    snap.last_error = None;
                                    if let Some(a) = approved {
                                        snap.approved = Some(a);
                                    }
                                    if is_connected {
                                        snap.phase = HostPhase::Connected { peer: None };
                                    } else if approved == Some(true) {
                                        snap.phase = HostPhase::WaitingForIpad;
                                    } else if approved == Some(false) {
                                        if !matches!(snap.phase, HostPhase::PendingApproval { .. }) {
                                            snap.phase = HostPhase::PendingApproval {
                                                code: String::new(),
                                                expires_at_unix: 0,
                                            };
                                        }
                                    } else if matches!(snap.phase, HostPhase::RetryingNetwork { .. }) {
                                        snap.phase = HostPhase::WaitingForIpad;
                                    }
                                });
                                next_beat = tokio::time::Instant::now() + heartbeat_interval;
                            }
                            Beat::Unauthorized => {
                                heartbeat::revoke(&bg_handle, &bg_control).await;
                                let _ = server_task.await;
                                bg_snapshot_tx.send_modify(|snap| {
                                    snap.listen_addr = None;
                                    snap.approved = None;
                                    snap.phase = HostPhase::ReauthRequired {
                                        reason: "Host authorization was rejected by the center. Sign in again to re-authorize.".into(),
                                    };
                                    snap.last_error = Some("Host authorization rejected".into());
                                });
                                return;
                            }
                            Beat::Unsupported => {
                                bg_snapshot_tx.send_modify(|snap| {
                                    snap.phase = HostPhase::Error {
                                        message: "This center does not support persistent host heartbeat.".into(),
                                    };
                                    snap.last_error = Some("Legacy center unsupported".into());
                                });
                            }
                            Beat::Retry => {
                                attempt = attempt.saturating_add(1);
                                bg_snapshot_tx.send_modify(|snap| {
                                    if !matches!(snap.phase, HostPhase::Connected { .. }) {
                                        snap.phase = HostPhase::RetryingNetwork {
                                            reason: "Unable to reach the login center; retrying automatically.".into(),
                                        };
                                    }
                                    snap.last_error = Some("Center unreachable".into());
                                });
                                let delay = heartbeat::next_delay(attempt).min(heartbeat_interval.max(Duration::from_secs(5)));
                                next_beat = tokio::time::Instant::now() + delay;
                            }
                        }
                    }
                }
            }
            let _ = server_task.await;
        });

        Self {
            client,
            identity,
            snapshot_tx,
            snapshot_rx,
            control,
            server_handle,
            shutdown_tx,
            monitor_task,
        }
    }

    /// Returns a cloneable async handle for renewing the 6-digit approval code off the UI thread.
    pub fn approval_renewer(&self) -> ApprovalRenewer {
        ApprovalRenewer {
            client: self.client.clone(),
            origin: self.identity.origin.clone(),
            host_id: self.identity.host_id.clone(),
            host_token: self.identity.host_token.clone(),
            snapshot_tx: Arc::clone(&self.snapshot_tx),
        }
    }

    /// Requests a fresh 6-digit approval code from the center using the saved host token.
    pub async fn renew_approval(&self) -> Result<ApprovalCode> {
        self.approval_renewer().renew().await
    }

    /// Gracefully stops the TLS/WebSocket server and background heartbeat loop,
    /// ensuring active sessions release pen contact and the ticket store lock is freed.
    pub async fn stop(self) {
        let _ = self.shutdown_tx.send(true);
        self.server_handle
            .graceful_shutdown(Some(Duration::from_secs(2)));
        self.control.stop().await;
        let _ = self.monitor_task.await;
        self.snapshot_tx.send_modify(|snap| {
            if !matches!(snap.phase, HostPhase::ReauthRequired { .. }) {
                snap.phase = HostPhase::Stopped;
            }
        });
    }
}

#[derive(Clone)]
pub struct ApprovalRenewer {
    client: reqwest::Client,
    origin: String,
    host_id: String,
    host_token: String,
    snapshot_tx: Arc<watch::Sender<HostSnapshot>>,
}

impl ApprovalRenewer {
    pub async fn renew(&self) -> Result<ApprovalCode> {
        let approval = registration::request_approval(
            &self.client,
            &self.origin,
            &self.host_id,
            &self.host_token,
        )
        .await?;
        self.snapshot_tx.send_modify(|snap| {
            if matches!(
                snap.phase,
                HostPhase::ReauthRequired { .. } | HostPhase::Stopped
            ) {
                return;
            }
            snap.last_error = None;
            snap.approved = Some(approval.approved);
            if approval.approved {
                if !matches!(snap.phase, HostPhase::Connected { .. }) {
                    snap.phase = HostPhase::WaitingForIpad;
                }
            } else {
                snap.phase = HostPhase::PendingApproval {
                    code: approval.code.clone(),
                    expires_at_unix: unix_now() + approval.expires_in,
                };
            }
        });
        Ok(approval)
    }
}
