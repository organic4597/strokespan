use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crate::session::{BoundSessionServer, SessionControl};
use serde_json::json;

pub const REAUTH_MESSAGE: &str = "Host authorization rejected. Sign in again with --center, --email and --reregister; the saved identity was kept.";
const UNSUPPORTED_MESSAGE: &str = "This center has no heartbeat support. Restart with --center and --email for legacy registration; the saved identity was kept.";

pub(crate) async fn revoke(
    handle: &axum_server::Handle<std::net::SocketAddr>,
    control: &SessionControl,
) {
    handle.shutdown();
    control.stop().await;
}

pub async fn revoke_before_serve(server: &BoundSessionServer) {
    revoke(&server.handle(), &server.control).await;
}

pub async fn serve(
    server: BoundSessionServer,
    client: &reqwest::Client,
    reporter: Reporter,
) -> anyhow::Result<()> {
    let handle = server.handle();
    let control = server.control.clone();
    let serving = server.serve();
    tokio::pin!(serving);
    tokio::select! {
        result = &mut serving => result,
        result = report(client, reporter) => {
            if let Err(rejected) = result {
                let _ = tokio::join!(revoke(&handle, &control), serving);
                return Err(rejected);
            }
            eprintln!("{UNSUPPORTED_MESSAGE}");
            serving.await
        }
    }
}

const INTERVAL: Duration = Duration::from_secs(30);

pub struct Reporter {
    pub origin: String,
    pub host_id: String,
    pub token: String,
    pub endpoints: Vec<String>,
    pub fingerprint: Option<String>,
    pub name: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Beat {
    Ok { approved: Option<bool> },
    Unauthorized,
    Unsupported,
    Retry,
}

#[derive(serde::Deserialize)]
struct BeatResponse {
    #[serde(default)]
    approved: Option<bool>,
}

/// Backoff after a failed beat. 401/403 never reaches this.
pub fn next_delay(attempt: u32) -> Duration {
    Duration::from_secs(match attempt {
        0 | 1 => 5,
        2 => 10,
        3 => 20,
        4 => 40,
        _ => 60,
    })
}

fn jitter() -> Duration {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.subsec_nanos() as u64)
        .unwrap_or(0);
    Duration::from_millis(nanos % 5000)
}

pub async fn beat(client: &reqwest::Client, reporter: &Reporter) -> Beat {
    let body = json!({
        "endpoints": reporter.endpoints,
        "fingerprint": reporter.fingerprint,
        "name": reporter.name,
    });
    match client
        .post(format!(
            "{}/v1/devices/{}/heartbeat",
            reporter.origin, reporter.host_id
        ))
        .bearer_auth(&reporter.token)
        .json(&body)
        .send()
        .await
    {
        Ok(response) if response.status().is_success() => {
            let approved = response
                .json::<BeatResponse>()
                .await
                .ok()
                .and_then(|body| body.approved);
            Beat::Ok { approved }
        }
        Ok(response) if response.status() == reqwest::StatusCode::NOT_FOUND => Beat::Unsupported,
        Ok(response)
            if response.status() == reqwest::StatusCode::UNAUTHORIZED
                || response.status() == reqwest::StatusCode::FORBIDDEN =>
        {
            Beat::Unauthorized
        }
        _ => Beat::Retry,
    }
}

/// Reports until the center rejects the token. Never deletes the identity.
pub async fn run(client: &reqwest::Client, reporter: Reporter) -> anyhow::Result<()> {
    report(client, reporter).await?;
    anyhow::bail!(UNSUPPORTED_MESSAGE)
}

// Only an explicit rejection is terminal for the session; legacy centers lack heartbeat.
async fn report(client: &reqwest::Client, reporter: Reporter) -> anyhow::Result<()> {
    let mut attempt = 0;
    loop {
        match beat(client, &reporter).await {
            Beat::Ok { .. } => {
                attempt = 0;
                tokio::time::sleep(INTERVAL + jitter()).await;
            }
            Beat::Unauthorized => anyhow::bail!(REAUTH_MESSAGE),
            Beat::Unsupported => return Ok(()),
            Beat::Retry => {
                attempt += 1;
                tokio::time::sleep(next_delay(attempt) + jitter()).await;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use axum::{Json, Router, extract::State, http::StatusCode, routing::post};
    use serde_json::Value;
    use tokio::net::TcpListener;

    use super::*;

    #[test]
    fn backoff_is_capped() {
        let delays: Vec<u64> = (0..7)
            .map(|attempt| next_delay(attempt).as_secs())
            .collect();
        assert_eq!(delays, [5, 5, 10, 20, 40, 60, 60]);
    }

    type Seen = Arc<Mutex<Vec<(Option<String>, Value)>>>;

    async fn stub(status: StatusCode) -> (String, Seen) {
        let seen: Seen = Arc::new(Mutex::new(Vec::new()));
        let app = Router::new()
            .route(
                "/v1/devices/host-1/heartbeat",
                post(
                    move |State(seen): State<Seen>,
                          headers: axum::http::HeaderMap,
                          Json(body): Json<Value>| async move {
                        let authorization = headers
                            .get("Authorization")
                            .and_then(|value| value.to_str().ok())
                            .map(str::to_string);
                        seen.lock().unwrap().push((authorization, body));
                        status
                    },
                ),
            )
            .with_state(Arc::clone(&seen));
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        (format!("http://{address}"), seen)
    }

    fn reporter(origin: String) -> Reporter {
        Reporter {
            origin,
            host_id: "host-1".into(),
            token: "token-1".into(),
            endpoints: vec!["wss://192.168.1.5:45902/session".into()],
            fingerprint: Some("a".repeat(64)),
            name: None,
        }
    }

    #[tokio::test]
    async fn beat_sends_token_and_endpoints() {
        let (origin, seen) = stub(StatusCode::OK).await;
        assert_eq!(
            beat(&reqwest::Client::new(), &reporter(origin)).await,
            Beat::Ok { approved: None }
        );
        let seen = seen.lock().unwrap();
        assert_eq!(seen[0].0.as_deref(), Some("Bearer token-1"));
        assert_eq!(seen[0].1["endpoints"][0], "wss://192.168.1.5:45902/session");
    }

    #[tokio::test]
    async fn unauthorized_stops_the_loop() {
        let (origin, seen) = stub(StatusCode::UNAUTHORIZED).await;
        let result = tokio::time::timeout(
            Duration::from_secs(2),
            run(&reqwest::Client::new(), reporter(origin)),
        )
        .await
        .unwrap();
        assert!(result.unwrap_err().to_string().contains("--reregister"));
        assert_eq!(seen.lock().unwrap().len(), 1);
    }

    #[tokio::test]
    async fn legacy_center_stops_instead_of_retrying_heartbeat() {
        let (origin, seen) = stub(StatusCode::NOT_FOUND).await;
        let result = tokio::time::timeout(
            Duration::from_secs(2),
            run(&reqwest::Client::new(), reporter(origin)),
        )
        .await;
        assert!(
            result.is_ok(),
            "404 must not enter the transient retry loop"
        );
        assert_eq!(seen.lock().unwrap().len(), 1);
    }

    #[tokio::test]
    async fn heartbeat_distinguishes_legacy_auth_and_transient_errors() {
        for (status, expected) in [
            (StatusCode::NOT_FOUND, Beat::Unsupported),
            (StatusCode::FORBIDDEN, Beat::Unauthorized),
            (StatusCode::SERVICE_UNAVAILABLE, Beat::Retry),
        ] {
            let (origin, _) = stub(status).await;
            assert_eq!(
                beat(&reqwest::Client::new(), &reporter(origin)).await,
                expected
            );
        }
    }

    #[tokio::test]
    async fn beat_parses_approval_status_when_present() {
        let app = Router::new().route(
            "/v1/devices/host-1/heartbeat",
            post(|| async { Json(json!({ "last_seen": 123, "approved": true })) }),
        );
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        assert_eq!(
            beat(
                &reqwest::Client::new(),
                &reporter(format!("http://{address}"))
            )
            .await,
            Beat::Ok {
                approved: Some(true)
            }
        );
    }
}
