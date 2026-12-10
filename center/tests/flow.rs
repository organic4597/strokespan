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
    assert!(html.contains("strokespan-macos-arm64.tar.gz"));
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
    assert_eq!(manifest["assets"].as_array().unwrap().len(), 4);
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
        "/downloads/strokespan-macos-x64.tar.gz",
        "/downloads/other.bin",
    ] {
        let response = center.router().oneshot(get(bad)).await.unwrap();
        assert_eq!(response.status(), StatusCode::NOT_FOUND, "{bad}");
    }
    let _ = std::fs::remove_dir_all(dir);
}
