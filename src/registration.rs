use anyhow::{Context, Result, bail};
use reqwest::StatusCode;
use serde::Deserialize;
use serde_json::{Value, json};

pub struct Request<'a> {
    pub origin: &'a str,
    pub email: &'a str,
    pub password: &'a str,
    pub name: &'a str,
    pub endpoint: &'a str,
    pub fingerprint: &'a str,
}

/// A center that predates persistent identity returns no `host_token`.
#[derive(Debug, Clone)]
pub struct Outcome {
    pub host_id: String,
    pub public_key: String,
    pub code: String,
    pub host_token: Option<String>,
    pub approved: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct CenterDevice {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub online: bool,
    #[serde(default)]
    pub last_seen: u64,
    #[serde(default)]
    pub legacy: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct ApprovalCode {
    pub approved: bool,
    #[serde(default)]
    pub code: String,
    #[serde(default)]
    pub expires_in: u64,
}

/// Short-lived in-memory login session used during initial GUI setup so the user
/// can inspect existing devices and explicitly choose whether to adopt one or
/// register a new PC. The password is never retained.
#[derive(Debug, Clone)]
pub struct AccountSession {
    pub origin: String,
    pub access_token: String,
    pub devices: Vec<CenterDevice>,
}

pub async fn signup_and_list_devices(
    client: &reqwest::Client,
    origin: &str,
    email: &str,
    password: &str,
) -> Result<AccountSession> {
    let response = client
        .post(format!("{origin}/v1/auth/signup"))
        .json(&json!({"email": email, "password": password}))
        .send()
        .await
        .context("reach the login center")?;
    if response.status() == StatusCode::CONFLICT {
        bail!("이미 사용 중인 계정입니다. 로그인 탭을 이용해 주세요.");
    }
    if response.status() == StatusCode::TOO_MANY_REQUESTS {
        bail!("가입 요청이 너무 많습니다. 잠시 후 다시 시도하세요.");
    }
    if response.status() == StatusCode::BAD_REQUEST {
        bail!("계정 형식 또는 비밀번호(8자 이상)를 확인하세요.");
    }
    if !response.status().is_success() {
        bail!("signup failed ({})", response.status());
    }
    let login: Value = response.json().await?;
    let access_token = login["token"]
        .as_str()
        .context("center omitted login token")?
        .to_string();
    Ok(AccountSession {
        origin: origin.to_string(),
        access_token,
        devices: Vec::new(),
    })
}

pub async fn login_and_list_devices(
    client: &reqwest::Client,
    origin: &str,
    email: &str,
    password: &str,
) -> Result<AccountSession> {
    let response = client
        .post(format!("{origin}/v1/auth/login"))
        .json(&json!({"email": email, "password": password}))
        .send()
        .await
        .context("reach the login center")?;
    if response.status() == StatusCode::UNAUTHORIZED {
        bail!("account or password rejected by the login center");
    }
    if response.status() == StatusCode::TOO_MANY_REQUESTS {
        bail!("too many login attempts; please wait a moment and try again");
    }
    if !response.status().is_success() {
        bail!("login failed ({})", response.status());
    }
    let login: Value = response.json().await?;
    let access_token = login["token"]
        .as_str()
        .context("center omitted login token")?
        .to_string();

    let devices_resp = client
        .get(format!("{origin}/v1/devices"))
        .bearer_auth(&access_token)
        .send()
        .await
        .context("fetch existing devices from the login center")?;
    if !devices_resp.status().is_success() {
        let status = devices_resp.status();
        let _ = logout(client, origin, &access_token).await;
        bail!("failed to list existing devices ({status})");
    }
    let devices: Vec<CenterDevice> = devices_resp.json().await.unwrap_or_default();
    Ok(AccountSession {
        origin: origin.to_string(),
        access_token,
        devices,
    })
}

pub async fn logout(client: &reqwest::Client, origin: &str, access_token: &str) {
    let _ = client
        .post(format!("{origin}/v1/auth/logout"))
        .bearer_auth(access_token)
        .send()
        .await;
}

pub async fn register_with_token(
    client: &reqwest::Client,
    origin: &str,
    access_token: &str,
    name: &str,
    endpoint: &str,
    fingerprint: &str,
    existing_host: Option<&str>,
) -> Result<Outcome> {
    let mut body = json!({
        "name": name,
        "endpoint": endpoint,
        "fingerprint": fingerprint,
        "endpoints": [endpoint],
    });
    if let Some(host_id) = existing_host {
        body["host_id"] = json!(host_id);
    }
    let mut response = client
        .post(format!("{origin}/v1/devices"))
        .bearer_auth(access_token)
        .json(&body)
        .send()
        .await
        .context("reach the login center for device registration")?;
    if response.status() == StatusCode::NOT_FOUND && existing_host.is_some() {
        body.as_object_mut().unwrap().remove("host_id");
        response = client
            .post(format!("{origin}/v1/devices"))
            .bearer_auth(access_token)
            .json(&body)
            .send()
            .await
            .context("reach the login center for device registration")?;
    }
    if response.status() == StatusCode::FORBIDDEN {
        bail!("selected device belongs to another account");
    }
    if !response.status().is_success() {
        bail!(
            "the login center rejected device registration ({})",
            response.status()
        );
    }
    let registered: Value = response.json().await?;
    Ok(Outcome {
        host_id: registered["host_id"]
            .as_str()
            .context("center omitted host id")?
            .to_string(),
        public_key: registered["public_key"]
            .as_str()
            .context("center omitted public key")?
            .to_string(),
        code: registered["code"].as_str().unwrap_or_default().to_string(),
        host_token: registered["host_token"]
            .as_str()
            .filter(|token| !token.is_empty())
            .map(str::to_string),
        approved: registered["approved"].as_bool(),
    })
}

pub async fn request_approval(
    client: &reqwest::Client,
    origin: &str,
    host_id: &str,
    host_token: &str,
) -> Result<ApprovalCode> {
    let response = client
        .post(format!("{origin}/v1/devices/{host_id}/approval"))
        .bearer_auth(host_token)
        .send()
        .await
        .context("reach the login center for approval code")?;
    if response.status() == StatusCode::UNAUTHORIZED || response.status() == StatusCode::FORBIDDEN {
        bail!("host authorization rejected while renewing approval code");
    }
    if response.status() == StatusCode::TOO_MANY_REQUESTS {
        bail!("approval code refresh rate limited; wait a minute and try again");
    }
    if !response.status().is_success() {
        bail!(
            "the login center rejected approval code refresh ({})",
            response.status()
        );
    }
    response
        .json::<ApprovalCode>()
        .await
        .context("decode approval response")
}

/// Signs in once and registers this PC. `existing_host` is only set for an
/// explicit re-registration; losing the response leaves the host with a stale
/// token and a clear re-registration path instead of a silent new device.
pub async fn register(
    client: &reqwest::Client,
    request: &Request<'_>,
    existing_host: Option<&str>,
) -> Result<Outcome> {
    let login: Value = client
        .post(format!("{}/v1/auth/login", request.origin))
        .json(&json!({"email": request.email, "password": request.password}))
        .send()
        .await
        .context("reach the login center")?
        .error_for_status()
        .context("the login center rejected the account")?
        .json()
        .await?;
    let token = login["token"]
        .as_str()
        .context("center omitted login token")?
        .to_string();

    let mut body = json!({
        "name": request.name,
        "endpoint": request.endpoint,
        "fingerprint": request.fingerprint,
        "endpoints": [request.endpoint],
    });
    if let Some(host_id) = existing_host {
        body["host_id"] = json!(host_id);
    }
    let mut response = client
        .post(format!("{}/v1/devices", request.origin))
        .bearer_auth(&token)
        .json(&body)
        .send()
        .await?;
    if response.status() == StatusCode::NOT_FOUND && existing_host.is_some() {
        // The center no longer knows this PC (restored database or removed
        // device). Register as new so the user gets a fresh pairing code.
        body.as_object_mut().unwrap().remove("host_id");
        response = client
            .post(format!("{}/v1/devices", request.origin))
            .bearer_auth(&token)
            .json(&body)
            .send()
            .await?;
    }
    if !response.status().is_success() {
        bail!(
            "the login center rejected device registration ({})",
            response.status()
        );
    }
    let registered: Value = response.json().await?;
    let _ = client
        .post(format!("{}/v1/auth/logout", request.origin))
        .bearer_auth(&token)
        .send()
        .await;

    Ok(Outcome {
        host_id: registered["host_id"]
            .as_str()
            .context("center omitted host id")?
            .to_string(),
        public_key: registered["public_key"]
            .as_str()
            .context("center omitted public key")?
            .to_string(),
        code: registered["code"].as_str().unwrap_or_default().to_string(),
        host_token: registered["host_token"]
            .as_str()
            .filter(|token| !token.is_empty())
            .map(str::to_string),
        approved: registered["approved"].as_bool(),
    })
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use axum::{Json, Router, extract::State, http::StatusCode, routing::post};
    use serde_json::{Value, json};
    use tokio::net::TcpListener;

    use super::*;

    struct Stub {
        requests: Mutex<Vec<Value>>,
        response: Value,
        reject_existing: bool,
    }

    async fn start(response: Value, reject_existing: bool) -> (String, Arc<Stub>) {
        let stub = Arc::new(Stub {
            requests: Mutex::default(),
            response,
            reject_existing,
        });
        let app = Router::new()
            .route(
                "/v1/auth/login",
                post(|| async { Json(json!({"token": "access"})) }),
            )
            .route(
                "/v1/devices",
                post(
                    |State(stub): State<Arc<Stub>>, Json(body): Json<Value>| async move {
                        stub.requests.lock().unwrap().push(body.clone());
                        if stub.reject_existing && body.get("host_id").is_some() {
                            return (StatusCode::NOT_FOUND, Json(json!({})));
                        }
                        (StatusCode::OK, Json(stub.response.clone()))
                    },
                ),
            )
            .route("/v1/auth/logout", post(|| async { Json(true) }))
            .with_state(Arc::clone(&stub));
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        (format!("http://{address}"), stub)
    }

    const FINGERPRINT: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

    fn request(origin: &str) -> Request<'_> {
        Request {
            origin,
            email: "operator01",
            password: "original-password",
            name: "Work PC",
            endpoint: "wss://192.168.1.5:45902/session",
            fingerprint: FINGERPRINT,
        }
    }

    fn persistent() -> Value {
        json!({
            "host_id": "host-1",
            "public_key": "center-key",
            "code": "123456",
            "host_token": "token-1",
            "approved": false,
        })
    }

    #[tokio::test]
    async fn registers_and_returns_token() {
        let (origin, stub) = start(persistent(), false).await;
        let outcome = register(&reqwest::Client::new(), &request(&origin), None)
            .await
            .unwrap();
        assert_eq!(outcome.host_id, "host-1");
        assert_eq!(outcome.host_token.as_deref(), Some("token-1"));
        assert_eq!(outcome.code, "123456");
        assert_eq!(stub.requests.lock().unwrap().len(), 1);
    }

    #[tokio::test]
    async fn missing_token_marks_legacy_center() {
        let (origin, _) = start(
            json!({"host_id": "host-1", "public_key": "key", "code": "123456"}),
            false,
        )
        .await;
        let outcome = register(&reqwest::Client::new(), &request(&origin), None)
            .await
            .unwrap();
        assert_eq!(outcome.host_token, None);
    }

    #[tokio::test]
    async fn rejected_existing_host_retries_as_new_device() {
        let (origin, stub) = start(persistent(), true).await;
        let outcome = register(
            &reqwest::Client::new(),
            &request(&origin),
            Some("stale-host"),
        )
        .await
        .unwrap();
        let requests = stub.requests.lock().unwrap();
        assert_eq!(requests.len(), 2);
        assert_eq!(requests[0]["host_id"], "stale-host");
        assert!(requests[1].get("host_id").is_none());
        assert_eq!(outcome.host_id, "host-1");
    }

    #[tokio::test]
    async fn rejected_credentials_are_an_error() {
        let app = Router::new().route(
            "/v1/auth/login",
            post(|| async { StatusCode::UNAUTHORIZED }),
        );
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let origin = format!("http://{address}");
        assert!(
            register(&reqwest::Client::new(), &request(&origin), None)
                .await
                .is_err()
        );
    }
}
