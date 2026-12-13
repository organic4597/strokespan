use axum::{body::Body, http::Request};
use http_body_util::BodyExt;
use strokespan_center::releases::{ReleaseCatalog, router};
use tower::ServiceExt;

#[tokio::test]
async fn large_download_streams_multiple_frames_with_exact_length() {
    let dir = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
    std::fs::create_dir(&dir).unwrap();
    let data = vec![42; 256 * 1024];
    std::fs::write(dir.join("StrokeSpan-iPad.ipa"), &data).unwrap();
    let response = router(ReleaseCatalog::new(Some(dir.clone())))
        .oneshot(
            Request::get("/downloads/StrokeSpan-iPad.ipa")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.headers()["content-length"], data.len().to_string());
    let mut body = response.into_body();
    let first = body.frame().await.unwrap().unwrap().into_data().unwrap();
    let rest = body.collect().await.unwrap().to_bytes();
    std::fs::remove_dir_all(dir).unwrap();
    assert!(!first.is_empty() && !rest.is_empty());
    assert_eq!([first, rest].concat(), data);
}

async fn manifest(app: &axum::Router, host: &str) -> serde_json::Value {
    let response = app
        .clone()
        .oneshot(
            Request::get("/api/releases/latest")
                .header("host", host)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    serde_json::from_slice(&response.into_body().collect().await.unwrap().to_bytes()).unwrap()
}

#[tokio::test]
async fn manifest_tracks_release_files_but_origin_is_per_request() {
    let dir = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
    std::fs::create_dir(&dir).unwrap();
    let ipa = dir.join("StrokeSpan-iPad.ipa");
    std::fs::write(&ipa, b"abc").unwrap();
    let app = router(ReleaseCatalog::new(Some(dir.clone())));
    let old = manifest(&app, "one.test").await;
    let ipad = &old["assets"][0];
    assert_eq!(
        ipad["sha256"],
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    );
    for key in ["version", "build", "protocol"] {
        assert!(ipad.get(key).is_none());
    }
    let other = manifest(&app, "two.test").await;
    assert_eq!(other["center_origin"], "https://two.test");
    assert_eq!(
        other["assets"][0]["install_url"],
        "apple-magnifier://install?url=https://two.test/downloads/StrokeSpan-iPad.ipa"
    );
    std::fs::write(
        dir.join("release.json"),
        br#"{"version":"v2-beta","ipa_version":"1.2","ipa_build":24,"ipa_protocol":3}"#,
    )
    .unwrap();
    let new = manifest(&app, "one.test").await;
    assert_eq!(new["version"], "v2-beta");
    let ipad = &new["assets"][0];
    assert_eq!(ipad["version"], "1.2");
    assert_eq!(ipad["build"], 24);
    assert_eq!(ipad["protocol"], 3);
    for key in ["version", "build", "protocol"] {
        assert!(new["assets"][1].get(key).is_none());
    }
    std::fs::write(&ipa, b"abcd").unwrap();
    assert_ne!(
        manifest(&app, "one.test").await["assets"][0]["sha256"],
        ipad["sha256"]
    );
    std::fs::write(
        dir.join("SHA256SUMS.txt"),
        format!("{} *StrokeSpan-iPad.ipa\n", "f".repeat(64)),
    )
    .unwrap();
    assert_eq!(
        manifest(&app, "one.test").await["assets"][0]["sha256"],
        "f".repeat(64)
    );
    std::fs::remove_dir_all(dir).unwrap();
    assert_eq!(
        manifest(&app, "one.test").await["assets"][0]["available"],
        false
    );
}
