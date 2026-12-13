//! Account login does not bind a socket or start sharing. Use a distinct host
//! identity so signing out never affects the CLI or USB pairing store.
use super::{Options, lock, runtime};
use crate::host_runtime::{DEFAULT_HEARTBEAT_INTERVAL, RunningHost, build_http_client};
use crate::identity::{self, Identity};
use crate::profile::{DEFAULT_CENTER_ORIGIN, HostPhase, Profile};
use crate::protocol::DisplayRect;
use crate::registration;
use std::ffi::{CStr, c_char};
use std::net::SocketAddrV4;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::sync::oneshot;

static TOKEN: Mutex<Option<String>> = Mutex::new(None);

fn directory() -> anyhow::Result<PathBuf> {
    Ok(identity::default_dir()?.join("mac-gui"))
}

#[unsafe(no_mangle)]
extern "C" fn ss_account_ready() -> bool {
    TOKEN.lock().is_ok_and(|t| t.is_some())
        || directory().is_ok_and(|dir| dir.join("identity.bin").is_file())
}

#[unsafe(no_mangle)]
unsafe extern "C" fn ss_login(account: *const c_char, password: *const c_char) -> i32 {
    if account.is_null() || password.is_null() || ss_account_ready() || lock().active {
        return 1;
    }
    // SAFETY: the caller keeps both NUL-terminated UTF-8 strings alive for this call.
    let (Ok(account), Ok(password)) = (unsafe {
        (
            CStr::from_ptr(account).to_str(),
            CStr::from_ptr(password).to_str(),
        )
    }) else {
        return 1;
    };
    if account.trim().is_empty() || password.is_empty() {
        return 1;
    }
    std::panic::catch_unwind(|| {
        let Ok(rt) = runtime() else { return 2 };
        rt.block_on(async {
            let Ok(client) = build_http_client() else {
                return 2;
            };
            match registration::login_and_list_devices(
                &client,
                DEFAULT_CENTER_ORIGIN,
                account.trim(),
                password,
            )
            .await
            {
                Ok(session) => {
                    *TOKEN.lock().unwrap_or_else(|e| e.into_inner()) = Some(session.access_token);
                    0
                }
                Err(e) if e.to_string().contains("rejected") => 1,
                Err(e) if e.to_string().contains("too many") => 3,
                Err(_) => 2,
            }
        })
    })
    .unwrap_or(2)
}

#[unsafe(no_mangle)]
extern "C" fn ss_sign_out() -> bool {
    if lock().active {
        return false;
    }
    std::panic::catch_unwind(|| {
        if directory().and_then(|dir| Identity::delete(&dir)).is_err() {
            return false;
        }
        let token = TOKEN.lock().unwrap_or_else(|e| e.into_inner()).take();
        if let (Some(token), Ok(rt)) = (token, runtime()) {
            rt.block_on(async {
                if let Ok(client) = build_http_client() {
                    registration::logout(&client, DEFAULT_CENTER_ORIGIN, &token).await;
                }
            });
        }
        true
    })
    .unwrap_or(false)
}

pub(super) async fn run(
    options: Options,
    rect: DisplayRect,
    address: SocketAddrV4,
    mut cancel: oneshot::Receiver<()>,
) -> Result<(), &'static str> {
    let dir = directory().map_err(|_| "storage")?;
    let profile = Profile {
        device_name: "StrokeSpan Mac".into(),
        listen_ip: Some(address.ip().to_string()),
        listen_port: address.port(),
        fps: options.fps,
        max_dim: options.edge.into(),
        jpeg_quality: options.quality,
        audio_mirror: false,
        mic_input_enabled: false,
        ..Profile::default()
    };
    let token = TOKEN.lock().unwrap_or_else(|e| e.into_inner()).take();
    let start = async {
        if let Some(token) = token {
            RunningHost::register_and_start(
                &dir,
                &profile,
                &token,
                None,
                Arc::new(options),
                rect,
                DEFAULT_HEARTBEAT_INTERVAL,
            )
            .await
        } else {
            RunningHost::start_saved(
                &dir,
                &profile,
                Arc::new(options),
                rect,
                DEFAULT_HEARTBEAT_INTERVAL,
            )
            .await
        }
    };
    let host = tokio::select! {
        biased;
        _ = &mut cancel => return Ok(()),
        result = start => result.map_err(|_| "account")?,
    };
    let mut snapshots = host.snapshot_rx();
    let mut guard = tokio::time::interval(Duration::from_millis(500));
    let result = loop {
        let phase = snapshots.borrow_and_update().phase.clone();
        let mut renew = false;
        {
            let mut state = lock();
            state.approval = None;
            state.account_phase = Some(match phase {
                HostPhase::PendingApproval {
                    code,
                    expires_at_unix,
                } => {
                    let now = SystemTime::now()
                        .duration_since(UNIX_EPOCH)
                        .unwrap_or_default()
                        .as_secs();
                    if expires_at_unix <= now || code.is_empty() {
                        renew = true;
                    } else {
                        state.approval = Some(code);
                    }
                    "approval"
                }
                HostPhase::WaitingForIpad => {
                    state.format = None;
                    "waiting"
                }
                HostPhase::Connected { .. } => "connected",
                HostPhase::RetryingNetwork { .. } => "retry",
                HostPhase::ReauthRequired { .. } => break Err("reauth"),
                HostPhase::Error { .. } | HostPhase::Stopped => break Err("account"),
                HostPhase::Preparing => "preparing",
            });
        }
        if renew {
            tokio::select! {
                _ = &mut cancel => break Ok(()),
                reply = host.renew_approval() => {
                    if !reply.is_ok_and(|r| r.approved || (!r.code.is_empty() && r.expires_in > 0)) { break Err("account") }
                }
            }
        }
        tokio::select! {
            _ = &mut cancel => break Ok(()),
            change = snapshots.changed() => if change.is_err() { break Err("account") },
            _ = guard.tick() => match options.check() {
                Err(error) => break Err(error),
                Ok(current) if current != rect => break Err("display"),
                _ => {}
            }
        }
    };
    host.stop().await;
    result
}
