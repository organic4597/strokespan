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
    heartbeat: StatusCode,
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
        heartbeat: StatusCode::OK,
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
                let st = s.lock().unwrap();
                (st.heartbeat, Json(json!({"last_seen": 1000, "approved": st.approved})))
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
        mic_input_enabled: true,
        mic_output_device: None,
        quality_preset: pencil_display::profile::QualityPreset::Balanced,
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

#[tokio::test]
async fn rejected_heartbeat_disconnects_client_and_closes_listener_until_reauth() {
    use futures_util::StreamExt;
    use pencil_display::authorization::{Authority, unix_time};
    use tokio_tungstenite::{
        Connector, connect_async_tls_with_config, tungstenite::client::IntoClientRequest,
    };
    let (origin, state) = start_stub_center(true).await;
    let authority = Authority::generate().unwrap();
    state.lock().unwrap().public_key = authority.public_key();
    let dir = TempDir::new();
    let profile = test_profile(&origin);
    let display = DisplayRect::new(0, 0, 1920, 1080).unwrap();
    let host = RunningHost::register_and_start(
        &dir.0,
        &profile,
        "temp-access",
        None,
        Arc::new(DummyBackend),
        display,
        Duration::from_millis(50),
    )
    .await
    .unwrap();
    let identity = Identity::load(&dir.0).unwrap().unwrap();
    let addr = host.snapshot().listen_addr.unwrap();
    let ticket = authority
        .issue(host.host_id(), &identity.fingerprint, unix_time())
        .unwrap();
    let mut request = format!("wss://{addr}/session")
        .into_client_request()
        .unwrap();
    request
        .headers_mut()
        .insert("authorization", format!("Bearer {ticket}").parse().unwrap());
    let mut roots = rustls::RootCertStore::empty();
    roots.add(identity.cert_der.clone().into()).unwrap();
    let config = rustls::ClientConfig::builder()
        .with_root_certificates(roots)
        .with_no_client_auth();
    let (mut ws, _) = connect_async_tls_with_config(
        request,
        None,
        false,
        Some(Connector::Rustls(Arc::new(config))),
    )
    .await
    .unwrap();
    let mut rx = host.snapshot_rx();
    tokio::time::timeout(Duration::from_secs(3), async {
        rx.wait_for(|s| matches!(s.phase, HostPhase::Connected { .. }))
            .await
            .unwrap();
        state.lock().unwrap().heartbeat = StatusCode::FORBIDDEN;
        rx.wait_for(|s| matches!(s.phase, HostPhase::ReauthRequired { .. }))
            .await
            .unwrap();
        while let Some(Ok(msg)) = ws.next().await {
            if msg.is_close() {
                break;
            }
        }
        assert!(tokio::net::TcpStream::connect(&addr).await.is_err());
    })
    .await
    .unwrap();
    let _ = host.renew_approval().await;
    assert!(matches!(
        host.snapshot().phase,
        HostPhase::ReauthRequired { .. }
    ));
    host.stop().await;
    state.lock().unwrap().heartbeat = StatusCode::UNAUTHORIZED;
    let host = RunningHost::start_saved(
        &dir.0,
        &profile,
        Arc::new(DummyBackend),
        display,
        Duration::from_secs(30),
    )
    .await
    .unwrap();
    assert!(matches!(
        host.snapshot().phase,
        HostPhase::ReauthRequired { .. }
    ));
    assert!(tokio::net::TcpStream::connect(&addr).await.is_err());
    host.stop().await;
    assert_eq!(Identity::load(&dir.0).unwrap(), Some(identity));

    state.lock().unwrap().heartbeat = StatusCode::SERVICE_UNAVAILABLE;
    let host = RunningHost::start_saved(
        &dir.0,
        &profile,
        Arc::new(DummyBackend),
        display,
        Duration::from_secs(30),
    )
    .await
    .unwrap();
    assert!(matches!(
        host.snapshot().phase,
        HostPhase::RetryingNetwork { .. }
    ));
    assert!(tokio::net::TcpStream::connect(&addr).await.is_ok());
    host.stop().await;
}

#[test]
fn connection_policy_only_rebinds_auto_wireless_on_a_new_lan_address() {
    use pencil_display::host_runtime::{ConnectionPolicy, HostSnapshot};
    let mut profile = Profile::default();
    let mut snapshot = HostSnapshot {
        phase: HostPhase::Connected { peer: None },
        listen_addr: Some("192.168.1.10:45902".into()),
        ..Default::default()
    };
    let new_ip = Some("192.168.1.11".parse().unwrap());
    let wireless = ConnectionPolicy::new(false, false, true);
    assert!(!wireless.can_start());
    assert!(wireless.can_replace());
    assert!(wireless.should_rebind(&profile, &snapshot, new_ip));
    assert!(!wireless.should_rebind(&profile, &snapshot, None));
    assert!(!wireless.should_rebind(&profile, &snapshot, Some("192.168.1.10".parse().unwrap())));
    let idle = ConnectionPolicy::new(false, false, false);
    assert!(idle.can_start());
    assert!(!idle.should_rebind(&profile, &snapshot, new_ip));
    for blocked in [
        ConnectionPolicy::new(true, false, true),
        ConnectionPolicy::new(false, true, false),
    ] {
        assert!(!blocked.can_start());
        assert!(!blocked.can_replace());
        assert!(!blocked.should_rebind(&profile, &snapshot, new_ip));
    }
    profile.listen_ip = Some("192.168.1.10".into());
    assert!(!wireless.should_rebind(&profile, &snapshot, new_ip));
    profile.listen_ip = None;
    snapshot.phase = HostPhase::ReauthRequired {
        reason: "rejected".into(),
    };
    assert!(!wireless.should_rebind(&profile, &snapshot, new_ip));
}

#[tokio::test]
async fn cli_heartbeat_rejection_returns_reauth_error_and_releases_port() {
    use pencil_display::heartbeat::{self, Reporter};
    use pencil_display::session::{BoundSessionServer, SessionServerOptions};
    let (origin, state) = start_stub_center(true).await;
    state.lock().unwrap().heartbeat = StatusCode::UNAUTHORIZED;
    let server = BoundSessionServer::bind(
        SessionServerOptions::new(
            "127.0.0.1:0".parse().unwrap(),
            DisplayRect::new(0, 0, 1920, 1080).unwrap(),
            Duration::from_millis(33),
        ),
        Arc::new(DummyBackend),
    )
    .unwrap();
    let addr = server.address();
    let reporter = Reporter {
        origin,
        host_id: "host-1".into(),
        token: "revoked".into(),
        endpoints: vec![format!("wss://{addr}/session")],
        fingerprint: Some(server.fingerprint().into()),
        name: None,
    };
    let result = tokio::time::timeout(
        Duration::from_secs(3),
        heartbeat::serve(server, &reqwest::Client::new(), reporter),
    )
    .await
    .unwrap();
    assert!(result.unwrap_err().to_string().contains("--reregister"));
    assert!(TcpListener::bind(addr).await.is_ok());
}
