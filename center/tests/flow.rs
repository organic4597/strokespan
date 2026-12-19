use axum::{
    body::Body,
    http::{Request, StatusCode},
};
use http_body_util::BodyExt;
use pencil_display::authorization::{Authority, DirectVerifier, unix_time};
use serde_json::{Value, json};
use std::sync::Arc;
use strokespan_center::Center;
use tower::ServiceExt;

#[tokio::test]
async fn heartbeat_updates_device_name() {
    let fixture = AdminFixture::new();
    let token = login_token(&fixture.center, "operator01", "original-password").await;
    let (_, host) = call(
        &fixture.center,
        "POST",
        "/v1/devices",
        Some(&token),
        registration("Work PC", None, None),
    )
    .await;
    assert_eq!(
        call(
            &fixture.center,
            "POST",
            "/v1/pairing/redeem",
            Some(&token),
            json!({"code": host["code"]})
        )
        .await
        .0,
        StatusCode::OK
    );
    let path = format!(
        "/v1/devices/{}/heartbeat",
        host["host_id"].as_str().unwrap()
    );
    let (status, _) = call(
        &fixture.center,
        "POST",
        &path,
        Some(host["host_token"].as_str().unwrap()),
        json!({"name": "Studio Desktop"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (_, devices) = call(
        &fixture.center,
        "GET",
        "/v1/devices",
        Some(&token),
        json!({}),
    )
    .await;
    assert_eq!(devices[0]["name"], "Studio Desktop");
}

#[tokio::test]
async fn pending_host_renews_approval_without_login_or_new_registration() {
    let fixture = AdminFixture::new();
    let token = login_token(&fixture.center, "operator01", "original-password").await;
    let (_, host) = call(
        &fixture.center,
        "POST",
        "/v1/devices",
        Some(&token),
        registration("Work PC", None, None),
    )
    .await;
    let host_id = host["host_id"].as_str().unwrap();
    let path = format!("/v1/devices/{host_id}/approval");
    let (status, approval) = call(
        &fixture.center,
        "POST",
        &path,
        Some(host["host_token"].as_str().unwrap()),
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(approval["approved"], false);
    assert_eq!(approval["expires_in"], 300);
    assert_eq!(approval["code"].as_str().unwrap().len(), 6);
    assert_ne!(approval["code"], host["code"]);
    let (status, _) = call(
        &fixture.center,
        "POST",
        "/v1/pairing/redeem",
        Some(&token),
        json!({"code":host["code"]}),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (status, _) = call(
        &fixture.center,
        "POST",
        "/v1/pairing/redeem",
        Some(&token),
        json!({"code":approval["code"]}),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (_, devices) = call(
        &fixture.center,
        "GET",
        "/v1/devices",
        Some(&token),
        json!({}),
    )
    .await;
    assert_eq!(devices.as_array().unwrap().len(), 1);
    assert_eq!(devices[0]["id"], host_id);
    let (_, approval) = call(
        &fixture.center,
        "POST",
        &path,
        Some(host["host_token"].as_str().unwrap()),
        json!({}),
    )
    .await;
    assert_eq!(approval, json!({"approved":true,"code":"","expires_in":0}));
}

#[tokio::test]
async fn approval_authenticates_before_charging_the_hosts_quota() {
    let fixture = AdminFixture::new();
    let token = login_token(&fixture.center, "operator01", "original-password").await;
    let (_, host) = call(
        &fixture.center,
        "POST",
        "/v1/devices",
        Some(&token),
        registration("Work PC", None, None),
    )
    .await;
    let (_, other) = call(
        &fixture.center,
        "POST",
        "/v1/devices",
        Some(&token),
        registration("Other PC", None, None),
    )
    .await;
    let path = format!("/v1/devices/{}/approval", host["host_id"].as_str().unwrap());
    for _ in 0..6 {
        assert_eq!(
            call(
                &fixture.center,
                "POST",
                &path,
                Some(other["host_token"].as_str().unwrap()),
                json!({})
            )
            .await
            .0,
            StatusCode::UNAUTHORIZED
        );
    }
    for _ in 0..5 {
        assert_eq!(
            call(
                &fixture.center,
                "POST",
                &path,
                Some(host["host_token"].as_str().unwrap()),
                json!({})
            )
            .await
            .0,
            StatusCode::OK
        );
    }
    assert_eq!(
        call(
            &fixture.center,
            "POST",
            &path,
            Some(host["host_token"].as_str().unwrap()),
            json!({})
        )
        .await
        .0,
        StatusCode::TOO_MANY_REQUESTS
    );
}

#[tokio::test]
async fn heartbeat_exposes_approval_and_device_list_marks_modern_identity() {
    let fixture = AdminFixture::new();
    let token = login_token(&fixture.center, "operator01", "original-password").await;
    let (_, host) = call(
        &fixture.center,
        "POST",
        "/v1/devices",
        Some(&token),
        registration("Work PC", None, None),
    )
    .await;
    let path = format!(
        "/v1/devices/{}/heartbeat",
        host["host_id"].as_str().unwrap()
    );
    let (_, seen) = call(
        &fixture.center,
        "POST",
        &path,
        Some(host["host_token"].as_str().unwrap()),
        json!({}),
    )
    .await;
    assert_eq!(seen["approved"], false);
    assert_eq!(
        call(
            &fixture.center,
            "POST",
            "/v1/pairing/redeem",
            Some(&token),
            json!({"code":host["code"]})
        )
        .await
        .0,
        StatusCode::OK
    );
    let (_, seen) = call(
        &fixture.center,
        "POST",
        &path,
        Some(host["host_token"].as_str().unwrap()),
        json!({}),
    )
    .await;
    assert_eq!(seen["approved"], true);
    let (_, devices) = call(
        &fixture.center,
        "GET",
        "/v1/devices",
        Some(&token),
        json!({}),
    )
    .await;
    assert_eq!(devices[0]["legacy"], false);

    // Insert a legacy host row without host_state and verify GET /v1/devices marks legacy=true, online=false.
    let db = rusqlite::Connection::open(fixture.dir.join("center.sqlite")).unwrap();
    let owner_id: String = db
        .query_row("SELECT id FROM users WHERE email=?1", ["operator01"], |r| {
            r.get(0)
        })
        .unwrap();
    db.execute(
        "INSERT INTO hosts(id,owner,name,endpoint,fingerprint,code_hash,code_expires) VALUES (?1,?2,?3,?4,?5,?6,?7)",
        rusqlite::params![
            "legacy-host-1",
            owner_id,
            "Legacy PC",
            "wss://192.168.1.9:45902/session",
            "b".repeat(64),
            "h2",
            0i64
        ],
    ).unwrap();
    drop(db);
    let (_, devices) = call(
        &fixture.center,
        "GET",
        "/v1/devices",
        Some(&token),
        json!({}),
    )
    .await;
    let legacy_dev = devices
        .as_array()
        .unwrap()
        .iter()
        .find(|d| d["id"] == "legacy-host-1")
        .expect("legacy device listed");
    assert_eq!(legacy_dev["legacy"], true);
    assert_eq!(legacy_dev["online"], false);
}

struct AdminFixture {
    center: Arc<Center>,
    dir: TestDirectory,
}

struct TestDirectory(std::path::PathBuf);

impl TestDirectory {
    fn join(&self, name: &str) -> std::path::PathBuf {
        self.0.join(name)
    }
}

impl Drop for TestDirectory {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

impl AdminFixture {
    fn new() -> Self {
        let dir = std::env::temp_dir().join(format!("strokespan-admin-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&dir).unwrap();
        let key = Authority::generate_pkcs8().unwrap();
        std::fs::write(dir.join("center.key"), &key).unwrap();
        let center = Center::open(&dir.join("center.sqlite"), &key).unwrap();
        center.add_user("Operator01", "original-password").unwrap();
        center.add_user("other02", "other-password").unwrap();
        Self {
            center,
            dir: TestDirectory(dir),
        }
    }

    fn run(&self, args: &[&str], password: Option<&str>) -> std::process::Output {
        use std::io::Write;
        use std::process::{Command, Stdio};
        let mut child = Command::new(env!("CARGO_BIN_EXE_strokespan-center"))
            .arg("--database")
            .arg(self.dir.join("center.sqlite"))
            .arg("--key")
            .arg(self.dir.join("center.key"))
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        if let Some(password) = password {
            writeln!(child.stdin.take().unwrap(), "{password}").unwrap();
        }
        child.wait_with_output().unwrap()
    }
}

async fn call(
    center: &Arc<Center>,
    method: &str,
    path: &str,
    token: Option<&str>,
    body: Value,
) -> (StatusCode, Value) {
    let mut request = Request::builder()
        .method(method)
        .uri(path)
        .header("Content-Type", "application/json");
    if let Some(token) = token {
        request = request.header("Authorization", format!("Bearer {token}"));
    }
    let response = center
        .router()
        .oneshot(request.body(Body::from(body.to_string())).unwrap())
        .await
        .unwrap();
    let status = response.status();
    let data = response.into_body().collect().await.unwrap().to_bytes();
    (status, serde_json::from_slice(&data).unwrap_or(Value::Null))
}

#[tokio::test]
async fn admin_password_change_revokes_logins_but_keeps_devices() {
    let fixture = AdminFixture::new();
    let center = &fixture.center;
    let (_, login) = call(
        center,
        "POST",
        "/v1/auth/login",
        None,
        json!({"email":"operator01","password":"original-password"}),
    )
    .await;
    let token = login["token"].as_str().unwrap();
    let (_, other) = call(
        center,
        "POST",
        "/v1/auth/login",
        None,
        json!({"email":"other02","password":"other-password"}),
    )
    .await;
    let other_token = other["token"].as_str().unwrap();
    let (_, host) = call(center, "POST", "/v1/devices", Some(token),
        json!({"name":"Work PC","endpoint":"wss://192.168.1.5:45902/session","fingerprint":"a".repeat(64)})).await;
    call(
        center,
        "POST",
        "/v1/pairing/redeem",
        Some(token),
        json!({"code":host["code"]}),
    )
    .await;

    let output = fixture.run(
        &["set-password", " Operator01 ", "--password-stdin"],
        Some("replacement-password"),
    );
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(!String::from_utf8_lossy(&output.stdout).contains("replacement-password"));
    assert_eq!(
        call(center, "GET", "/v1/devices", Some(token), json!({}))
            .await
            .0,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        call(center, "GET", "/v1/devices", Some(other_token), json!({}))
            .await
            .0,
        StatusCode::OK
    );
    assert_eq!(
        call(
            center,
            "POST",
            "/v1/auth/login",
            None,
            json!({"email":"operator01","password":"original-password"})
        )
        .await
        .0,
        StatusCode::UNAUTHORIZED
    );
    let (status, updated) = call(
        center,
        "POST",
        "/v1/auth/login",
        None,
        json!({"email":"operator01","password":"replacement-password"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (_, devices) = call(
        center,
        "GET",
        "/v1/devices",
        updated["token"].as_str(),
        json!({}),
    )
    .await;
    let devices = devices.as_array().unwrap();
    assert_eq!(devices.len(), 1);
    assert_eq!(devices[0]["name"], "Work PC");
    assert_eq!(devices[0]["online"], true);
}

#[tokio::test]
async fn admin_listings_are_scoped_and_hide_secrets() {
    let fixture = AdminFixture::new();
    let (_, login) = call(
        &fixture.center,
        "POST",
        "/v1/auth/login",
        None,
        json!({"email":"operator01","password":"original-password"}),
    )
    .await;
    let token = login["token"].as_str().unwrap();
    let (_, host) = call(&fixture.center, "POST", "/v1/devices", Some(token),
        json!({"name":"Work PC","endpoint":"wss://192.168.1.5:45902/session","fingerprint":"a".repeat(64)})).await;
    call(
        &fixture.center,
        "POST",
        "/v1/pairing/redeem",
        Some(token),
        json!({"code":host["code"]}),
    )
    .await;
    let users = fixture.run(&["list-users"], None);
    assert!(
        users.status.success(),
        "{}",
        String::from_utf8_lossy(&users.stderr)
    );
    assert_eq!(
        serde_json::from_slice::<Value>(&users.stdout).unwrap(),
        json!(["operator01", "other02"])
    );
    let devices = fixture.run(&["list-devices", " Operator01 "], None);
    assert!(
        devices.status.success(),
        "{}",
        String::from_utf8_lossy(&devices.stderr)
    );
    let listed = serde_json::from_slice::<Value>(&devices.stdout).unwrap();
    assert_eq!(listed[0]["id"], host["host_id"]);
    assert_eq!(listed[0]["name"], "Work PC");
    assert_eq!(listed[0]["online"], true);
    let empty = fixture.run(&["list-devices", "other02"], None);
    assert!(empty.status.success());
    assert_eq!(
        serde_json::from_slice::<Value>(&empty.stdout).unwrap(),
        json!([])
    );
    assert!(
        !fixture
            .run(&["list-devices", "missing"], None)
            .status
            .success()
    );
    for output in [&users, &devices, &empty] {
        for bytes in [&output.stdout, &output.stderr] {
            let text = String::from_utf8_lossy(bytes);
            for secret in [token, "original-password", "$argon2"] {
                assert!(!text.contains(secret));
            }
            assert!(!text.contains(&format!("\"{}\"", host["code"].as_str().unwrap())));
        }
    }
}

#[tokio::test]
async fn admin_remove_user_is_scoped_and_allows_clean_recreation() {
    let fixture = AdminFixture::new();
    let center = &fixture.center;
    let (_, login) = call(
        center,
        "POST",
        "/v1/auth/login",
        None,
        json!({"email":"operator01","password":"original-password"}),
    )
    .await;
    let token = login["token"].as_str().unwrap();
    let (_, other) = call(
        center,
        "POST",
        "/v1/auth/login",
        None,
        json!({"email":"other02","password":"other-password"}),
    )
    .await;
    let other_token = other["token"].as_str().unwrap();
    for (token, name) in [(token, "Work PC"), (other_token, "Other PC")] {
        let (status, host) = call(center, "POST", "/v1/devices", Some(token),
            json!({"name":name,"endpoint":"wss://192.168.1.5:45902/session","fingerprint":"a".repeat(64)})).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            call(
                center,
                "POST",
                "/v1/pairing/redeem",
                Some(token),
                json!({"code":host["code"]})
            )
            .await
            .0,
            StatusCode::OK
        );
    }
    let output = fixture.run(&["remove-user", " Operator01 "], None);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        call(center, "GET", "/v1/devices", Some(token), json!({}))
            .await
            .0,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        call(
            center,
            "POST",
            "/v1/auth/login",
            None,
            json!({"email":"operator01","password":"original-password"})
        )
        .await
        .0,
        StatusCode::UNAUTHORIZED
    );
    let (status, other_devices) =
        call(center, "GET", "/v1/devices", Some(other_token), json!({})).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(other_devices[0]["name"], "Other PC");
    let users = fixture.run(&["list-users"], None);
    assert!(users.status.success());
    assert_eq!(
        serde_json::from_slice::<Value>(&users.stdout).unwrap(),
        json!(["other02"])
    );
    assert!(
        !fixture
            .run(&["remove-user", "operator01"], None)
            .status
            .success()
    );
    center
        .add_user("operator01", "new-account-password")
        .unwrap();
    let (_, recreated) = call(
        center,
        "POST",
        "/v1/auth/login",
        None,
        json!({"email":"operator01","password":"new-account-password"}),
    )
    .await;
    let (status, devices) = call(
        center,
        "GET",
        "/v1/devices",
        recreated["token"].as_str(),
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(devices, json!([]));
    assert_eq!(
        call(center, "GET", "/v1/devices", Some(token), json!({}))
            .await
            .0,
        StatusCode::UNAUTHORIZED
    );
}

#[tokio::test]
async fn admin_invalid_password_and_unknown_account_preserve_state() {
    let fixture = AdminFixture::new();
    let center = &fixture.center;
    let (_, login) = call(
        center,
        "POST",
        "/v1/auth/login",
        None,
        json!({"email":"operator01","password":"original-password"}),
    )
    .await;
    let token = login["token"].as_str().unwrap();
    for password in [
        String::new(),
        "1234567".into(),
        "x".repeat(1025),
        "가나".into(),
    ] {
        let output = fixture.run(
            &["set-password", "operator01", "--password-stdin"],
            Some(&password),
        );
        assert!(!output.status.success());
        assert_eq!(
            call(center, "GET", "/v1/devices", Some(token), json!({}))
                .await
                .0,
            StatusCode::OK
        );
    }
    for account in ["missing", "bad id", ""] {
        assert!(
            !fixture
                .run(
                    &["set-password", account, "--password-stdin"],
                    Some("replacement-password")
                )
                .status
                .success()
        );
    }
    assert_eq!(
        call(
            center,
            "POST",
            "/v1/auth/login",
            None,
            json!({"email":"operator01","password":"original-password"})
        )
        .await
        .0,
        StatusCode::OK
    );
    let output = fixture.run(
        &["set-password", "operator01", "--password-stdin"],
        Some("éééé"),
    );
    assert!(output.status.success());
    assert_eq!(
        call(
            center,
            "POST",
            "/v1/auth/login",
            None,
            json!({"email":"operator01","password":"éééé"})
        )
        .await
        .0,
        StatusCode::OK
    );
}

#[test]
fn admin_commands_require_existing_database_and_key() {
    let fixture = AdminFixture::new();
    let database = fixture.dir.join("center.sqlite");
    let key = fixture.dir.join("center.key");
    let missing_database = fixture.dir.join("missing.sqlite");
    let missing_key = fixture.dir.join("missing.key");
    let commands: &[&[&str]] = &[
        &["list-users"],
        &["list-devices", "operator01"],
        &["set-password", "operator01", "--password-stdin"],
        &["remove-user", "operator01"],
    ];
    for args in commands {
        for (database, key) in [(&missing_database, &key), (&database, &missing_key)] {
            let output = std::process::Command::new(env!("CARGO_BIN_EXE_strokespan-center"))
                .arg("--database")
                .arg(database)
                .arg("--key")
                .arg(key)
                .args(*args)
                .stdin(std::process::Stdio::null())
                .output()
                .unwrap();
            assert!(!output.status.success());
            assert!(!missing_database.exists());
            assert!(!missing_key.exists());
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn admin_password_reset_does_not_leave_concurrent_old_password_sessions() {
    let fixture = AdminFixture::new();
    let mut attempts = Vec::new();
    for _ in 0..3 {
        let center = Arc::clone(&fixture.center);
        attempts.push(tokio::spawn(async move {
            call(
                &center,
                "POST",
                "/v1/auth/login",
                None,
                json!({"email":"operator01","password":"original-password"}),
            )
            .await
        }));
    }
    let center = Arc::clone(&fixture.center);
    tokio::task::spawn_blocking(move || center.set_password("operator01", "replacement-password"))
        .await
        .unwrap()
        .unwrap();
    for attempt in attempts {
        let (status, login) = attempt.await.unwrap();
        assert!(matches!(status, StatusCode::OK | StatusCode::UNAUTHORIZED));
        if status == StatusCode::OK {
            assert_eq!(
                call(
                    &fixture.center,
                    "GET",
                    "/v1/devices",
                    login["token"].as_str(),
                    json!({})
                )
                .await
                .0,
                StatusCode::UNAUTHORIZED
            );
        }
    }
    assert_eq!(
        call(
            &fixture.center,
            "POST",
            "/v1/auth/login",
            None,
            json!({"email":"operator01","password":"replacement-password"})
        )
        .await
        .0,
        StatusCode::OK
    );
}

#[tokio::test]
async fn account_code_ticket_and_revocation_without_media_relay() {
    let center = Center::open(
        std::path::Path::new(":memory:"),
        &Authority::generate_pkcs8().unwrap(),
    )
    .unwrap();
    center
        .add_user("a@example.test", "test-password-123")
        .unwrap();
    center
        .add_user("b@example.test", "test-password-456")
        .unwrap();
    assert_eq!(
        call(
            &center,
            "POST",
            "/v1/auth/login",
            None,
            json!({"email":"a@example.test","password":"bad"})
        )
        .await
        .0,
        StatusCode::UNAUTHORIZED
    );
    let (status, a) = call(
        &center,
        "POST",
        "/v1/auth/login",
        None,
        json!({"email":"a@example.test","password":"test-password-123"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let a = a["token"].as_str().unwrap();
    let (_, b) = call(
        &center,
        "POST",
        "/v1/auth/login",
        None,
        json!({"email":"b@example.test","password":"test-password-456"}),
    )
    .await;
    let b = b["token"].as_str().unwrap();
    let fp = "a".repeat(64);
    assert_eq!(
        call(
            &center,
            "POST",
            "/v1/devices",
            Some(a),
            json!({"name":"PC","endpoint":"wss://8.8.8.8:45902/session","fingerprint":fp})
        )
        .await
        .0,
        StatusCode::BAD_REQUEST
    );
    let (status, host) = call(
        &center,
        "POST",
        "/v1/devices",
        Some(a),
        json!({"name":"PC","endpoint":"wss://192.168.1.5:45902/session","fingerprint":fp}),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let code = json!({"code":host["code"]});
    assert_eq!(
        call(&center, "POST", "/v1/pairing/redeem", Some(b), code.clone())
            .await
            .0,
        StatusCode::BAD_REQUEST
    );
    let (status, grant) = call(&center, "POST", "/v1/pairing/redeem", Some(a), code.clone()).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(grant["endpoint"], "wss://192.168.1.5:45902/session");
    let verifier = DirectVerifier::new(
        host["public_key"].as_str().unwrap(),
        host["host_id"].as_str().unwrap(),
        &fp,
    )
    .unwrap();
    assert!(
        verifier
            .consume(grant["token"].as_str().unwrap(), unix_time())
            .is_some()
    );
    assert_eq!(
        call(&center, "POST", "/v1/pairing/redeem", Some(a), code)
            .await
            .0,
        StatusCode::BAD_REQUEST
    );
    let path = format!("/v1/sessions/{}", host["host_id"].as_str().unwrap());
    assert_eq!(
        call(&center, "POST", &path, Some(b), json!({})).await.0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        call(&center, "POST", &path, Some(a), json!({})).await.0,
        StatusCode::OK
    );
    let path = format!("/v1/devices/{}", host["host_id"].as_str().unwrap());
    assert_eq!(
        call(&center, "DELETE", &path, Some(b), json!({})).await.0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        call(&center, "DELETE", &path, Some(a), json!({})).await.0,
        StatusCode::OK
    );
    assert_eq!(
        call(&center, "POST", "/v1/auth/logout", Some(a), json!({}))
            .await
            .0,
        StatusCode::OK
    );
    assert_eq!(
        call(&center, "GET", "/v1/devices", Some(a), json!({}))
            .await
            .0,
        StatusCode::UNAUTHORIZED
    );
}

#[tokio::test]
async fn login_attempts_are_bounded() {
    let center = Center::open(
        std::path::Path::new(":memory:"),
        &Authority::generate_pkcs8().unwrap(),
    )
    .unwrap();
    // Avoid crossing a wall-clock minute boundary mid-test (especially before the final assertion).
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs()
        % 60;
    if secs >= 52 {
        tokio::time::sleep(std::time::Duration::from_secs(61 - secs)).await;
    }
    // The limiter counts inside wall-clock minutes, so tolerate one window roll:
    // 5 bad attempts must be throttled, and a boundary crossing buys at most 5 more.
    let mut throttled_after = None;
    for attempt in 1..=10 {
        let status = call(
            &center,
            "POST",
            "/v1/auth/login",
            None,
            json!({"email":"none@example.test","password":"bad"}),
        )
        .await
        .0;
        if status == StatusCode::TOO_MANY_REQUESTS {
            throttled_after = Some(attempt);
            break;
        }
        assert_eq!(status, StatusCode::UNAUTHORIZED, "attempt {attempt}");
    }
    let throttled_after = throttled_after.expect("bad logins were never rate limited");
    assert!(
        (6..=10).contains(&throttled_after),
        "expected throttling after the fifth failed login, got {throttled_after}"
    );
    assert_eq!(
        call(
            &center,
            "POST",
            "/v1/auth/login",
            None,
            json!({"email":"none@example.test","password":"bad"}),
        )
        .await
        .0,
        StatusCode::TOO_MANY_REQUESTS,
    );
}

#[tokio::test]
async fn plain_account_identifier_and_eight_byte_password_are_supported() {
    let center = Center::open(
        std::path::Path::new(":memory:"),
        &Authority::generate_pkcs8().unwrap(),
    )
    .unwrap();
    assert!(center.add_user("bad id", "password123").is_err());
    assert!(center.add_user("operator01", "short77").is_err());
    center.add_user("Operator01", "Pass1234567").unwrap();
    let (status, login) = call(
        &center,
        "POST",
        "/v1/auth/login",
        None,
        json!({"email":"operator01","password":"Pass1234567"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(login["token"].as_str().is_some());
}

#[tokio::test]
async fn release_page_lists_all_platform_downloads() {
    let dir = std::env::temp_dir().join(format!("strokespan-rel-{}", unix_time()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("StrokeSpan-iPad.ipa"), b"ipa-bytes").unwrap();
    std::fs::write(dir.join("strokespan-windows-x64.zip"), b"zip-bytes").unwrap();
    let center = Center::open_with_releases(
        std::path::Path::new(":memory:"),
        &Authority::generate_pkcs8().unwrap(),
        Some(dir.clone()),
    )
    .unwrap();
    let get = |path: &str| {
        Request::builder()
            .uri(path)
            .header("Host", "strokespan.example.test")
            .body(Body::empty())
            .unwrap()
    };
    let response = center.router().oneshot(get("/")).await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let html = String::from_utf8(
        response
            .into_body()
            .collect()
            .await
            .unwrap()
            .to_bytes()
            .to_vec(),
    )
    .unwrap();
    assert!(html.contains("/downloads/StrokeSpan-iPad.ipa"));
    assert!(html.contains("/downloads/strokespan-windows-x64.zip"));
    assert!(html.contains("apple-magnifier://install?url=https://strokespan.example.test/downloads/StrokeSpan-iPad.ipa"));
    assert!(html.contains("strokespan-macos-arm64.dmg"));
    assert!(html.contains("준비 중"));
    let manifest_res = center
        .router()
        .oneshot(get("/api/releases/latest"))
        .await
        .unwrap();
    assert_eq!(manifest_res.status(), StatusCode::OK);
    let manifest: Value =
        serde_json::from_slice(&manifest_res.into_body().collect().await.unwrap().to_bytes())
            .unwrap();
    assert_eq!(manifest["assets"].as_array().unwrap().len(), 3);
    assert_eq!(manifest["assets"][0]["available"], true);
    assert_eq!(manifest["assets"][2]["available"], false);
    let response = center
        .router()
        .oneshot(get("/downloads/StrokeSpan-iPad.ipa"))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        &response.into_body().collect().await.unwrap().to_bytes()[..],
        b"ipa-bytes"
    );
    for bad in [
        "/downloads/..%2Fcenter.key",
        "/downloads/strokespan-macos-arm64.dmg",
        "/downloads/other.bin",
    ] {
        let response = center.router().oneshot(get(bad)).await.unwrap();
        assert_eq!(response.status(), StatusCode::NOT_FOUND, "{bad}");
    }
    let _ = std::fs::remove_dir_all(dir);
}

async fn login_token(center: &Arc<Center>, email: &str, password: &str) -> String {
    let (status, login) = call(
        center,
        "POST",
        "/v1/auth/login",
        None,
        json!({"email":email,"password":password}),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    login["token"].as_str().unwrap().to_string()
}

fn registration(name: &str, host_id: Option<&str>, endpoints: Option<Vec<String>>) -> Value {
    let mut body = json!({
        "name": name,
        "endpoint": "wss://192.168.1.5:45902/session",
        "fingerprint": "a".repeat(64),
    });
    if let Some(host_id) = host_id {
        body["host_id"] = json!(host_id);
    }
    if let Some(endpoints) = endpoints {
        body["endpoints"] = json!(endpoints);
    }
    body
}

#[tokio::test]
async fn register_issues_token_and_pending_state() {
    let fixture = AdminFixture::new();
    let token = login_token(&fixture.center, "operator01", "original-password").await;
    let (status, host) = call(
        &fixture.center,
        "POST",
        "/v1/devices",
        Some(&token),
        registration("Work PC", None, None),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(host["host_token"].as_str().unwrap().len(), 64);
    assert_eq!(host["approved"], false);
    assert_eq!(host["code"].as_str().unwrap().len(), 6);
}

#[tokio::test]
async fn reauthenticate_same_host_rotates_token_keeps_approval() {
    let fixture = AdminFixture::new();
    let token = login_token(&fixture.center, "operator01", "original-password").await;
    let (_, first) = call(
        &fixture.center,
        "POST",
        "/v1/devices",
        Some(&token),
        registration("Work PC", None, None),
    )
    .await;
    let (status, _) = call(
        &fixture.center,
        "POST",
        "/v1/pairing/redeem",
        Some(&token),
        json!({"code": first["code"]}),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    let (status, second) = call(
        &fixture.center,
        "POST",
        "/v1/devices",
        Some(&token),
        registration(
            "Work PC",
            first["host_id"].as_str(),
            Some(vec!["wss://192.168.1.6:45902/session".into()]),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(second["host_id"], first["host_id"]);
    assert_ne!(second["host_token"], first["host_token"]);
    assert_eq!(second["approved"], true);
    assert_eq!(second["code"], "");

    let (_, devices) = call(
        &fixture.center,
        "GET",
        "/v1/devices",
        Some(&token),
        json!({}),
    )
    .await;
    assert_eq!(devices.as_array().unwrap().len(), 1);
}

#[tokio::test]
async fn reauthenticate_other_owner_is_forbidden() {
    let fixture = AdminFixture::new();
    let owner = login_token(&fixture.center, "operator01", "original-password").await;
    let (_, host) = call(
        &fixture.center,
        "POST",
        "/v1/devices",
        Some(&owner),
        registration("Work PC", None, None),
    )
    .await;
    let intruder = login_token(&fixture.center, "other02", "other-password").await;
    let (status, _) = call(
        &fixture.center,
        "POST",
        "/v1/devices",
        Some(&intruder),
        registration("Work PC", host["host_id"].as_str(), None),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn same_name_gets_numbered_not_deleted() {
    let fixture = AdminFixture::new();
    let token = login_token(&fixture.center, "operator01", "original-password").await;
    let (_, first) = call(
        &fixture.center,
        "POST",
        "/v1/devices",
        Some(&token),
        registration("Work PC", None, None),
    )
    .await;
    call(
        &fixture.center,
        "POST",
        "/v1/pairing/redeem",
        Some(&token),
        json!({"code": first["code"]}),
    )
    .await;
    let (_, second) = call(
        &fixture.center,
        "POST",
        "/v1/devices",
        Some(&token),
        registration("Work PC", None, None),
    )
    .await;
    call(
        &fixture.center,
        "POST",
        "/v1/pairing/redeem",
        Some(&token),
        json!({"code": second["code"]}),
    )
    .await;
    let (_, devices) = call(
        &fixture.center,
        "GET",
        "/v1/devices",
        Some(&token),
        json!({}),
    )
    .await;
    let names: Vec<&str> = devices
        .as_array()
        .unwrap()
        .iter()
        .map(|device| device["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["Work PC", "Work PC (2)"]);
}

#[tokio::test]
async fn register_rejects_bad_endpoints() {
    let fixture = AdminFixture::new();
    let token = login_token(&fixture.center, "operator01", "original-password").await;
    let endpoints = (1..=9)
        .map(|n| format!("wss://192.168.1.{n}:45902/session"))
        .collect::<Vec<_>>();
    let (status, _) = call(
        &fixture.center,
        "POST",
        "/v1/devices",
        Some(&token),
        registration("Work PC", None, Some(endpoints)),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn heartbeat_updates_endpoints_and_fingerprint() {
    let fixture = AdminFixture::new();
    let token = login_token(&fixture.center, "operator01", "original-password").await;
    let (_, host) = call(
        &fixture.center,
        "POST",
        "/v1/devices",
        Some(&token),
        registration("Work PC", None, None),
    )
    .await;
    let host_id = host["host_id"].as_str().unwrap();
    let host_token = host["host_token"].as_str().unwrap();
    call(
        &fixture.center,
        "POST",
        "/v1/pairing/redeem",
        Some(&token),
        json!({"code": host["code"]}),
    )
    .await;

    let fingerprint = "b".repeat(64);
    let (status, seen) = call(
        &fixture.center,
        "POST",
        &format!("/v1/devices/{host_id}/heartbeat"),
        Some(host_token),
        json!({
            "endpoints": ["wss://192.168.1.6:45902/session", "wss://192.168.1.7:45902/session"],
            "fingerprint": fingerprint,
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(seen["last_seen"].as_u64().unwrap() > 0);

    let (_, grant) = call(
        &fixture.center,
        "POST",
        &format!("/v1/sessions/{host_id}"),
        Some(&token),
        json!({}),
    )
    .await;
    assert_eq!(grant["endpoint"], "wss://192.168.1.6:45902/session");
    assert_eq!(grant["fingerprint"], fingerprint);
}

#[tokio::test]
async fn heartbeat_with_wrong_token_is_unauthorized() {
    let fixture = AdminFixture::new();
    let token = login_token(&fixture.center, "operator01", "original-password").await;
    let (_, host) = call(
        &fixture.center,
        "POST",
        "/v1/devices",
        Some(&token),
        registration("Work PC", None, None),
    )
    .await;
    let (status, _) = call(
        &fixture.center,
        "POST",
        &format!(
            "/v1/devices/{}/heartbeat",
            host["host_id"].as_str().unwrap()
        ),
        Some("wrong-token"),
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn heartbeat_allowed_before_approval() {
    let fixture = AdminFixture::new();
    let token = login_token(&fixture.center, "operator01", "original-password").await;
    let (_, host) = call(
        &fixture.center,
        "POST",
        "/v1/devices",
        Some(&token),
        registration("Work PC", None, None),
    )
    .await;
    let (status, _) = call(
        &fixture.center,
        "POST",
        &format!(
            "/v1/devices/{}/heartbeat",
            host["host_id"].as_str().unwrap()
        ),
        Some(host["host_token"].as_str().unwrap()),
        json!({"endpoints": ["wss://192.168.1.6:45902/session"]}),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
}

#[tokio::test]
async fn heartbeat_rate_limited() {
    let fixture = AdminFixture::new();
    let token = login_token(&fixture.center, "operator01", "original-password").await;
    let (_, host) = call(
        &fixture.center,
        "POST",
        "/v1/devices",
        Some(&token),
        registration("Work PC", None, None),
    )
    .await;
    let path = format!(
        "/v1/devices/{}/heartbeat",
        host["host_id"].as_str().unwrap()
    );
    for _ in 0..12 {
        let (status, _) = call(
            &fixture.center,
            "POST",
            &path,
            Some(host["host_token"].as_str().unwrap()),
            json!({}),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
    }
    let (status, _) = call(
        &fixture.center,
        "POST",
        &path,
        Some(host["host_token"].as_str().unwrap()),
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS);
}

#[tokio::test]
async fn unauthorized_heartbeats_do_not_exhaust_a_hosts_quota() {
    let fixture = AdminFixture::new();
    let token = login_token(&fixture.center, "operator01", "original-password").await;
    let (_, host) = call(
        &fixture.center,
        "POST",
        "/v1/devices",
        Some(&token),
        registration("Work PC", None, None),
    )
    .await;
    let path = format!(
        "/v1/devices/{}/heartbeat",
        host["host_id"].as_str().unwrap()
    );
    for _ in 0..13 {
        let (status, _) = call(&fixture.center, "POST", &path, Some("wrong"), json!({})).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
    }
    let (status, _) = call(
        &fixture.center,
        "POST",
        &path,
        Some(host["host_token"].as_str().unwrap()),
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
}

#[tokio::test]
async fn unapproved_host_cannot_grant() {
    let fixture = AdminFixture::new();
    let token = login_token(&fixture.center, "operator01", "original-password").await;
    let (_, host) = call(
        &fixture.center,
        "POST",
        "/v1/devices",
        Some(&token),
        registration("Work PC", None, None),
    )
    .await;
    let (status, _) = call(
        &fixture.center,
        "POST",
        &format!("/v1/sessions/{}", host["host_id"].as_str().unwrap()),
        Some(&token),
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn approved_host_appears_online_after_heartbeat() {
    let fixture = AdminFixture::new();
    let token = login_token(&fixture.center, "operator01", "original-password").await;
    let (_, host) = call(
        &fixture.center,
        "POST",
        "/v1/devices",
        Some(&token),
        registration("Work PC", None, None),
    )
    .await;
    call(
        &fixture.center,
        "POST",
        "/v1/pairing/redeem",
        Some(&token),
        json!({"code": host["code"]}),
    )
    .await;
    call(
        &fixture.center,
        "POST",
        &format!(
            "/v1/devices/{}/heartbeat",
            host["host_id"].as_str().unwrap()
        ),
        Some(host["host_token"].as_str().unwrap()),
        json!({}),
    )
    .await;
    let (_, devices) = call(
        &fixture.center,
        "GET",
        "/v1/devices",
        Some(&token),
        json!({}),
    )
    .await;
    assert_eq!(devices[0]["online"], true);
    assert!(devices[0]["last_seen"].as_u64().unwrap() > 0);
}

#[tokio::test]
async fn revoked_host_cannot_grant_or_heartbeat() {
    let fixture = AdminFixture::new();
    let token = login_token(&fixture.center, "operator01", "original-password").await;
    let (_, host) = call(
        &fixture.center,
        "POST",
        "/v1/devices",
        Some(&token),
        registration("Work PC", None, None),
    )
    .await;
    let host_id = host["host_id"].as_str().unwrap();
    call(
        &fixture.center,
        "POST",
        "/v1/pairing/redeem",
        Some(&token),
        json!({"code": host["code"]}),
    )
    .await;
    let (status, _) = call(
        &fixture.center,
        "DELETE",
        &format!("/v1/devices/{host_id}"),
        Some(&token),
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        call(
            &fixture.center,
            "POST",
            &format!("/v1/sessions/{host_id}"),
            Some(&token),
            json!({})
        )
        .await
        .0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        call(
            &fixture.center,
            "POST",
            &format!("/v1/devices/{host_id}/heartbeat"),
            Some(host["host_token"].as_str().unwrap()),
            json!({})
        )
        .await
        .0,
        StatusCode::UNAUTHORIZED
    );
}

#[tokio::test]
async fn login_issues_refresh_that_rotates_and_survives_retry() {
    let fixture = AdminFixture::new();
    let (status, login) = call(
        &fixture.center,
        "POST",
        "/v1/auth/login",
        None,
        json!({"email":"operator01","password":"original-password"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(login["expires_in"], 43200);
    let refresh = login["refresh_token"].as_str().unwrap();

    let (status, rotated) = call(
        &fixture.center,
        "POST",
        "/v1/auth/refresh",
        None,
        json!({"refresh_token": refresh}),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_ne!(rotated["refresh_token"], refresh);
    assert_ne!(rotated["token"], login["token"]);

    let (status, retried) = call(
        &fixture.center,
        "POST",
        "/v1/auth/refresh",
        None,
        json!({"refresh_token": refresh}),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(retried["refresh_token"], rotated["refresh_token"]);
}

#[tokio::test]
async fn logout_revokes_the_refresh_family() {
    let fixture = AdminFixture::new();
    let (_, login) = call(
        &fixture.center,
        "POST",
        "/v1/auth/login",
        None,
        json!({"email":"operator01","password":"original-password"}),
    )
    .await;
    let access = login["token"].as_str().unwrap();
    let (_, rotated) = call(
        &fixture.center,
        "POST",
        "/v1/auth/refresh",
        None,
        json!({"refresh_token": login["refresh_token"]}),
    )
    .await;
    let refresh = rotated["refresh_token"].as_str().unwrap();
    let (status, _) = call(
        &fixture.center,
        "POST",
        "/v1/auth/logout",
        Some(access),
        json!({"refresh_token": refresh}),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (status, _) = call(
        &fixture.center,
        "POST",
        "/v1/auth/refresh",
        None,
        json!({"refresh_token": refresh}),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn logout_without_body_still_works() {
    let fixture = AdminFixture::new();
    let (_, login) = call(
        &fixture.center,
        "POST",
        "/v1/auth/login",
        None,
        json!({"email":"operator01","password":"original-password"}),
    )
    .await;
    let (status, _) = call(
        &fixture.center,
        "POST",
        "/v1/auth/logout",
        Some(login["token"].as_str().unwrap()),
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
}

#[tokio::test]
async fn logout_cannot_revoke_another_accounts_refresh_family() {
    let fixture = AdminFixture::new();
    let (_, first) = call(
        &fixture.center,
        "POST",
        "/v1/auth/login",
        None,
        json!({"email":"operator01","password":"original-password"}),
    )
    .await;
    let (_, other) = call(
        &fixture.center,
        "POST",
        "/v1/auth/login",
        None,
        json!({"email":"other02","password":"other-password"}),
    )
    .await;
    let (status, _) = call(
        &fixture.center,
        "POST",
        "/v1/auth/logout",
        Some(first["token"].as_str().unwrap()),
        json!({"refresh_token":other["refresh_token"]}),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (status, _) = call(
        &fixture.center,
        "POST",
        "/v1/auth/refresh",
        None,
        json!({"refresh_token":other["refresh_token"]}),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
}

#[tokio::test]
async fn state_survives_center_restart() {
    let dir = std::env::temp_dir().join(format!(
        "strokespan-restart-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir(&dir).unwrap();
    let database = dir.join("center.sqlite");
    let key = pencil_display::authorization::Authority::generate_pkcs8().unwrap();
    let center = Center::open(&database, &key).unwrap();
    center.add_user("operator01", "original-password").unwrap();
    let token = login_token(&center, "operator01", "original-password").await;
    let (_, login) = call(
        &center,
        "POST",
        "/v1/auth/login",
        None,
        json!({"email":"operator01","password":"original-password"}),
    )
    .await;
    let refresh = login["refresh_token"].as_str().unwrap().to_string();
    let (_, host) = call(
        &center,
        "POST",
        "/v1/devices",
        Some(&token),
        registration("Work PC", None, None),
    )
    .await;
    let host_id = host["host_id"].as_str().unwrap().to_string();
    let host_token = host["host_token"].as_str().unwrap().to_string();
    call(
        &center,
        "POST",
        "/v1/pairing/redeem",
        Some(&token),
        json!({"code": host["code"]}),
    )
    .await;
    drop(center);

    let center = Center::open(&database, &key).unwrap();
    let (status, _) = call(
        &center,
        "POST",
        &format!("/v1/devices/{host_id}/heartbeat"),
        Some(&host_token),
        json!({"endpoints": ["wss://192.168.1.9:45902/session"]}),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (status, rotated) = call(
        &center,
        "POST",
        "/v1/auth/refresh",
        None,
        json!({"refresh_token": refresh}),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_ne!(rotated["refresh_token"], refresh);
    let (status, grant) = call(
        &center,
        "POST",
        &format!("/v1/sessions/{host_id}"),
        Some(rotated["token"].as_str().unwrap()),
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(grant["endpoint"], "wss://192.168.1.9:45902/session");
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn signup_account_password_change_and_admin_console_flow() {
    let dir = std::env::temp_dir().join(format!("strokespan-signup-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let key = strokespan_center::load_key(&dir.join("key")).unwrap();
    let center = Center::open(&dir.join("db.sqlite"), &key).unwrap();

    for path in ["/login", "/signup", "/account", "/admin"] {
        let req = Request::builder().uri(path).body(Body::empty()).unwrap();
        let res = center.router().oneshot(req).await.unwrap();
        assert_eq!(res.status(), StatusCode::OK, "{path}");
    }

    let (status, _) = call(
        &center,
        "POST",
        "/v1/auth/signup",
        None,
        json!({"email": "alice@example.com", "password": "short"}),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    let (status, body) = call(
        &center,
        "POST",
        "/v1/auth/signup",
        None,
        json!({"email": "alice@example.com", "password": "password123"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let alice_token = body["token"].as_str().unwrap().to_string();

    let (status, _) = call(
        &center,
        "POST",
        "/v1/auth/signup",
        None,
        json!({"email": "alice@example.com", "password": "password123"}),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);

    let (status, _) = call(
        &center,
        "GET",
        "/v1/admin/overview",
        Some(&alice_token),
        Value::Null,
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    center.set_admin("alice@example.com", true).unwrap();
    let (status, me_body) = call(
        &center,
        "GET",
        "/v1/auth/me",
        Some(&alice_token),
        Value::Null,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(me_body["is_admin"], true);

    let (status, bob_body) = call(
        &center,
        "POST",
        "/v1/auth/signup",
        None,
        json!({"email": "bob@example.com", "password": "password123"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(bob_body["token"].as_str().is_some());

    let (status, overview) = call(
        &center,
        "GET",
        "/v1/admin/overview",
        Some(&alice_token),
        Value::Null,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(overview["total_users"], 2);

    let bob_id = overview["users"]
        .as_array()
        .unwrap()
        .iter()
        .find(|u| u["email"] == "bob@example.com")
        .unwrap()["id"]
        .as_str()
        .unwrap()
        .to_string();

    let (status, _) = call(
        &center,
        "DELETE",
        &format!("/v1/admin/users/{bob_id}"),
        Some(&alice_token),
        Value::Null,
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn browser_device_auth_and_providers_flow() {
    let dir = std::env::temp_dir().join(format!("strokespan-oauth-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let key = strokespan_center::load_key(&dir.join("key")).unwrap();
    let center = Center::open(&dir.join("db.sqlite"), &key).unwrap();
    center.add_user("oauth@example.com", "password123").unwrap();

    // 1. Providers endpoint works when Google env vars are not set
    let (status, prov) = call(&center, "GET", "/v1/auth/providers", None, Value::Null).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(prov["google_enabled"], false);

    // 2. App starts browser device auth flow
    let (status, started) =
        call(&center, "POST", "/v1/auth/browser/start", None, Value::Null).await;
    assert_eq!(status, StatusCode::OK);
    let poll_id = started["poll_id"].as_str().unwrap().to_string();
    let poll_secret = started["poll_secret"].as_str().unwrap().to_string();
    assert!(started["auth_url"].as_str().unwrap().contains(&poll_id));

    // 3. Exchange before approval -> 202 ACCEPTED (pending)
    let (status, pending) = call(
        &center,
        "POST",
        "/v1/auth/browser/exchange",
        None,
        json!({ "poll_id": poll_id, "poll_secret": poll_secret }),
    )
    .await;
    assert_eq!(status, StatusCode::ACCEPTED);
    assert_eq!(pending["status"], "pending");

    // 4. User logs in and approves device_code
    let (status, login) = call(
        &center,
        "POST",
        "/v1/auth/login",
        None,
        json!({ "email": "oauth@example.com", "password": "password123" }),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let user_token = login["token"].as_str().unwrap().to_string();

    let (status, _) = call(
        &center,
        "POST",
        "/v1/auth/browser/approve",
        Some(&user_token),
        json!({ "device_code": poll_id }),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    // 5. Exchange after approval -> 200 OK with token + refresh_token + email
    let (status, approved) = call(
        &center,
        "POST",
        "/v1/auth/browser/exchange",
        None,
        json!({ "poll_id": poll_id, "poll_secret": poll_secret }),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(approved["status"], "approved");
    assert_eq!(approved["email"], "oauth@example.com");
    assert!(approved["token"].as_str().is_some());
    assert!(approved["refresh_token"].as_str().is_some());

    // 6. Replay exchange is rejected (one-time consume)
    let (status, _) = call(
        &center,
        "POST",
        "/v1/auth/browser/exchange",
        None,
        json!({ "poll_id": poll_id, "poll_secret": poll_secret }),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn account_logs_record_failures_for_admins_without_credentials() {
    let fixture = AdminFixture::new();
    let center = &fixture.center;
    center.set_admin("operator01", true).unwrap();
    let admin = login_token(center, "operator01", "original-password").await;
    let (status, _) = call(
        center,
        "POST",
        "/v1/auth/login",
        None,
        json!({"email":"operator01","password":"wrong-password"}),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let (status, _) = call(
        center,
        "POST",
        "/v1/auth/password",
        Some(&admin),
        json!({"current_password":"wrong-password","new_password":"new-password"}),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let (status, logs) = call(
        center,
        "GET",
        "/v1/admin/logs?account=missing",
        Some(&admin),
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(logs, json!([]));
    let (status, me) = call(center, "GET", "/v1/auth/me", Some(&admin), json!({})).await;
    assert_eq!(status, StatusCode::OK);
    let owner = me["id"].as_str().unwrap();
    let (status, logs) = call(
        center,
        "GET",
        &format!("/v1/admin/logs?account={owner}"),
        Some(&admin),
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let logs = logs.as_array().unwrap();
    assert_eq!(logs.len(), 2);
    assert_eq!(logs[0]["detail"], "authorization rejected");
    assert_eq!(logs[0]["route"], "auth.password");
    assert_eq!(logs[0]["status"], 401);
    assert_eq!(logs[1]["detail"], "invalid credentials");
    assert_eq!(logs[1]["route"], "auth.login");
    let text = serde_json::to_string(&logs).unwrap();
    assert!(!text.contains("wrong-password") && !text.contains(&admin));
    let other = login_token(center, "other02", "other-password").await;
    let (status, _) = call(center, "GET", "/v1/admin/logs", Some(&other), json!({})).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
}
