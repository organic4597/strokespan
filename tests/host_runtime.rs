use std::fs;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::{
    Json, Router,
    extract::State,
    http::StatusCode,
    routing::{get, post},
};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use pencil_display::host_runtime::RunningHost;
use pencil_display::identity::Identity;
use pencil_display::profile::{HostPhase, Profile};
use pencil_display::protocol::{DisplayRect, PixelPen};
use pencil_display::registration;
use pencil_display::session::{FrameSource, PenSink, SessionBackend, create_identity_tls};
use ring::signature::{Ed25519KeyPair, KeyPair};
use serde_json::{Value, json};
use tokio::net::TcpListener;

struct TempDir(PathBuf);

impl TempDir {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!(
            "strokespan-runtime-{}",
            uuid::Uuid::new_v4().simple()
        ));
        fs::create_dir(&path).unwrap();
        Self(path)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

struct DummyBackend;
struct DummyFrame;
struct DummyPen;

impl FrameSource for DummyFrame {
    fn next_jpeg(&mut self) -> anyhow::Result<Option<Vec<u8>>> {
        Ok(None)
    }
}
impl PenSink for DummyPen {
    fn inject(&mut self, _pen: PixelPen) -> anyhow::Result<()> {
        Ok(())
    }
}
impl SessionBackend for DummyBackend {
    fn open_capture(&self, _display: DisplayRect) -> anyhow::Result<Box<dyn FrameSource>> {
        Ok(Box::new(DummyFrame))
    }
    fn open_pen(&self) -> anyhow::Result<Box<dyn PenSink>> {
        Ok(Box::new(DummyPen))
    }
}

struct StubState {
    approved: bool,
    approval_calls: u32,
    register_calls: Vec<Value>,
    logout_calls: u32,
    public_key: String,
}

async fn start_stub_center(initial_approved: bool) -> (String, Arc<Mutex<StubState>>) {
    let rng = ring::rand::SystemRandom::new();
    let pkcs8 = Ed25519KeyPair::generate_pkcs8(&rng).unwrap();
    let key = Ed25519KeyPair::from_pkcs8(pkcs8.as_ref()).unwrap();
    let public_key = URL_SAFE_NO_PAD.encode(key.public_key().as_ref());

    let state = Arc::new(Mutex::new(StubState {
        approved: initial_approved,
        approval_calls: 0,
        register_calls: Vec::new(),
        logout_calls: 0,
        public_key,
    }));

    let app = Router::new()
        .route(
            "/v1/auth/login",
            post(|| async { Json(json!({"token": "temp-access"})) }),
        )
        .route(
            "/v1/auth/logout",
            post(|State(s): State<Arc<Mutex<StubState>>>| async move {
                s.lock().unwrap().logout_calls += 1;
                Json(true)
            }),
        )
        .route(
            "/v1/devices",
            get(|| async {
                Json(json!([
                    {"id": "legacy-1", "name": "Old PC", "online": false, "last_seen": 0, "legacy": true}
                ]))
            })
            .post(|State(s): State<Arc<Mutex<StubState>>>, Json(body): Json<Value>| async move {
                let mut st = s.lock().unwrap();
                st.register_calls.push(body.clone());
                let host_id = body
                    .get("host_id")
                    .and_then(|v| v.as_str())
                    .unwrap_or("new-host-1")
                    .to_string();
                let approved = st.approved;
                Json(json!({
                    "host_id": host_id,
                    "public_key": st.public_key,
                    "code": if approved { "" } else { "654321" },
                    "host_token": "host-tok-1",
                    "approved": approved
                }))
            }),
        )
        .route(
            "/v1/devices/{id}/heartbeat",
            post(|State(s): State<Arc<Mutex<StubState>>>| async move {
                let approved = s.lock().unwrap().approved;
                (StatusCode::OK, Json(json!({"last_seen": 1000, "approved": approved})))
            }),
        )
        .route(
            "/v1/devices/{id}/approval",
            post(|State(s): State<Arc<Mutex<StubState>>>| async move {
                let mut st = s.lock().unwrap();
                st.approval_calls += 1;
                if st.approved {
                    Json(json!({"approved": true, "code": "", "expires_in": 0}))
                } else {
                    let code = format!("{:06}", 100000 + st.approval_calls);
                    Json(json!({"approved": false, "code": code, "expires_in": 300}))
                }
            }),
        )
        .with_state(Arc::clone(&state));

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (format!("http://{addr}"), state)
}

fn free_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

fn test_profile(origin: &str) -> Profile {
    Profile {
        center_origin: origin.to_string(),
        account: "operator01".into(),
        device_name: "Studio PC".into(),
        listen_ip: Some("127.0.0.1".into()),
        listen_port: free_port(),
        monitor_index: 0,
        fps: 30,
        max_dim: 1280,
        jpeg_quality: 75,
        minimize_to_tray: true,
        audio_mirror: true,
    }
}

#[tokio::test]
async fn saved_pending_identity_renews_code_without_registration_and_transitions_on_approval() {
    let (origin, state) = start_stub_center(false).await;
    let dir = TempDir::new();
    let tls = create_identity_tls("127.0.0.1").unwrap();
    let pub_key = state.lock().unwrap().public_key.clone();
    let identity = Identity {
        host_id: "host-existing".into(),
        host_token: "host-tok-1".into(),
        origin: origin.clone(),
        center_key: pub_key,
        fingerprint: tls.fingerprint,
        cert_ip: tls.cert_ip,
        cert_der: tls.cert_der,
        key_der: tls.key_der,
    };
    identity.save(&dir.0).unwrap();

    let profile = test_profile(&origin);
    let host = RunningHost::start_saved(
        &dir.0,
        &profile,
        Arc::new(DummyBackend),
        DisplayRect::new(0, 0, 1920, 1080).unwrap(),
        Duration::from_millis(80),
    )
    .await
    .unwrap();

    assert_eq!(state.lock().unwrap().register_calls.len(), 0);
    assert_eq!(state.lock().unwrap().approval_calls, 1);
    match &host.snapshot().phase {
        HostPhase::PendingApproval { code, .. } => assert_eq!(code, "100001"),
        other => panic!("expected PendingApproval, got {other:?}"),
    }

    // Simulate approval on the center and wait for heartbeat loop to transition to WaitingForIpad
    state.lock().unwrap().approved = true;
    let mut rx = host.snapshot_rx();
    tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            if rx.borrow().phase == HostPhase::WaitingForIpad {
                break;
            }
            rx.changed().await.unwrap();
        }
    })
    .await
    .expect("should transition to WaitingForIpad after approval");

    host.stop().await;
    // Stopping must release the ticket store so a subsequent restart succeeds cleanly
    let host2 = RunningHost::start_saved(
        &dir.0,
        &profile,
        Arc::new(DummyBackend),
        DisplayRect::new(0, 0, 1920, 1080).unwrap(),
        Duration::from_secs(30),
    )
    .await
    .unwrap();
    assert_eq!(host2.snapshot().phase, HostPhase::WaitingForIpad);
    host2.stop().await;
}

#[tokio::test]
async fn origin_mismatch_fails_without_deleting_identity() {
    let (origin, state) = start_stub_center(true).await;
    let dir = TempDir::new();
    let tls = create_identity_tls("127.0.0.1").unwrap();
    let identity = Identity {
        host_id: "host-existing".into(),
        host_token: "host-tok-1".into(),
        origin: "https://other-center.example".into(),
        center_key: state.lock().unwrap().public_key.clone(),
        fingerprint: tls.fingerprint,
        cert_ip: tls.cert_ip,
        cert_der: tls.cert_der,
        key_der: tls.key_der,
    };
    identity.save(&dir.0).unwrap();

    let profile = test_profile(&origin);
    let err = RunningHost::start_saved(
        &dir.0,
        &profile,
        Arc::new(DummyBackend),
        DisplayRect::new(0, 0, 1920, 1080).unwrap(),
        Duration::from_secs(30),
    )
    .await;
    assert!(err.is_err());
    assert_eq!(Identity::load(&dir.0).unwrap(), Some(identity));
}

#[tokio::test]
async fn adopting_existing_host_id_reuses_id_and_logs_out_temp_session() {
    let (origin, state) = start_stub_center(false).await;
    let dir = TempDir::new();
    let client = reqwest::Client::new();
    let session = registration::login_and_list_devices(&client, &origin, "operator01", "pw")
        .await
        .unwrap();
    assert_eq!(session.devices.len(), 1);
    assert_eq!(session.devices[0].id, "legacy-1");
    assert!(session.devices[0].legacy);

    let profile = test_profile(&origin);
    let host = RunningHost::register_and_start(
        &dir.0,
        &profile,
        &session.access_token,
        Some("legacy-1"),
        Arc::new(DummyBackend),
        DisplayRect::new(0, 0, 1920, 1080).unwrap(),
        Duration::from_secs(30),
    )
    .await
    .unwrap();

    assert_eq!(host.host_id(), "legacy-1");
    assert_eq!(state.lock().unwrap().logout_calls, 1);
    {
        let st = state.lock().unwrap();
        assert_eq!(st.register_calls.len(), 1);
        assert_eq!(st.register_calls[0]["host_id"], "legacy-1");
    }
    assert_eq!(Identity::load(&dir.0).unwrap().unwrap().host_id, "legacy-1");

    host.stop().await;
}
