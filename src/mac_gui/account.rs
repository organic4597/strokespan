//! Account login does not bind a socket or start sharing. Use a distinct host
//! identity so signing out never affects the CLI or USB pairing store.
use super::{Options, lock, runtime};
use crate::host_runtime::{DEFAULT_HEARTBEAT_INTERVAL, RunningHost, build_http_client};
use crate::identity::{self, Identity};
use crate::profile::{DEFAULT_CENTER_ORIGIN, HostPhase, Profile};
use crate::protocol::DisplayRect;
use crate::registration;
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::ffi::{CStr, c_char};
use std::net::SocketAddrV4;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::sync::oneshot;

#[derive(Serialize, Deserialize)]
struct StoredLogin {
    refresh_token: String,
}

#[derive(Deserialize)]
struct LoginResponse {
    token: String,
    refresh_token: String,
}

const SESSION_FILE: &str = "account-session.bin";

fn save_login(dir: &Path, login: &StoredLogin) -> Result<()> {
    std::fs::create_dir_all(dir)?;
    identity::write_atomic(
        &dir.join(SESSION_FILE),
        &identity::seal(&serde_json::to_vec(login)?)?,
    )
}

fn load_login(dir: &Path) -> Result<Option<StoredLogin>> {
    let bytes = match std::fs::read(dir.join(SESSION_FILE)) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    let login: StoredLogin = serde_json::from_slice(&identity::unseal(&bytes)?)?;
    anyhow::ensure!(!login.refresh_token.is_empty(), "empty refresh token");
    Ok(Some(login))
}

fn delete_login(dir: &Path) -> Result<()> {
    match std::fs::remove_file(dir.join(SESSION_FILE)) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error.into()),
    }
}

async fn refresh_login(client: &reqwest::Client, origin: &str, dir: &Path) -> Result<String> {
    let saved = load_login(dir)?.context("missing account session")?;
    let response = client
        .post(format!("{origin}/v1/auth/refresh"))
        .json(&serde_json::json!({"refresh_token": saved.refresh_token}))
        .send()
        .await?;
    if response.status() == reqwest::StatusCode::UNAUTHORIZED {
        // A rejected refresh token cannot be recovered. Preserve any registered host identity.
        delete_login(dir)?;
        anyhow::bail!("account session expired");
    }
    let refreshed: LoginResponse = response.error_for_status()?.json().await?;
    anyhow::ensure!(
        !refreshed.token.is_empty() && !refreshed.refresh_token.is_empty(),
        "invalid refresh response"
    );
    save_login(
        dir,
        &StoredLogin {
            refresh_token: refreshed.refresh_token,
        },
    )?;
    Ok(refreshed.token)
}

fn directory() -> anyhow::Result<PathBuf> {
    Ok(identity::default_dir()?.join("mac-gui"))
}

#[unsafe(no_mangle)]
extern "C" fn ss_account_ready() -> bool {
    directory()
        .is_ok_and(|dir| dir.join(SESSION_FILE).is_file() || dir.join("identity.bin").is_file())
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
            let response = match client
                .post(format!("{DEFAULT_CENTER_ORIGIN}/v1/auth/login"))
                .json(&serde_json::json!({"email": account.trim(), "password": password}))
                .send()
                .await
            {
                Ok(response) => response,
                Err(_) => return 2,
            };
            if response.status() == reqwest::StatusCode::UNAUTHORIZED {
                return 1;
            }
            if response.status() == reqwest::StatusCode::TOO_MANY_REQUESTS {
                return 3;
            }
            let login: LoginResponse = match response.error_for_status() {
                Ok(response) => match response.json().await {
                    Ok(value) => value,
                    Err(_) => return 2,
                },
                Err(_) => return 2,
            };
            if login.token.is_empty() || login.refresh_token.is_empty() {
                return 2;
            }
            let saved = directory().and_then(|dir| {
                save_login(
                    &dir,
                    &StoredLogin {
                        refresh_token: login.refresh_token,
                    },
                )
            });
            if saved.is_err() {
                registration::logout(&client, DEFAULT_CENTER_ORIGIN, &login.token).await;
                return 4;
            }
            registration::logout(&client, DEFAULT_CENTER_ORIGIN, &login.token).await;
            0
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
        let Ok(dir) = directory() else { return false };
        let saved = load_login(&dir).ok().flatten();
        if delete_login(&dir).is_err() || Identity::delete(&dir).is_err() {
            return false;
        }
        if let (Some(saved), Ok(rt)) = (saved, runtime()) {
            rt.block_on(async {
                if let Ok(client) = build_http_client() {
                    // Refresh to obtain a valid access token before revoking the token family.
                    if let Ok(response) = client
                        .post(format!("{DEFAULT_CENTER_ORIGIN}/v1/auth/refresh"))
                        .json(&serde_json::json!({"refresh_token": saved.refresh_token}))
                        .send()
                        .await
                        && let Ok(refreshed) = response.json::<LoginResponse>().await
                    {
                        let _ = client
                            .post(format!("{DEFAULT_CENTER_ORIGIN}/v1/auth/logout"))
                            .bearer_auth(refreshed.token)
                            .json(&serde_json::json!({"refresh_token": refreshed.refresh_token}))
                            .send()
                            .await;
                    }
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
    let start = async {
        if dir.join("identity.bin").is_file() {
            RunningHost::start_saved(
                &dir,
                &profile,
                Arc::new(options),
                rect,
                DEFAULT_HEARTBEAT_INTERVAL,
            )
            .await
        } else {
            let client = build_http_client()?;
            let token = refresh_login(&client, DEFAULT_CENTER_ORIGIN, &dir).await?;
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
        }
    };
    let host = tokio::select! {
        biased;
        _ = &mut cancel => return Ok(()),
        result = start => result.map_err(|_| if !dir.join(SESSION_FILE).exists() && !dir.join("identity.bin").exists() { "reauth" } else { "account" })?,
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

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{Json, Router, http::StatusCode, routing::post};
    use serde_json::json;

    #[tokio::test]
    async fn saved_login_survives_restart_and_refresh_handles_failures() {
        let dir =
            std::env::temp_dir().join(format!("strokespan-account-test-{}", uuid::Uuid::new_v4()));
        let stored = StoredLogin {
            refresh_token: "synthetic-refresh-1".into(),
        };
        save_login(&dir, &stored).unwrap();
        let disk = std::fs::read(dir.join(SESSION_FILE)).unwrap();
        assert!(
            !disk
                .windows(stored.refresh_token.len())
                .any(|window| window == stored.refresh_token.as_bytes())
        );
        // Reopen from disk, as the next process does, rather than reusing a memory token.
        assert_eq!(
            load_login(&dir).unwrap().unwrap().refresh_token,
            stored.refresh_token
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let app = Router::new().route(
            "/v1/auth/refresh",
            post(|| async {
                Json(json!({"token": "synthetic-access", "refresh_token": "synthetic-refresh-2"}))
            }),
        );
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let client = build_http_client().unwrap();
        assert_eq!(
            refresh_login(&client, &origin, &dir).await.unwrap(),
            "synthetic-access"
        );
        assert_eq!(
            load_login(&dir).unwrap().unwrap().refresh_token,
            "synthetic-refresh-2"
        );
        server.abort();
        let _ = server.await;
        assert!(refresh_login(&client, &origin, &dir).await.is_err());
        assert!(load_login(&dir).unwrap().is_some());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let rejected_origin = format!("http://{}", listener.local_addr().unwrap());
        let app = Router::new().route(
            "/v1/auth/refresh",
            post(|| async { StatusCode::UNAUTHORIZED }),
        );
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        assert!(
            refresh_login(&client, &rejected_origin, &dir)
                .await
                .is_err()
        );
        assert!(load_login(&dir).unwrap().is_none());
        server.abort();
        std::fs::remove_dir_all(dir).unwrap();
    }
}
