//! Google OAuth 2.0 + Tailscale-style browser device auth handoff.

use std::sync::Arc;

use axum::{
    Json,
    extract::{Query, State},
    http::{HeaderMap, StatusCode},
    response::{Html, IntoResponse, Redirect, Response},
};
use rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize};

use crate::{
    Api, Center, Failure, blocking, hash, insert_refresh, internal, normalize_account,
    password_hash, random_token, unix_time,
};

#[derive(Clone, Debug)]
pub struct GoogleOAuthConfig {
    pub client_id: String,
    pub client_secret: String,
    pub public_origin: String,
}

impl GoogleOAuthConfig {
    pub fn from_env() -> Option<Self> {
        let client_id = std::env::var("STROKESPAN_GOOGLE_CLIENT_ID")
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())?;
        let client_secret = std::env::var("STROKESPAN_GOOGLE_CLIENT_SECRET")
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())?;
        let public_origin = std::env::var("STROKESPAN_PUBLIC_ORIGIN")
            .ok()
            .map(|s| s.trim().trim_end_matches('/').to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "https://strokespan.pyochang.online".to_string());
        Some(Self {
            client_id,
            client_secret,
            public_origin,
        })
    }

    pub fn redirect_uri(&self) -> String {
        format!("{}/v1/auth/google/callback", self.public_origin)
    }
}

#[derive(Serialize)]
pub struct ProvidersResponse {
    pub google_enabled: bool,
}

#[derive(Deserialize)]
pub struct GoogleStartQuery {
    pub device_code: Option<String>,
}

#[derive(Deserialize)]
pub struct GoogleCallbackQuery {
    pub code: Option<String>,
    pub state: Option<String>,
    pub error: Option<String>,
}

#[derive(Serialize)]
pub struct BrowserStartResponse {
    pub poll_id: String,
    pub poll_secret: String,
    pub auth_url: String,
    pub expires_in: u64,
}

#[derive(Deserialize)]
pub struct BrowserApproveRequest {
    pub device_code: String,
}

#[derive(Deserialize)]
pub struct BrowserExchangeRequest {
    pub poll_id: String,
    pub poll_secret: String,
}

#[derive(Serialize)]
pub struct BrowserExchangeResponse {
    pub status: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub token: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub refresh_token: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub expires_in: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub email: Option<String>,
}

async fn blocking_raw<T: Send + 'static>(
    work: impl FnOnce() -> std::result::Result<T, Failure> + Send + 'static,
) -> std::result::Result<T, Failure> {
    tokio::task::spawn_blocking(work)
        .await
        .map_err(|_| internal("blocking task failed"))?
}

pub async fn providers() -> Json<ProvidersResponse> {
    Json(ProvidersResponse {
        google_enabled: GoogleOAuthConfig::from_env().is_some(),
    })
}

pub async fn browser_start(
    State(center): State<Arc<Center>>,
    headers: HeaderMap,
) -> Api<BrowserStartResponse> {
    let origin = headers
        .get("host")
        .and_then(|v| v.to_str().ok())
        .map(|h| format!("https://{h}"))
        .unwrap_or_else(|| {
            std::env::var("STROKESPAN_PUBLIC_ORIGIN")
                .unwrap_or_else(|_| "https://strokespan.pyochang.online".to_string())
        });
    blocking(move || {
        let poll_id = random_token();
        let poll_secret = random_token();
        let now = unix_time();
        let db = center.connection()?;
        db.execute("DELETE FROM device_auth_requests WHERE expires_at<=?1", [now])?;
        db.execute(
            "INSERT INTO device_auth_requests(code,secret_hash,user_id,expires_at) VALUES(?1,?2,NULL,?3)",
            params![&poll_id, hash(&poll_secret), now + 300],
        )?;
        Ok(Json(BrowserStartResponse {
            auth_url: format!("{origin}/login?device_code={poll_id}"),
            poll_id,
            poll_secret,
            expires_in: 300,
        }))
    })
    .await
}

pub async fn browser_approve(
    State(center): State<Arc<Center>>,
    headers: HeaderMap,
    Json(body): Json<BrowserApproveRequest>,
) -> Api<bool> {
    blocking(move || {
        let owner = center.owner(&headers)?;
        let now = unix_time();
        let db = center.connection()?;
        let updated = db.execute(
            "UPDATE device_auth_requests SET user_id=?1 WHERE code=?2 AND user_id IS NULL AND expires_at>?3",
            params![&owner, &body.device_code, now],
        )?;
        if updated != 1 {
            return Err(Failure(StatusCode::NOT_FOUND));
        }
        Ok(Json(true))
    })
    .await
}

pub async fn browser_exchange(
    State(center): State<Arc<Center>>,
    Json(body): Json<BrowserExchangeRequest>,
) -> std::result::Result<(StatusCode, Json<BrowserExchangeResponse>), Failure> {
    blocking_raw(move || {
        let now = unix_time();
        let mut db = center.connection()?;
        let tx = db.transaction()?;
        tx.execute(
            "DELETE FROM device_auth_requests WHERE expires_at<=?1",
            [now],
        )?;
        let row: Option<(String, Option<String>)> = tx
            .query_row(
                "SELECT secret_hash, user_id FROM device_auth_requests WHERE code=?1",
                [&body.poll_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        let Some((secret_hash, user_id)) = row else {
            tx.commit()?;
            return Err(Failure(StatusCode::NOT_FOUND));
        };
        if secret_hash != hash(&body.poll_secret) {
            tx.commit()?;
            return Err(Failure(StatusCode::UNAUTHORIZED));
        }
        let Some(owner) = user_id else {
            tx.commit()?;
            return Ok((
                StatusCode::ACCEPTED,
                Json(BrowserExchangeResponse {
                    status: "pending",
                    token: None,
                    refresh_token: None,
                    expires_in: None,
                    email: None,
                }),
            ));
        };
        let email: String = tx
            .query_row("SELECT email FROM users WHERE id=?1", [&owner], |r| {
                r.get(0)
            })
            .optional()?
            .ok_or(Failure(StatusCode::NOT_FOUND))?;
        tx.execute(
            "DELETE FROM device_auth_requests WHERE code=?1",
            [&body.poll_id],
        )?;
        let token = random_token();
        let refresh_token = random_token();
        tx.execute(
            "INSERT INTO logins(hash,owner,expires) VALUES(?1,?2,?3)",
            params![hash(&token), &owner, now + 43200],
        )?;
        let family = random_token();
        insert_refresh(&tx, &owner, &refresh_token, &family, now)?;
        tx.commit()?;
        Ok((
            StatusCode::OK,
            Json(BrowserExchangeResponse {
                status: "approved",
                token: Some(token),
                refresh_token: Some(refresh_token),
                expires_in: Some(43200),
                email: Some(email),
            }),
        ))
    })
    .await
}

fn url_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char);
            }
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

pub async fn google_start(
    State(center): State<Arc<Center>>,
    Query(q): Query<GoogleStartQuery>,
) -> std::result::Result<Redirect, Failure> {
    let Some(cfg) = GoogleOAuthConfig::from_env() else {
        return Err(Failure(StatusCode::SERVICE_UNAVAILABLE));
    };
    let state = random_token();
    let device_code = q.device_code.filter(|s| !s.trim().is_empty());
    let st = state.clone();
    blocking_raw(move || {
        let now = unix_time();
        let db = center.connection()?;
        db.execute("DELETE FROM oauth_states WHERE expires_at<=?1", [now])?;
        db.execute(
            "INSERT INTO oauth_states(state,device_code,expires_at) VALUES(?1,?2,?3)",
            params![&st, device_code, now + 600],
        )?;
        Ok(())
    })
    .await?;

    let url = format!(
        "https://accounts.google.com/o/oauth2/v2/auth?client_id={}&redirect_uri={}&response_type=code&scope=openid%20email%20profile&state={}&prompt=select_account",
        url_encode(&cfg.client_id),
        url_encode(&cfg.redirect_uri()),
        url_encode(&state),
    );
    Ok(Redirect::temporary(&url))
}

#[derive(Deserialize)]
struct GoogleTokenResp {
    access_token: String,
}

#[derive(Deserialize)]
struct GoogleUserInfo {
    sub: String,
    email: String,
    #[serde(default)]
    email_verified: bool,
}

pub async fn google_callback(
    State(center): State<Arc<Center>>,
    Query(q): Query<GoogleCallbackQuery>,
) -> Response {
    if let Some(err) = q.error {
        return Html(format!(
            "<!doctype html><meta charset=utf-8><p>Google 로그인이 취소되었거나 실패했습니다: {err}</p><p><a href=/login>로그인으로 돌아가기</a></p>"
        ))
        .into_response();
    }
    let Some(cfg) = GoogleOAuthConfig::from_env() else {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            "Google OAuth is not configured",
        )
            .into_response();
    };
    let (Some(code), Some(state)) = (q.code, q.state) else {
        return (StatusCode::BAD_REQUEST, "Missing code or state").into_response();
    };

    // Consume state (single-use)
    let state_res: std::result::Result<Option<Option<String>>, Failure> = blocking_raw({
        let center = Arc::clone(&center);
        move || {
            let now = unix_time();
            let mut db = center.connection()?;
            let tx = db.transaction()?;
            tx.execute("DELETE FROM oauth_states WHERE expires_at<=?1", [now])?;
            let found: Option<Option<String>> = tx
                .query_row(
                    "SELECT device_code FROM oauth_states WHERE state=?1",
                    [&state],
                    |r| r.get(0),
                )
                .optional()?;
            if found.is_some() {
                tx.execute("DELETE FROM oauth_states WHERE state=?1", [&state])?;
            }
            tx.commit()?;
            Ok(found)
        }
    })
    .await;
    let Ok(Some(device_code)) = state_res else {
        return (StatusCode::BAD_REQUEST, "Invalid or expired OAuth state").into_response();
    };

    let http = match reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(15))
        .build()
    {
        Ok(c) => c,
        Err(_) => return (StatusCode::INTERNAL_SERVER_ERROR, "HTTP client error").into_response(),
    };

    let token_resp = match http
        .post("https://oauth2.googleapis.com/token")
        .form(&[
            ("code", code.as_str()),
            ("client_id", cfg.client_id.as_str()),
            ("client_secret", cfg.client_secret.as_str()),
            ("redirect_uri", &cfg.redirect_uri()),
            ("grant_type", "authorization_code"),
        ])
        .send()
        .await
    {
        Ok(r) if r.status().is_success() => match r.json::<GoogleTokenResp>().await {
            Ok(t) => t,
            Err(_) => {
                return (StatusCode::BAD_GATEWAY, "Invalid Google token response").into_response();
            }
        },
        _ => return (StatusCode::BAD_GATEWAY, "Google token exchange failed").into_response(),
    };

    let info = match http
        .get("https://openidconnect.googleapis.com/v1/userinfo")
        .bearer_auth(&token_resp.access_token)
        .send()
        .await
    {
        Ok(r) if r.status().is_success() => match r.json::<GoogleUserInfo>().await {
            Ok(u) => u,
            Err(_) => return (StatusCode::BAD_GATEWAY, "Invalid Google userinfo").into_response(),
        },
        _ => return (StatusCode::BAD_GATEWAY, "Google userinfo request failed").into_response(),
    };

    if !info.email_verified {
        return (StatusCode::FORBIDDEN, "Google email is not verified").into_response();
    }
    let Ok(email) = normalize_account(&info.email) else {
        return (StatusCode::BAD_REQUEST, "Invalid email from Google").into_response();
    };

    let auth_res: std::result::Result<(String, String, bool), Failure> = blocking_raw({
        let center = Arc::clone(&center);
        let sub = info.sub;
        move || {
            let now = unix_time();
            let mut db = center.connection()?;
            let tx = db.transaction()?;

            // 1. Existing oauth_identities match
            let mut user_id: Option<String> = tx
                .query_row(
                    "SELECT user_id FROM oauth_identities WHERE provider='google' AND subject=?1",
                    [&sub],
                    |r| r.get(0),
                )
                .optional()?;

            // 2. Match existing verified email account
            if user_id.is_none() {
                user_id = tx
                    .query_row("SELECT id FROM users WHERE email=?1", [&email], |r| r.get(0))
                    .optional()?;
            }

            // 3. Create brand new account for this Google user
            let owner = match user_id {
                Some(id) => id,
                None => {
                    let id = random_token();
                    let dummy_pw = password_hash(&random_token()).map_err(|_| internal("hash"))?;
                    tx.execute(
                        "INSERT INTO users(id,email,hash) VALUES(?1,?2,?3)",
                        params![&id, &email, &dummy_pw],
                    )?;
                    tx.execute(
                        "INSERT OR IGNORE INTO user_roles(user_id,is_admin,provider,created_at) VALUES(?1,0,'google',?2)",
                        params![&id, now],
                    )?;
                    id
                }
            };

            tx.execute(
                "INSERT INTO oauth_identities(provider,subject,user_id,email) VALUES('google',?1,?2,?3)
                 ON CONFLICT(provider,subject) DO UPDATE SET email=excluded.email",
                params![&sub, &owner, &email],
            )?;

            if let Some(code) = device_code {
                tx.execute(
                    "UPDATE device_auth_requests SET user_id=?1 WHERE code=?2 AND user_id IS NULL AND expires_at>?3",
                    params![&owner, &code, now],
                )?;
                tx.commit()?;
                return Ok((String::new(), String::new(), true));
            }

            let token = random_token();
            let refresh_token = random_token();
            tx.execute(
                "INSERT INTO logins(hash,owner,expires) VALUES(?1,?2,?3)",
                params![hash(&token), &owner, now + 43200],
            )?;
            let family = random_token();
            insert_refresh(&tx, &owner, &refresh_token, &family, now)?;
            tx.commit()?;
            Ok((token, refresh_token, false))
        }
    })
    .await;

    match auth_res {
        Ok((_, _, true)) => Html(
            r#"<!doctype html><html lang="ko"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1"><title>인증 완료 — StrokeSpan</title>
<style>body{font-family:-apple-system,BlinkMacSystemFont,"Segoe UI",sans-serif;background:#f6f5f2;color:#18181b;display:flex;align-items:center;justify-content:center;min-height:100vh;margin:0}.card{background:#fff;border:1px solid #e0dcd4;border-radius:14px;padding:32px;max-width:400px;text-align:center}h1{margin:0 0 8px;font-size:20px}p{color:#6b6a66;font-size:14px}</style></head>
<body><div class="card"><h1>Google 인증 완료</h1><p>StrokeSpan 앱으로 돌아가면 자동으로 로그인됩니다. 이 창은 닫으셔도 됩니다.</p></div></body></html>"#,
        )
        .into_response(),
        Ok((token, refresh, false)) => Html(format!(
            r#"<!doctype html><meta charset="utf-8"><script>
localStorage.setItem('strokespan_token', {token:?});
localStorage.setItem('strokespan_refresh', {refresh:?});
window.location.replace('/account');
</script>"#
        ))
        .into_response(),
        Err(_) => (StatusCode::INTERNAL_SERVER_ERROR, "Failed to complete Google sign-in").into_response(),
    }
}
