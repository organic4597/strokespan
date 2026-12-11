use argon2::{Argon2, PasswordHasher, password_hash::SaltString};
use axum::{
    body::Body,
    http::{Request, StatusCode},
};
use http_body_util::BodyExt;
use pencil_display::authorization::{Authority, DirectVerifier, unix_time};
use rusqlite::{Connection, params};
use serde_json::{Value, json};
use strokespan_center::Center;
use tower::ServiceExt;

#[tokio::test]
async fn legacy_database_and_positional_registration_survive_upgrade() {
    let dir = std::env::temp_dir().join(format!("strokespan-upgrade-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir(&dir).unwrap();
    let database = dir.join("legacy.sqlite");
    let key = Authority::generate_pkcs8().unwrap();
    let password = Argon2::default()
        .hash_password(
            b"fixture-password",
            &SaltString::encode_b64(b"legacy-fixture-salt").unwrap(),
        )
        .unwrap()
        .to_string();
    let fingerprint = "a".repeat(64);
    {
        let db = Connection::open(&database).unwrap();
        // Exact v0.1.2 schema and positional INSERT contract.
        db.execute_batch(
            "PRAGMA foreign_keys=ON;
             CREATE TABLE users(id TEXT PRIMARY KEY, email TEXT UNIQUE NOT NULL, hash TEXT NOT NULL);
             CREATE TABLE logins(hash TEXT PRIMARY KEY, owner TEXT NOT NULL REFERENCES users(id), expires INTEGER NOT NULL);
             CREATE TABLE hosts(id TEXT PRIMARY KEY, owner TEXT NOT NULL REFERENCES users(id), name TEXT NOT NULL, endpoint TEXT NOT NULL, fingerprint TEXT NOT NULL, code_hash TEXT UNIQUE, code_expires INTEGER NOT NULL);",
        )
        .unwrap();
        db.execute(
            "INSERT INTO users VALUES(?1,?2,?3)",
            params!["legacy-owner", "fixture01", password],
        )
        .unwrap();
        db.execute(
            "INSERT INTO hosts VALUES(?1,?2,?3,?4,?5,NULL,0)",
            params![
                "before-upgrade",
                "legacy-owner",
                "Legacy PC",
                "wss://192.168.1.5:45902/session",
                fingerprint
            ],
        )
        .unwrap();
    }
    let center = Center::open(&database, &key).unwrap();
    drop(center);
    {
        let db = Connection::open(&database).unwrap();
        db.execute_batch("PRAGMA foreign_keys=ON").unwrap();
        db.execute(
            "INSERT INTO hosts VALUES(?1,?2,?3,?4,?5,NULL,0)",
            params![
                "after-rollback",
                "legacy-owner",
                "Rollback PC",
                "wss://192.168.1.6:45902/session",
                fingerprint
            ],
        )
        .expect("v0.1.2 positional insert must work after migration");
    }
    let center = Center::open(&database, &key).unwrap();
    let response = center
        .router()
        .oneshot(
            Request::post("/v1/auth/login")
                .header("Content-Type", "application/json")
                .body(Body::from(
                    json!({"email":"fixture01","password":"fixture-password"}).to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let login: Value =
        serde_json::from_slice(&response.into_body().collect().await.unwrap().to_bytes()).unwrap();
    for id in ["before-upgrade", "after-rollback"] {
        let response = center
            .router()
            .oneshot(
                Request::post(format!("/v1/sessions/{id}"))
                    .header(
                        "Authorization",
                        format!("Bearer {}", login["token"].as_str().unwrap()),
                    )
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let grant: Value =
            serde_json::from_slice(&response.into_body().collect().await.unwrap().to_bytes())
                .unwrap();
        let authority = Authority::from_pkcs8(&key).unwrap();
        let verifier = DirectVerifier::new(&authority.public_key(), id, &fingerprint).unwrap();
        assert!(
            verifier
                .consume(grant["token"].as_str().unwrap(), unix_time())
                .is_some()
        );
    }
    drop(center);
    std::fs::remove_dir_all(&dir).unwrap();
}
