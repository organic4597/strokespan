mod oauth;
pub mod releases;
mod web_auth;

use std::{
    collections::HashMap,
    net::Ipv4Addr,
    path::Path,
    sync::{Arc, Mutex},
    time::Instant,
};

use anyhow::{Context, Result, ensure};
use argon2::{Argon2, PasswordHash, PasswordHasher, PasswordVerifier, password_hash::SaltString};
use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, Path as UrlPath, State},
    extract::{Query, Request},
    http::{HeaderMap, StatusCode},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{delete, get, post},
};
use pencil_display::authorization::Authority;
pub(crate) use pencil_display::authorization::unix_time;
use ring::{
    digest::{SHA256, digest},
    rand::{SecureRandom, SystemRandom},
};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};

const LOG_RETENTION_SECS: u64 = 3 * 24 * 60 * 60;
const LOG_LIMIT_PER_ACCOUNT: usize = 1000;
const SLOW_REQUEST_MS: u64 = 3000;

pub struct Center {
    db: Mutex<Connection>,
    authority: Authority,
    limits: Mutex<(u64, HashMap<String, u32>)>,
    dummy_hash: String,
    releases: releases::ReleaseCatalog,
}

#[derive(Debug)]
pub(crate) struct Failure(pub(crate) StatusCode);
impl IntoResponse for Failure {
    fn into_response(self) -> Response {
        (
            self.0,
            "Request rejected. Check your credentials, code and device registration.",
        )
            .into_response()
    }
}
pub(crate) type Api<T> = std::result::Result<Json<T>, Failure>;

#[derive(Deserialize, Serialize)]
pub struct Credentials {
    pub email: String,
    pub password: String,
}
#[derive(Deserialize, Serialize)]
pub struct Registration {
    pub name: String,
    pub endpoint: String,
    pub fingerprint: String,
    #[serde(default)]
    pub host_id: Option<String>,
    #[serde(default)]
    pub endpoints: Option<Vec<String>>,
}
#[derive(Deserialize, Serialize)]
pub struct HostRegistration {
    pub host_id: String,
    pub public_key: String,
    pub code: String,
    pub host_token: String,
    pub approved: bool,
}
#[derive(Deserialize, Serialize)]
pub struct Login {
    pub token: String,
    pub refresh_token: String,
    pub expires_in: u64,
}
#[derive(Deserialize)]
pub struct LogoutRequest {
    #[serde(default)]
    pub refresh_token: Option<String>,
}
#[derive(Deserialize)]
pub struct RefreshRequest {
    pub refresh_token: String,
}
#[derive(Serialize)]
pub struct Refreshed {
    pub token: String,
    pub refresh_token: String,
    pub expires_in: u64,
}
#[derive(Deserialize, Serialize)]
pub struct PairRequest {
    pub code: String,
}
#[derive(Deserialize, Serialize)]
pub struct DirectSession {
    pub host_id: String,
    pub endpoint: String,
    pub fingerprint: String,
    pub token: String,
}
#[derive(Deserialize, Serialize)]
pub struct Device {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub online: bool,
    #[serde(default)]
    pub last_seen: u64,
    #[serde(default)]
    pub legacy: bool,
}
#[derive(Deserialize)]
pub struct Heartbeat {
    #[serde(default)]
    pub endpoints: Option<Vec<String>>,
    #[serde(default)]
    pub fingerprint: Option<String>,
    #[serde(default)]
    pub name: Option<String>,
}
#[derive(Serialize)]
pub struct Seen {
    pub last_seen: u64,
    #[serde(default)]
    pub approved: bool,
}

#[derive(Serialize)]
pub struct Approval {
    pub approved: bool,
    pub code: String,
    pub expires_in: u64,
}

impl Center {
    pub fn open(path: &Path, key: &[u8]) -> Result<Arc<Self>> {
        Self::open_with_releases(path, key, None)
    }

    pub fn open_with_releases(
        path: &Path,
        key: &[u8],
        releases_dir: Option<std::path::PathBuf>,
    ) -> Result<Arc<Self>> {
        let db = Connection::open(path)?;
        db.busy_timeout(std::time::Duration::from_secs(5))?;
        db.execute_batch("PRAGMA foreign_keys=ON;
            PRAGMA journal_mode=WAL;
            CREATE TABLE IF NOT EXISTS users(id TEXT PRIMARY KEY, email TEXT UNIQUE NOT NULL, hash TEXT NOT NULL);
            CREATE TABLE IF NOT EXISTS logins(hash TEXT PRIMARY KEY, owner TEXT NOT NULL REFERENCES users(id), expires INTEGER NOT NULL);
            CREATE INDEX IF NOT EXISTS logins_expires ON logins(expires);
            CREATE TABLE IF NOT EXISTS hosts(id TEXT PRIMARY KEY, owner TEXT NOT NULL REFERENCES users(id), name TEXT NOT NULL, endpoint TEXT NOT NULL, fingerprint TEXT NOT NULL, code_hash TEXT UNIQUE, code_expires INTEGER NOT NULL);
            CREATE TABLE IF NOT EXISTS host_state(
                host_id TEXT PRIMARY KEY REFERENCES hosts(id) ON DELETE CASCADE,
                approved INTEGER NOT NULL DEFAULT 0,
                host_token_hash TEXT,
                endpoints TEXT NOT NULL DEFAULT '[]',
                last_seen INTEGER NOT NULL DEFAULT 0
            );
            CREATE TABLE IF NOT EXISTS refresh(
                hash TEXT PRIMARY KEY,
                owner TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
                family TEXT NOT NULL,
                expires INTEGER NOT NULL,
                replaced_by TEXT
            );
            CREATE INDEX IF NOT EXISTS refresh_family ON refresh(family);
            CREATE TABLE IF NOT EXISTS refresh_grace(
                hash TEXT PRIMARY KEY,
                new_token TEXT NOT NULL,
                expires INTEGER NOT NULL
            );
            CREATE TRIGGER IF NOT EXISTS password_change_revokes_refresh
                AFTER UPDATE OF hash ON users
                WHEN OLD.hash != NEW.hash
                BEGIN
                    DELETE FROM refresh WHERE owner=NEW.id;
                END;
            CREATE TRIGGER IF NOT EXISTS refresh_delete_cleans_grace
                AFTER DELETE ON refresh
                BEGIN
                    DELETE FROM refresh_grace WHERE hash=OLD.hash;
                END;
            CREATE TABLE IF NOT EXISTS user_roles(
                user_id TEXT PRIMARY KEY REFERENCES users(id) ON DELETE CASCADE,
                is_admin INTEGER NOT NULL DEFAULT 0,
                provider TEXT NOT NULL DEFAULT 'password',
                created_at INTEGER NOT NULL DEFAULT 0
            );
            CREATE TABLE IF NOT EXISTS oauth_identities(
                provider TEXT NOT NULL,
                subject TEXT NOT NULL,
                user_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
                email TEXT NOT NULL,
                PRIMARY KEY(provider, subject)
            );
            CREATE TABLE IF NOT EXISTS oauth_states(
                state TEXT PRIMARY KEY,
                device_code TEXT,
                expires_at INTEGER NOT NULL
            );
            CREATE TABLE IF NOT EXISTS device_auth_requests(
                code TEXT PRIMARY KEY,
                secret_hash TEXT NOT NULL,
                user_id TEXT REFERENCES users(id) ON DELETE CASCADE,
                expires_at INTEGER NOT NULL
            );
            CREATE TABLE IF NOT EXISTS account_logs(
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                owner TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
                at INTEGER NOT NULL,
                kind TEXT NOT NULL,
                method TEXT NOT NULL,
                route TEXT NOT NULL,
                status INTEGER NOT NULL,
                detail TEXT NOT NULL
            );
            CREATE INDEX IF NOT EXISTS account_logs_owner_at ON account_logs(owner, at DESC);
            CREATE INDEX IF NOT EXISTS account_logs_at ON account_logs(at);
            DELETE FROM refresh_grace WHERE hash NOT IN (SELECT hash FROM refresh);")?;
        prune_logs(&db, unix_time())?;
        Ok(Arc::new(Self {
            db: Mutex::new(db),
            authority: Authority::from_pkcs8(key)?,
            limits: Mutex::default(),
            dummy_hash: password_hash(&random_token())?,
            releases: releases::ReleaseCatalog::new(releases_dir),
        }))
    }

    pub fn add_user(&self, email: &str, password: &str) -> Result<()> {
        let email = normalize_account(email)?;
        let hash = password_hash(password)?;
        let id = random_token();
        let db = self.db.lock().unwrap();
        db.execute(
            "INSERT INTO users VALUES(?1,?2,?3)",
            params![id, email, hash],
        )?;
        db.execute(
            "INSERT OR IGNORE INTO user_roles(user_id,is_admin,provider,created_at) VALUES(?1,0,'password',?2)",
            params![id, unix_time()],
        )?;
        Ok(())
    }

    pub fn set_admin(&self, email: &str, is_admin: bool) -> Result<()> {
        let email = normalize_account(email)?;
        let db = self.db.lock().unwrap();
        let id: String = db
            .query_row("SELECT id FROM users WHERE email=?1", [&email], |row| {
                row.get(0)
            })
            .optional()?
            .context("account not found")?;
        db.execute(
            "INSERT INTO user_roles(user_id,is_admin,provider,created_at) VALUES(?1,?2,'password',?3)
             ON CONFLICT(user_id) DO UPDATE SET is_admin=excluded.is_admin",
            params![id, i64::from(is_admin), unix_time()],
        )?;
        Ok(())
    }

    pub fn set_password(&self, email: &str, password: &str) -> Result<()> {
        let email = normalize_account(email)?;
        let encoded = password_hash(password)?;
        let mut db = self.db.lock().unwrap();
        let tx = db.transaction()?;
        ensure!(
            tx.execute(
                "UPDATE users SET hash=?1 WHERE email=?2",
                params![encoded, email]
            )? == 1,
            "account not found"
        );
        tx.execute(
            "DELETE FROM logins WHERE owner=(SELECT id FROM users WHERE email=?1)",
            [&email],
        )?;
        tx.execute(
            "DELETE FROM refresh WHERE owner=(SELECT id FROM users WHERE email=?1)",
            [&email],
        )?;
        tx.commit()?;
        Ok(())
    }

    pub fn list_users(&self) -> Result<Vec<String>> {
        let db = self.db.lock().unwrap();
        let mut query = db.prepare("SELECT email FROM users ORDER BY email")?;
        Ok(query
            .query_map([], |row| row.get(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?)
    }

    pub fn remove_user(&self, email: &str) -> Result<()> {
        let email = normalize_account(email)?;
        let mut db = self.db.lock().unwrap();
        let tx = db.transaction()?;
        let owner: String = tx
            .query_row("SELECT id FROM users WHERE email=?1", [&email], |row| {
                row.get(0)
            })
            .optional()?
            .context("account not found")?;
        tx.execute("DELETE FROM logins WHERE owner=?1", [&owner])?;
        tx.execute("DELETE FROM refresh WHERE owner=?1", [&owner])?;
        tx.execute("DELETE FROM hosts WHERE owner=?1", [&owner])?;
        tx.execute("DELETE FROM users WHERE id=?1", [&owner])?;
        tx.commit()?;
        Ok(())
    }

    pub fn list_devices(&self, email: &str) -> Result<Vec<Device>> {
        let email = normalize_account(email)?;
        let db = self.db.lock().unwrap();
        let owner: String = db
            .query_row("SELECT id FROM users WHERE email=?1", [&email], |row| {
                row.get(0)
            })
            .optional()?
            .context("account not found")?;
        Ok(device_list(&db, &owner)?)
    }

    pub fn router(self: &Arc<Self>) -> Router {
        let routes = Router::new()
            .route("/healthz", get(|| async { "ok" }))
            .route("/v1/auth/signup", post(signup))
            .route("/v1/auth/login", post(login))
            .route("/v1/auth/logout", post(logout))
            .route("/v1/auth/refresh", post(refresh))
            .route("/v1/auth/me", get(me))
            .route("/v1/auth/password", post(change_password))
            .route("/v1/auth/providers", get(oauth::providers))
            .route("/v1/auth/google/start", get(oauth::google_start))
            .route("/v1/auth/google/callback", get(oauth::google_callback))
            .route("/v1/auth/browser/start", post(oauth::browser_start))
            .route("/v1/auth/browser/approve", post(oauth::browser_approve))
            .route("/v1/auth/browser/exchange", post(oauth::browser_exchange))
            .route("/v1/admin/overview", get(admin_overview))
            .route("/v1/admin/logs", get(admin_logs))
            .route("/v1/admin/users/{id}/role", post(admin_set_role))
            .route("/v1/admin/users/{id}", delete(admin_delete_user))
            .route("/v1/admin/devices/{id}", delete(admin_delete_device))
            .route("/v1/devices", get(devices).post(register))
            .route("/v1/devices/{id}", delete(revoke))
            .route("/v1/devices/{id}/heartbeat", post(heartbeat))
            .route("/v1/devices/{id}/approval", post(approval))
            .route("/v1/pairing/redeem", post(pair))
            .route("/v1/sessions/{id}", post(session))
            .layer(DefaultBodyLimit::max(8192))
            .with_state(Arc::clone(self))
            .merge(web_auth::router())
            .merge(releases::router(self.releases.clone()));
        routes.layer(middleware::from_fn_with_state(
            Arc::clone(self),
            observe_request,
        ))
    }

    /// Remove expired per-account diagnostics. Called at startup, hourly, and on writes.
    pub fn prune_account_logs(&self) -> Result<usize> {
        let db = self
            .connection()
            .map_err(|_| anyhow::anyhow!("database lock"))?;
        Ok(prune_logs(&db, unix_time())?)
    }

    fn owner_from_headers(&self, headers: &HeaderMap) -> Option<String> {
        let token = bearer(headers)?;
        let db = self.db.lock().ok()?;
        let hash = hash(token);
        db.query_row(
            "SELECT owner FROM logins WHERE hash=?1 AND expires>?2",
            params![&hash, unix_time()],
            |r| r.get(0),
        )
        .optional()
        .ok()
        .flatten()
        .or_else(|| {
            db.query_row(
                "SELECT h.owner FROM host_state s JOIN hosts h ON h.id=s.host_id
                     WHERE s.host_token_hash=?1",
                [&hash],
                |r| r.get(0),
            )
            .optional()
            .ok()
            .flatten()
        })
    }

    fn owner_for_email(&self, email: &str) -> Option<String> {
        self.db
            .lock()
            .ok()?
            .query_row("SELECT id FROM users WHERE email=?1", [email], |r| r.get(0))
            .optional()
            .ok()
            .flatten()
    }

    fn log_event(
        &self,
        owner: &str,
        kind: &str,
        method: &str,
        route: &str,
        status: StatusCode,
        detail: &str,
    ) {
        let Ok(db) = self.db.lock() else { return };
        let result: rusqlite::Result<()> = (|| {
            let now = unix_time();
            prune_logs(&db, now)?;
            let tx = db.unchecked_transaction()?;
            tx.execute(
                "INSERT INTO account_logs(owner,at,kind,method,route,status,detail)
                 VALUES(?1,?2,?3,?4,?5,?6,?7)",
                params![
                    owner,
                    now,
                    kind,
                    method,
                    route,
                    i64::from(status.as_u16()),
                    detail
                ],
            )?;
            tx.execute(
                "DELETE FROM account_logs WHERE owner=?1 AND id NOT IN (
                     SELECT id FROM account_logs WHERE owner=?1 ORDER BY id DESC LIMIT ?2
                 )",
                params![owner, LOG_LIMIT_PER_ACCOUNT as i64],
            )?;
            tx.commit()?;
            Ok(())
        })();
        if let Err(err) = result {
            eprintln!("center: account log write failed: {err}");
        }
    }

    fn limit(&self, key: String, max: u32) -> std::result::Result<(), Failure> {
        let minute = unix_time() / 60;
        let mut guard = self
            .limits
            .lock()
            .map_err(|_| internal("rate limit lock"))?;
        if guard.0 != minute {
            guard.0 = minute;
            guard.1.clear();
        }
        if guard.1.len() >= 4096 && !guard.1.contains_key(&key) {
            return Err(Failure(StatusCode::TOO_MANY_REQUESTS));
        }
        let count = guard.1.entry(key).or_insert(0);
        if *count >= max {
            return Err(Failure(StatusCode::TOO_MANY_REQUESTS));
        }
        *count += 1;
        Ok(())
    }

    pub(crate) fn connection(
        &self,
    ) -> std::result::Result<std::sync::MutexGuard<'_, Connection>, Failure> {
        self.db.lock().map_err(|_| internal("database lock"))
    }

    pub(crate) fn owner(&self, headers: &HeaderMap) -> std::result::Result<String, Failure> {
        let token = bearer(headers).ok_or(Failure(StatusCode::UNAUTHORIZED))?;
        self.connection()?
            .query_row(
                "SELECT owner FROM logins WHERE hash=?1 AND expires>?2",
                params![hash(token), unix_time()],
                |row| row.get(0),
            )
            .optional()?
            .ok_or(Failure(StatusCode::UNAUTHORIZED))
    }

    fn grant(
        &self,
        db: &Connection,
        owner: &str,
        host: &str,
    ) -> std::result::Result<DirectSession, Failure> {
        let (endpoint, fingerprint): (String, String) = db
            .query_row(
                "SELECT endpoint,fingerprint FROM hosts WHERE id=?1 AND owner=?2",
                params![host, owner],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?
            .ok_or(Failure(StatusCode::NOT_FOUND))?;
        // Legacy rows have no host_state and were usable before approval existed.
        let approved: Option<i64> = db
            .query_row(
                "SELECT approved FROM host_state WHERE host_id=?1",
                [host],
                |row| row.get(0),
            )
            .optional()?;
        if approved == Some(0) {
            return Err(Failure(StatusCode::NOT_FOUND));
        }
        let token = self
            .authority
            .issue(host, &fingerprint, unix_time())
            .map_err(|_| internal("session signing"))?;
        Ok(DirectSession {
            host_id: host.into(),
            endpoint,
            fingerprint,
            token,
        })
    }

    fn refresh_owner(&self, token: &str) -> std::result::Result<Option<String>, Failure> {
        self.connection()?
            .query_row(
                "SELECT owner FROM refresh WHERE hash=?1",
                [hash(token)],
                |r| r.get(0),
            )
            .optional()
            .map_err(Failure::from)
    }

    /// Rotates a refresh token. The previous token stays usable for 60 seconds
    /// and returns the same replacement, so a lost response can be retried.
    fn refresh_at(&self, token: &str, now: u64) -> std::result::Result<Refreshed, Failure> {
        let mut db = self.connection()?;
        let tx = db.transaction()?;
        tx.execute("DELETE FROM refresh WHERE expires<=?1", [now])?;
        tx.execute("DELETE FROM refresh_grace WHERE expires<=?1", [now])?;
        let row: Option<(String, String, Option<String>)> = tx
            .query_row(
                "SELECT owner,family,replaced_by FROM refresh WHERE hash=?1",
                [hash(token)],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?;
        let Some((owner, family, replaced_by)) = row else {
            tx.commit()?;
            return Err(Failure(StatusCode::UNAUTHORIZED));
        };
        if replaced_by.is_some() {
            let grace: Option<String> = tx
                .query_row(
                    "SELECT new_token FROM refresh_grace WHERE hash=?1",
                    [hash(token)],
                    |r| r.get(0),
                )
                .optional()?;
            let Some(replacement) = grace else {
                tx.execute("DELETE FROM refresh WHERE family=?1", [&family])?;
                tx.commit()?;
                return Err(Failure(StatusCode::UNAUTHORIZED));
            };
            let access = issue_access(&tx, &owner, now)?;
            tx.commit()?;
            return Ok(Refreshed {
                token: access,
                refresh_token: replacement,
                expires_in: 43200,
            });
        }
        let rotations: u32 = tx.query_row(
            "SELECT COUNT(*) FROM refresh_grace g JOIN refresh r ON r.hash=g.hash
             WHERE r.family=?1 AND g.expires>?2",
            params![family, now + 30],
            |row| row.get(0),
        )?;
        if rotations >= 2 {
            tx.commit()?;
            return Err(Failure(StatusCode::TOO_MANY_REQUESTS));
        }
        let replacement = random_token();
        tx.execute(
            "UPDATE refresh SET replaced_by=?2 WHERE hash=?1",
            params![hash(token), hash(&replacement)],
        )?;
        insert_refresh(&tx, &owner, &replacement, &family, now)?;
        tx.execute(
            "INSERT INTO refresh_grace(hash,new_token,expires) VALUES(?1,?2,?3)
             ON CONFLICT(hash) DO UPDATE SET new_token=excluded.new_token, expires=excluded.expires",
            params![hash(token), replacement, now + 60],
        )?;
        tx.execute(
            "UPDATE refresh_grace SET new_token=?1
             WHERE hash IN (SELECT hash FROM refresh WHERE family=?2) AND expires>?3",
            params![replacement, family, now],
        )?;
        let access = issue_access(&tx, &owner, now)?;
        tx.commit()?;
        Ok(Refreshed {
            token: access,
            refresh_token: replacement,
            expires_in: 43200,
        })
    }
}

fn client_ip_key(headers: &HeaderMap) -> String {
    if let Some(ip) = headers
        .get("cf-connecting-ip")
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        return ip.to_string();
    }
    if let Some(ip) = headers
        .get("x-forwarded-for")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.split(',').next())
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        return ip.to_string();
    }
    "direct".to_string()
}

fn is_admin_id(db: &Connection, user_id: &str) -> rusqlite::Result<bool> {
    let flag: Option<i64> = db
        .query_row(
            "SELECT is_admin FROM user_roles WHERE user_id=?1",
            [user_id],
            |r| r.get(0),
        )
        .optional()?;
    Ok(flag.unwrap_or(0) != 0)
}

#[derive(Serialize)]
struct MeResponse {
    id: String,
    email: String,
    is_admin: bool,
    provider: String,
}

#[derive(Deserialize)]
struct ChangePasswordRequest {
    current_password: String,
    new_password: String,
}

#[derive(Deserialize)]
struct SetRoleRequest {
    is_admin: bool,
}

#[derive(Serialize)]
struct AdminUserSummary {
    id: String,
    email: String,
    is_admin: bool,
    provider: String,
    device_count: i64,
    created_at: u64,
}

#[derive(Serialize)]
struct AdminDeviceSummary {
    id: String,
    owner_email: String,
    name: String,
    approved: bool,
    online: bool,
    last_seen: u64,
    endpoints: Vec<String>,
}

#[derive(Serialize)]
struct AdminOverview {
    total_users: usize,
    total_devices: usize,
    online_devices: usize,
    users: Vec<AdminUserSummary>,
    devices: Vec<AdminDeviceSummary>,
}

async fn signup(
    State(center): State<Arc<Center>>,
    headers: HeaderMap,
    Json(body): Json<Credentials>,
) -> Api<Login> {
    center.limit("all-signups".into(), 20)?;
    let ip_key = client_ip_key(&headers);
    center.limit(format!("signup-ip:{ip_key}"), 5)?;
    let email = normalize_account(&body.email).map_err(|_| Failure(StatusCode::BAD_REQUEST))?;
    if body.password.len() < 8 || body.password.len() > 1024 {
        return Err(Failure(StatusCode::BAD_REQUEST));
    }
    blocking(move || {
        let encoded = password_hash(&body.password).map_err(|_| Failure(StatusCode::BAD_REQUEST))?;
        let user_id = random_token();
        let token = random_token();
        let refresh_token = random_token();
        let now = unix_time();
        let mut db = center.connection()?;
        let tx = db.transaction()?;
        let exists: bool = tx
            .query_row("SELECT 1 FROM users WHERE email=?1", [&email], |_| Ok(true))
            .optional()?
            .unwrap_or(false);
        if exists {
            return Err(Failure(StatusCode::CONFLICT));
        }
        tx.execute(
            "INSERT INTO users(id,email,hash) VALUES(?1,?2,?3)",
            params![&user_id, &email, &encoded],
        )?;
        tx.execute(
            "INSERT INTO user_roles(user_id,is_admin,provider,created_at) VALUES(?1,0,'password',?2)",
            params![&user_id, now],
        )?;
        tx.execute(
            "INSERT INTO logins(hash,owner,expires) VALUES(?1,?2,?3)",
            params![hash(&token), &user_id, now + 43200],
        )?;
        let family = random_token();
        insert_refresh(&tx, &user_id, &refresh_token, &family, now)?;
        tx.commit()?;
        Ok(Json(Login {
            token,
            refresh_token,
            expires_in: 43200,
        }))
    })
    .await
}

async fn me(State(center): State<Arc<Center>>, headers: HeaderMap) -> Api<MeResponse> {
    blocking(move || {
        let owner = center.owner(&headers)?;
        let db = center.connection()?;
        let (email, is_admin, provider): (String, i64, String) = db
            .query_row(
                "SELECT u.email, COALESCE(r.is_admin, 0), COALESCE(r.provider, 'password')
                 FROM users u LEFT JOIN user_roles r ON r.user_id = u.id
                 WHERE u.id=?1",
                [&owner],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?
            .ok_or(Failure(StatusCode::UNAUTHORIZED))?;
        Ok(Json(MeResponse {
            id: owner,
            email,
            is_admin: is_admin != 0,
            provider,
        }))
    })
    .await
}

async fn change_password(
    State(center): State<Arc<Center>>,
    headers: HeaderMap,
    Json(body): Json<ChangePasswordRequest>,
) -> Api<bool> {
    if body.new_password.len() < 8 || body.new_password.len() > 1024 {
        return Err(Failure(StatusCode::BAD_REQUEST));
    }
    blocking(move || {
        let owner = center.owner(&headers)?;
        let current_hash: String = center
            .connection()?
            .query_row("SELECT hash FROM users WHERE id=?1", [&owner], |r| r.get(0))
            .optional()?
            .ok_or(Failure(StatusCode::UNAUTHORIZED))?;
        let valid = PasswordHash::new(&current_hash).ok().is_some_and(|h| {
            Argon2::default()
                .verify_password(body.current_password.as_bytes(), &h)
                .is_ok()
        });
        if !valid {
            return Err(Failure(StatusCode::UNAUTHORIZED));
        }
        let encoded =
            password_hash(&body.new_password).map_err(|_| Failure(StatusCode::BAD_REQUEST))?;
        let mut db = center.connection()?;
        let tx = db.transaction()?;
        tx.execute(
            "UPDATE users SET hash=?1 WHERE id=?2",
            params![&encoded, &owner],
        )?;
        tx.execute("DELETE FROM logins WHERE owner=?1", [&owner])?;
        tx.execute("DELETE FROM refresh WHERE owner=?1", [&owner])?;
        tx.commit()?;
        Ok(Json(true))
    })
    .await
}

async fn admin_overview(
    State(center): State<Arc<Center>>,
    headers: HeaderMap,
) -> Api<AdminOverview> {
    blocking(move || {
        let owner = center.owner(&headers)?;
        let db = center.connection()?;
        if !is_admin_id(&db, &owner)? {
            return Err(Failure(StatusCode::FORBIDDEN));
        }
        let mut uq = db.prepare(
            "SELECT u.id, u.email, COALESCE(r.is_admin, 0), COALESCE(r.provider, 'password'),
                    COALESCE(r.created_at, 0),
                    (SELECT COUNT(*) FROM hosts h WHERE h.owner = u.id)
             FROM users u
             LEFT JOIN user_roles r ON r.user_id = u.id
             ORDER BY u.email",
        )?;
        let users: Vec<AdminUserSummary> = uq
            .query_map([], |r| {
                Ok(AdminUserSummary {
                    id: r.get(0)?,
                    email: r.get(1)?,
                    is_admin: r.get::<_, i64>(2)? != 0,
                    provider: r.get(3)?,
                    created_at: r.get::<_, i64>(4).unwrap_or(0).max(0) as u64,
                    device_count: r.get(5)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;

        let now = unix_time();
        let mut dq = db.prepare(
            "SELECT h.id, u.email, h.name, COALESCE(s.approved, 1), COALESCE(s.last_seen, 0),
                    COALESCE(s.endpoints, ''), h.endpoint
             FROM hosts h
             JOIN users u ON u.id = h.owner
             LEFT JOIN host_state s ON s.host_id = h.id
             ORDER BY u.email, h.name",
        )?;
        let devices: Vec<AdminDeviceSummary> = dq
            .query_map([], |r| {
                let last_seen = r.get::<_, i64>(4).unwrap_or(0).max(0) as u64;
                let ep_json: String = r.get(5)?;
                let fallback: String = r.get(6)?;
                let mut endpoints: Vec<String> = serde_json::from_str(&ep_json).unwrap_or_default();
                if endpoints.is_empty() && !fallback.is_empty() {
                    endpoints.push(fallback);
                }
                Ok(AdminDeviceSummary {
                    id: r.get(0)?,
                    owner_email: r.get(1)?,
                    name: r.get(2)?,
                    approved: r.get::<_, i64>(3)? != 0,
                    online: last_seen > 0 && now.saturating_sub(last_seen) <= 90,
                    last_seen,
                    endpoints,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;

        let online_devices = devices.iter().filter(|d| d.online).count();
        Ok(Json(AdminOverview {
            total_users: users.len(),
            total_devices: devices.len(),
            online_devices,
            users,
            devices,
        }))
    })
    .await
}

async fn admin_set_role(
    State(center): State<Arc<Center>>,
    headers: HeaderMap,
    axum::extract::Path(target_id): axum::extract::Path<String>,
    Json(body): Json<SetRoleRequest>,
) -> Api<bool> {
    blocking(move || {
        let owner = center.owner(&headers)?;
        let db = center.connection()?;
        if !is_admin_id(&db, &owner)? {
            return Err(Failure(StatusCode::FORBIDDEN));
        }
        if owner == target_id && !body.is_admin {
            return Err(Failure(StatusCode::BAD_REQUEST));
        }
        let exists: bool = db
            .query_row("SELECT 1 FROM users WHERE id=?1", [&target_id], |_| Ok(true))
            .optional()?
            .unwrap_or(false);
        if !exists {
            return Err(Failure(StatusCode::NOT_FOUND));
        }
        db.execute(
            "INSERT INTO user_roles(user_id,is_admin,provider,created_at) VALUES(?1,?2,'password',?3)
             ON CONFLICT(user_id) DO UPDATE SET is_admin=excluded.is_admin",
            params![&target_id, i64::from(body.is_admin), unix_time()],
        )?;
        Ok(Json(true))
    })
    .await
}

async fn admin_delete_user(
    State(center): State<Arc<Center>>,
    headers: HeaderMap,
    axum::extract::Path(target_id): axum::extract::Path<String>,
) -> Api<bool> {
    blocking(move || {
        let owner = center.owner(&headers)?;
        let mut db = center.connection()?;
        if !is_admin_id(&db, &owner)? {
            return Err(Failure(StatusCode::FORBIDDEN));
        }
        if owner == target_id {
            return Err(Failure(StatusCode::BAD_REQUEST));
        }
        let tx = db.transaction()?;
        tx.execute("DELETE FROM logins WHERE owner=?1", [&target_id])?;
        tx.execute("DELETE FROM refresh WHERE owner=?1", [&target_id])?;
        tx.execute("DELETE FROM hosts WHERE owner=?1", [&target_id])?;
        let removed = tx.execute("DELETE FROM users WHERE id=?1", [&target_id])?;
        tx.commit()?;
        if removed == 0 {
            return Err(Failure(StatusCode::NOT_FOUND));
        }
        Ok(Json(true))
    })
    .await
}

async fn admin_delete_device(
    State(center): State<Arc<Center>>,
    headers: HeaderMap,
    axum::extract::Path(host_id): axum::extract::Path<String>,
) -> Api<bool> {
    blocking(move || {
        let owner = center.owner(&headers)?;
        let db = center.connection()?;
        if !is_admin_id(&db, &owner)? {
            return Err(Failure(StatusCode::FORBIDDEN));
        }
        let removed = db.execute("DELETE FROM hosts WHERE id=?1", [&host_id])?;
        if removed == 0 {
            return Err(Failure(StatusCode::NOT_FOUND));
        }
        Ok(Json(true))
    })
    .await
}

#[derive(Deserialize)]
struct AccountLogQuery {
    account: Option<String>,
    #[serde(default)]
    limit: Option<u32>,
}

#[derive(Serialize)]
struct AccountLog {
    account: String,
    at: u64,
    kind: String,
    method: String,
    route: String,
    status: u16,
    detail: String,
}

async fn admin_logs(
    State(center): State<Arc<Center>>,
    headers: HeaderMap,
    Query(query): Query<AccountLogQuery>,
) -> Api<Vec<AccountLog>> {
    let limit = query.limit.unwrap_or(100).clamp(1, 200) as i64;
    let account = query.account.filter(|value| !value.is_empty());
    blocking(move || {
        let owner = center.owner(&headers)?;
        let db = center.connection()?;
        if !is_admin_id(&db, &owner)? {
            return Err(Failure(StatusCode::FORBIDDEN));
        }
        prune_logs(&db, unix_time())?;
        let mut statement = db.prepare(
            "SELECT u.email, l.at, l.kind, l.method, l.route, l.status, l.detail
             FROM account_logs l JOIN users u ON u.id=l.owner
             WHERE (?1 IS NULL OR l.owner=?1)
             ORDER BY l.id DESC LIMIT ?2",
        )?;
        let logs = statement
            .query_map(params![account, limit], |row| {
                Ok(AccountLog {
                    account: row.get(0)?,
                    at: row.get(1)?,
                    kind: row.get(2)?,
                    method: row.get(3)?,
                    route: row.get(4)?,
                    status: row.get(5)?,
                    detail: row.get(6)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(Json(logs))
    })
    .await
}

fn route_label(path: &str) -> &'static str {
    match path {
        "/v1/auth/signup" => "auth.signup",
        "/v1/auth/login" => "auth.login",
        "/v1/auth/logout" => "auth.logout",
        "/v1/auth/refresh" => "auth.refresh",
        "/v1/auth/me" => "auth.me",
        "/v1/auth/password" => "auth.password",
        "/v1/auth/google/callback" => "auth.google_callback",
        "/v1/auth/browser/start" => "auth.browser_start",
        "/v1/auth/browser/approve" => "auth.browser_approve",
        "/v1/auth/browser/exchange" => "auth.browser_exchange",
        "/v1/devices" => "devices",
        "/v1/pairing/redeem" => "pairing.redeem",
        "/v1/admin/overview" => "admin.overview",
        "/v1/admin/logs" => "admin.logs",
        "/v1/sessions" => "session.grant",
        "/v1/releases" => "releases",
        _ if path.starts_with("/v1/devices/") && path.ends_with("/heartbeat") => {
            "devices.heartbeat"
        }
        _ if path.starts_with("/v1/devices/") && path.ends_with("/approval") => "devices.approval",
        _ if path.starts_with("/v1/devices/") => "devices.item",
        _ if path.starts_with("/v1/sessions/") => "session.grant",
        _ if path.starts_with("/v1/admin/users/") => "admin.users",
        _ if path.starts_with("/v1/admin/devices/") => "admin.devices",
        _ => "other",
    }
}

/// Records failed and slow requests without changing their timing or status.
/// Only fixed route labels and short status descriptions are stored.
async fn record_log(
    center: Arc<Center>,
    owner: String,
    kind: &'static str,
    method: &str,
    route: &'static str,
    status: StatusCode,
    detail: &'static str,
) {
    let method = method.to_owned();
    let _ = tokio::task::spawn_blocking(move || {
        center.log_event(&owner, kind, &method, route, status, detail);
    })
    .await;
}

async fn observe_request(
    State(center): State<Arc<Center>>,
    request: Request,
    next: Next,
) -> Response {
    let method = request.method().as_str().to_owned();
    let route = route_label(request.uri().path());
    let headers = request.headers().clone();
    let owner = {
        let center = Arc::clone(&center);
        tokio::task::spawn_blocking(move || center.owner_from_headers(&headers))
            .await
            .ok()
            .flatten()
    };
    let started = Instant::now();
    let response = next.run(request).await;
    let elapsed = started.elapsed().as_millis() as u64;
    if let Some(owner) = owner {
        let status = response.status();
        let (kind, detail) = if status == StatusCode::TOO_MANY_REQUESTS {
            ("rate_limited", "rate limit exceeded")
        } else if status.is_server_error() {
            ("server_error", "server failed to process request")
        } else if status == StatusCode::UNAUTHORIZED || status == StatusCode::FORBIDDEN {
            ("auth_error", "authorization rejected")
        } else if status.is_client_error() {
            ("request_error", "request rejected")
        } else if elapsed >= SLOW_REQUEST_MS {
            ("slow_request", "slow response")
        } else {
            return response;
        };
        record_log(center, owner, kind, &method, route, status, detail).await;
    }
    response
}

async fn login(State(center): State<Arc<Center>>, Json(body): Json<Credentials>) -> Api<Login> {
    let email = body.email.trim().to_ascii_lowercase();
    let result = login_inner(Arc::clone(&center), email.clone(), body).await;
    if let Err(Failure(status)) = &result {
        let center = Arc::clone(&center);
        let email = email.clone();
        let status = *status;
        let _ = tokio::task::spawn_blocking(move || {
            let Some(owner) = center.owner_for_email(&email) else {
                return;
            };
            let detail = match status {
                StatusCode::UNAUTHORIZED => "invalid credentials",
                StatusCode::TOO_MANY_REQUESTS => "rate limited",
                StatusCode::BAD_REQUEST => "invalid login request",
                _ => "login failed",
            };
            center.log_event(&owner, "auth_error", "POST", "auth.login", status, detail);
        })
        .await;
    }
    result
}

async fn login_inner(center: Arc<Center>, email: String, body: Credentials) -> Api<Login> {
    center.limit("all-logins".into(), 30)?;
    if email.len() > 254 || body.password.len() > 1024 {
        return Err(Failure(StatusCode::BAD_REQUEST));
    }
    center.limit(format!("login:{email}"), 5)?;
    blocking(move || {
        let row: Option<(String, String)> = center
            .connection()?
            .query_row("SELECT id,hash FROM users WHERE email=?1", [&email], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })
            .optional()?;
        let encoded = row
            .as_ref()
            .map(|(_, hash)| hash)
            .unwrap_or(&center.dummy_hash);
        let valid = PasswordHash::new(encoded).ok().is_some_and(|hash| {
            Argon2::default()
                .verify_password(body.password.as_bytes(), &hash)
                .is_ok()
        });
        let Some((owner, encoded)) = row.filter(|_| valid) else {
            return Err(Failure(StatusCode::UNAUTHORIZED));
        };
        let token = random_token();
        let refresh_token = random_token();
        let now = unix_time();
        let mut db = center.connection()?;
        let tx = db.transaction()?;
        tx.execute("DELETE FROM logins WHERE expires<=?1", [now])?;
        tx.execute("DELETE FROM refresh WHERE expires<=?1", [now])?;
        tx.execute("DELETE FROM refresh_grace WHERE expires<=?1", [now])?;
        // Password verification runs without the DB lock; reject a reset or deletion during it.
        let inserted = tx.execute(
            "INSERT INTO logins SELECT ?1,id,?3 FROM users WHERE id=?2 AND hash=?4",
            params![hash(&token), &owner, now + 43200, encoded],
        )?;
        if inserted != 1 {
            return Err(Failure(StatusCode::UNAUTHORIZED));
        }
        let family = random_token();
        insert_refresh(&tx, &owner, &refresh_token, &family, now)?;
        tx.commit()?;
        Ok(Json(Login {
            token,
            refresh_token,
            expires_in: 43200,
        }))
    })
    .await
}

async fn logout(
    State(center): State<Arc<Center>>,
    headers: HeaderMap,
    body: Option<Json<LogoutRequest>>,
) -> Api<bool> {
    blocking(move || {
        let owner = center.owner(&headers)?;
        let access = hash(bearer(&headers).ok_or(Failure(StatusCode::UNAUTHORIZED))?);
        let mut db = center.connection()?;
        let tx = db.transaction()?;
        if let Some(refresh) = body.as_ref().and_then(|body| body.refresh_token.as_deref()) {
            tx.execute(
                "DELETE FROM refresh WHERE family=
                 (SELECT family FROM refresh WHERE hash=?1 AND owner=?2)",
                params![hash(refresh), owner],
            )?;
        }
        tx.execute("DELETE FROM logins WHERE hash=?1", [&access])?;
        tx.commit()?;
        Ok(Json(true))
    })
    .await
}

async fn refresh(
    State(center): State<Arc<Center>>,
    Json(body): Json<RefreshRequest>,
) -> Api<Refreshed> {
    let token = body.refresh_token;
    blocking(move || {
        let owner = center.refresh_owner(&token)?;
        let result = (|| {
            if let Some(owner) = &owner {
                center.limit(format!("refresh:{owner}"), 10)?;
            }
            Ok(Json(center.refresh_at(&token, unix_time())?))
        })();
        if let Err(Failure(status)) = &result
            && let Some(owner) = &owner
        {
            let detail = match *status {
                StatusCode::TOO_MANY_REQUESTS => "refresh rate limited",
                StatusCode::UNAUTHORIZED => "refresh token rejected",
                _ => "refresh failed",
            };
            center.log_event(owner, "auth_error", "POST", "auth.refresh", *status, detail);
        }
        result
    })
    .await
}

async fn register(
    State(center): State<Arc<Center>>,
    headers: HeaderMap,
    Json(body): Json<Registration>,
) -> Api<HostRegistration> {
    blocking(move || register_sync(center, headers, body)).await
}

fn register_sync(
    center: Arc<Center>,
    headers: HeaderMap,
    body: Registration,
) -> Api<HostRegistration> {
    let owner = center.owner(&headers)?;
    center.limit(format!("register:{owner}"), 5)?;
    if body.name.trim().is_empty()
        || body.name.len() > 100
        || !valid_endpoint(&body.endpoint)
        || body.fingerprint.len() != 64
        || !body
            .fingerprint
            .bytes()
            .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
    {
        return Err(Failure(StatusCode::BAD_REQUEST));
    }
    let endpoints = registration_endpoints(&body)?;
    let endpoint = endpoints[0].clone();
    let mut db = center.connection()?;
    let tx = db.transaction()?;
    let now = unix_time();
    let token = random_token();
    let mut code = String::new();

    if let Some(host_id) = body.host_id.as_deref() {
        let existing: Option<String> = tx
            .query_row("SELECT owner FROM hosts WHERE id=?1", [host_id], |r| {
                r.get(0)
            })
            .optional()?;
        match existing.as_deref() {
            None => return Err(Failure(StatusCode::NOT_FOUND)),
            Some(owner_of_host) if owner_of_host != owner => {
                return Err(Failure(StatusCode::FORBIDDEN));
            }
            Some(_) => {}
        }
        let name = unique_name(&tx, &owner, &body.name, Some(host_id))?;
        // A row without host_state predates this feature and was already usable.
        let approved: bool = tx
            .query_row(
                "SELECT approved FROM host_state WHERE host_id=?1",
                [host_id],
                |r| r.get::<_, i64>(0),
            )
            .optional()?
            .is_none_or(|value| value != 0);
        if !approved {
            code = fresh_code(&tx)?;
        }
        let code_hash = (!code.is_empty()).then(|| hash(&code));
        let code_expires = if code.is_empty() { 0 } else { now + 300 };
        tx.execute(
            "UPDATE hosts SET name=?2,endpoint=?3,fingerprint=?4,code_hash=?5,code_expires=?6 WHERE id=?1",
            params![host_id, name, endpoint, body.fingerprint, code_hash, code_expires],
        )?;
        tx.execute(
            "INSERT INTO host_state(host_id,approved,host_token_hash,endpoints,last_seen)
             VALUES(?1,?2,?3,?4,?5)
             ON CONFLICT(host_id) DO UPDATE SET
               host_token_hash=excluded.host_token_hash,
               endpoints=excluded.endpoints,
               last_seen=excluded.last_seen",
            params![
                host_id,
                approved as i64,
                hash(&token),
                endpoints_json(&endpoints),
                now
            ],
        )?;
        tx.commit()?;
        return Ok(Json(HostRegistration {
            host_id: host_id.to_string(),
            public_key: center.authority.public_key(),
            code,
            host_token: token,
            approved,
        }));
    }

    let host_id = random_token();
    let name = unique_name(&tx, &owner, &body.name, None)?;
    code = fresh_code(&tx)?;
    tx.execute(
        "INSERT INTO hosts VALUES(?1,?2,?3,?4,?5,?6,?7)",
        params![
            host_id,
            owner,
            name,
            endpoint,
            body.fingerprint,
            hash(&code),
            now + 300
        ],
    )?;
    tx.execute(
        "INSERT INTO host_state(host_id,approved,host_token_hash,endpoints,last_seen)
         VALUES(?1,0,?2,?3,?4)",
        params![host_id, hash(&token), endpoints_json(&endpoints), now],
    )?;
    tx.commit()?;
    Ok(Json(HostRegistration {
        host_id,
        public_key: center.authority.public_key(),
        code,
        host_token: token,
        approved: false,
    }))
}

pub(crate) fn insert_refresh(
    tx: &Connection,
    owner: &str,
    token: &str,
    family: &str,
    now: u64,
) -> rusqlite::Result<()> {
    tx.execute(
        "INSERT INTO refresh(hash,owner,family,expires) VALUES(?1,?2,?3,?4)",
        params![hash(token), owner, family, now + 2_592_000],
    )?;
    Ok(())
}

fn issue_access(tx: &Connection, owner: &str, now: u64) -> rusqlite::Result<String> {
    let token = random_token();
    tx.execute(
        "INSERT INTO logins(hash,owner,expires) VALUES(?1,?2,?3)",
        params![hash(&token), owner, now + 43200],
    )?;
    Ok(token)
}

fn fresh_code(tx: &Connection) -> std::result::Result<String, Failure> {
    for _ in 0..16 {
        let code = random_code();
        let exists: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM hosts WHERE code_hash=?1)",
            [hash(&code)],
            |r| r.get(0),
        )?;
        if !exists {
            return Ok(code);
        }
    }
    Err(Failure(StatusCode::SERVICE_UNAVAILABLE))
}

fn registration_endpoints(body: &Registration) -> std::result::Result<Vec<String>, Failure> {
    let mut endpoints = body.endpoints.clone().unwrap_or_default();
    if endpoints.is_empty() {
        endpoints.push(body.endpoint.clone());
    }
    normalize_endpoints(endpoints)
}

fn normalize_endpoints(endpoints: Vec<String>) -> std::result::Result<Vec<String>, Failure> {
    if endpoints.is_empty()
        || endpoints.len() > 8
        || !endpoints.iter().all(|value| valid_endpoint(value))
    {
        return Err(Failure(StatusCode::BAD_REQUEST));
    }
    let mut unique = Vec::with_capacity(endpoints.len());
    for endpoint in endpoints {
        if !unique.contains(&endpoint) {
            unique.push(endpoint);
        }
    }
    Ok(unique)
}

fn endpoints_json(endpoints: &[String]) -> String {
    serde_json::to_string(endpoints).expect("serialize endpoints")
}

/// Keeps same-named PCs separate instead of replacing the older registration.
fn unique_name(
    tx: &rusqlite::Transaction,
    owner: &str,
    desired: &str,
    exclude: Option<&str>,
) -> rusqlite::Result<String> {
    let mut statement =
        tx.prepare("SELECT name FROM hosts WHERE owner=?1 AND (?2 IS NULL OR id<>?2)")?;
    let taken: Vec<String> = statement
        .query_map(params![owner, exclude], |row| row.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    if !taken.iter().any(|name| name == desired) {
        return Ok(desired.to_string());
    }
    let mut number = 2;
    loop {
        let candidate = format!("{desired} ({number})");
        if !taken.iter().any(|name| name == &candidate) {
            return Ok(candidate);
        }
        number += 1;
    }
}

fn host_approved(
    db: &Connection,
    headers: &HeaderMap,
    id: &str,
) -> std::result::Result<bool, Failure> {
    let token = bearer(headers).ok_or(Failure(StatusCode::UNAUTHORIZED))?;
    db.query_row(
        "SELECT approved FROM host_state WHERE host_id=?1 AND host_token_hash=?2",
        params![id, hash(token)],
        |row| row.get::<_, bool>(0),
    )
    .optional()?
    .ok_or(Failure(StatusCode::UNAUTHORIZED))
}

async fn approval(
    State(center): State<Arc<Center>>,
    headers: HeaderMap,
    UrlPath(id): UrlPath<String>,
) -> Api<Approval> {
    blocking(move || {
        let mut db = center.connection()?;
        let tx = db.transaction()?;
        let approved = host_approved(&tx, &headers, &id)?;
        center.limit(format!("approval:{id}"), 5)?;
        let code = if approved {
            String::new()
        } else {
            fresh_code(&tx)?
        };
        if !approved {
            tx.execute(
                "UPDATE hosts SET code_hash=?2,code_expires=?3 WHERE id=?1",
                params![id, hash(&code), unix_time() + 300],
            )?;
        }
        tx.commit()?;
        Ok(Json(Approval {
            approved,
            code,
            expires_in: if approved { 0 } else { 300 },
        }))
    })
    .await
}

async fn heartbeat(
    State(center): State<Arc<Center>>,
    headers: HeaderMap,
    UrlPath(id): UrlPath<String>,
    Json(body): Json<Heartbeat>,
) -> Api<Seen> {
    blocking(move || heartbeat_sync(center, headers, id, body)).await
}

fn heartbeat_sync(
    center: Arc<Center>,
    headers: HeaderMap,
    id: String,
    body: Heartbeat,
) -> Api<Seen> {
    let _ = bearer(&headers).ok_or(Failure(StatusCode::UNAUTHORIZED))?;
    if let Some(fingerprint) = &body.fingerprint
        && (fingerprint.len() != 64
            || !fingerprint
                .bytes()
                .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase()))
    {
        return Err(Failure(StatusCode::BAD_REQUEST));
    }
    let endpoints = body
        .endpoints
        .clone()
        .map(normalize_endpoints)
        .transpose()?;
    let now = unix_time();
    let mut db = center.connection()?;
    let tx = db.transaction()?;
    let approved = host_approved(&tx, &headers, &id)?;
    center.limit(format!("heartbeat:{id}"), 12)?;
    if let Some(endpoints) = &endpoints {
        tx.execute(
            "UPDATE host_state SET endpoints=?2 WHERE host_id=?1",
            params![id, endpoints_json(endpoints)],
        )?;
        tx.execute(
            "UPDATE hosts SET endpoint=?2 WHERE id=?1",
            params![id, endpoints[0]],
        )?;
    }
    if let Some(fingerprint) = &body.fingerprint {
        tx.execute(
            "UPDATE hosts SET fingerprint=?2 WHERE id=?1",
            params![id, fingerprint],
        )?;
    }
    if let Some(raw_name) = &body.name {
        let trimmed = raw_name.trim();
        if !trimmed.is_empty() && trimmed.chars().count() <= 80 {
            tx.execute("UPDATE hosts SET name=?2 WHERE id=?1", params![id, trimmed])?;
        }
    }
    tx.execute(
        "UPDATE host_state SET last_seen=?2 WHERE host_id=?1",
        params![id, now],
    )?;
    tx.commit()?;
    Ok(Json(Seen {
        last_seen: now,
        approved,
    }))
}

async fn pair(
    State(center): State<Arc<Center>>,
    headers: HeaderMap,
    Json(body): Json<PairRequest>,
) -> Api<DirectSession> {
    blocking(move || {
        let owner = center.owner(&headers)?;
        center.limit(format!("pair:{owner}"), 5)?;
        if body.code.len() != 6 || !body.code.bytes().all(|c| c.is_ascii_digit()) {
            return Err(Failure(StatusCode::BAD_REQUEST));
        }
        let mut db = center.connection()?;
        let tx = db.transaction()?;
        let id: String = tx
            .query_row(
                "SELECT id FROM hosts WHERE owner=?1 AND code_hash=?2 AND code_expires>?3",
                params![owner, hash(&body.code), unix_time()],
                |r| r.get(0),
            )
            .optional()?
            .ok_or(Failure(StatusCode::BAD_REQUEST))?;
        tx.execute(
            "UPDATE hosts SET code_hash=NULL,code_expires=0 WHERE id=?1",
            [&id],
        )?;
        tx.execute(
            "INSERT INTO host_state(host_id,approved) VALUES(?1,1)
         ON CONFLICT(host_id) DO UPDATE SET approved=1",
            [&id],
        )?;
        let grant = center.grant(&tx, &owner, &id)?;
        tx.commit()?;
        Ok(Json(grant))
    })
    .await
}

async fn session(
    State(center): State<Arc<Center>>,
    headers: HeaderMap,
    UrlPath(id): UrlPath<String>,
) -> Api<DirectSession> {
    blocking(move || {
        let owner = center.owner(&headers)?;
        center.limit(format!("session:{owner}"), 30)?;
        let db = center.connection()?;
        Ok(Json(center.grant(&db, &owner, &id)?))
    })
    .await
}

async fn devices(State(center): State<Arc<Center>>, headers: HeaderMap) -> Api<Vec<Device>> {
    blocking(move || {
        let owner = center.owner(&headers)?;
        let db = center.connection()?;
        Ok(Json(device_list(&db, &owner)?))
    })
    .await
}

fn device_list(db: &Connection, owner: &str) -> rusqlite::Result<Vec<Device>> {
    let now = unix_time();
    let mut query = db.prepare(
        "SELECT hosts.id,hosts.name,COALESCE(host_state.last_seen,0),host_state.host_id IS NULL
         FROM hosts LEFT JOIN host_state ON host_state.host_id=hosts.id
         WHERE hosts.owner=?1 AND (host_state.host_id IS NULL OR host_state.approved=1)
         ORDER BY hosts.name",
    )?;
    query
        .query_map([owner], |row| {
            let last_seen: u64 = row.get(2)?;
            let legacy: bool = row.get(3)?;
            Ok(Device {
                id: row.get(0)?,
                name: row.get(1)?,
                online: !legacy && last_seen + 90 > now,
                last_seen,
                legacy,
            })
        })?
        .collect()
}

async fn revoke(
    State(center): State<Arc<Center>>,
    headers: HeaderMap,
    UrlPath(id): UrlPath<String>,
) -> Api<bool> {
    blocking(move || {
        let owner = center.owner(&headers)?;
        let changed = center.connection()?.execute(
            "DELETE FROM hosts WHERE id=?1 AND owner=?2",
            params![id, owner],
        )?;
        if changed == 0 {
            return Err(Failure(StatusCode::NOT_FOUND));
        }
        Ok(Json(true))
    })
    .await
}

pub(crate) async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> Api<T> + Send + 'static,
) -> Api<T> {
    tokio::task::spawn_blocking(work).await.map_err(|err| {
        internal(if err.is_panic() {
            "request worker panic"
        } else {
            "request worker cancelled"
        })
    })?
}

impl From<rusqlite::Error> for Failure {
    #[track_caller]
    fn from(err: rusqlite::Error) -> Self {
        // SQLite messages can contain values from the request or database.
        let location = std::panic::Location::caller();
        if let Some(code) = err.sqlite_error() {
            eprintln!(
                "center: SQL {:?} ({}) at {location}",
                code.code, code.extended_code
            );
        } else {
            eprintln!("center: SQL binding or row conversion at {location}");
        }
        Failure(StatusCode::INTERNAL_SERVER_ERROR)
    }
}

#[track_caller]
pub(crate) fn internal(category: &'static str) -> Failure {
    eprintln!(
        "center: {category} failed at {}",
        std::panic::Location::caller()
    );
    Failure(StatusCode::INTERNAL_SERVER_ERROR)
}
fn prune_logs(db: &Connection, now: u64) -> rusqlite::Result<usize> {
    let cutoff = now.saturating_sub(LOG_RETENTION_SECS);
    db.execute("DELETE FROM account_logs WHERE at<=?1", [cutoff])
}

fn bearer(headers: &HeaderMap) -> Option<&str> {
    headers
        .get("Authorization")?
        .to_str()
        .ok()?
        .strip_prefix("Bearer ")
}
pub(crate) fn hash(value: &str) -> String {
    digest(&SHA256, value.as_bytes())
        .as_ref()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}
pub(crate) fn random_token() -> String {
    format!(
        "{}{}",
        uuid::Uuid::new_v4().simple(),
        uuid::Uuid::new_v4().simple()
    )
}
fn random_code() -> String {
    loop {
        let mut bytes = [0; 4];
        SystemRandom::new().fill(&mut bytes).expect("OS randomness");
        let number = u32::from_le_bytes(bytes);
        if number < u32::MAX - (u32::MAX % 1_000_000) {
            return format!("{:06}", number % 1_000_000);
        }
    }
}
pub(crate) fn password_hash(password: &str) -> Result<String> {
    ensure!(
        (8..=1024).contains(&password.len()),
        "password must have 8..1024 UTF-8 bytes"
    );
    let salt = SaltString::encode_b64(uuid::Uuid::new_v4().as_bytes())
        .map_err(|_| anyhow::anyhow!("generate salt"))?;
    Argon2::default()
        .hash_password(password.as_bytes(), &salt)
        .map(|h| h.to_string())
        .map_err(|_| anyhow::anyhow!("hash password"))
}

pub(crate) fn normalize_account(email: &str) -> Result<String> {
    let email = email.trim().to_ascii_lowercase();
    ensure!(
        !email.is_empty() && email.len() <= 254 && !email.chars().any(char::is_whitespace),
        "invalid account identifier"
    );
    Ok(email)
}
pub fn valid_endpoint(value: &str) -> bool {
    value
        .strip_prefix("wss://")
        .and_then(|s| s.strip_suffix("/session"))
        .and_then(|s| s.parse::<std::net::SocketAddrV4>().ok())
        .is_some_and(|s| {
            s.port() != 0
                && (s.ip().is_private() || s.ip().is_link_local() || *s.ip() == Ipv4Addr::LOCALHOST)
        })
}

pub fn load_key(path: &Path) -> Result<Vec<u8>> {
    match std::fs::read(path) {
        Ok(bytes) => {
            Authority::from_pkcs8(&bytes)?;
            Ok(bytes)
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            use std::io::Write;
            let bytes = Authority::generate_pkcs8()?;
            let mut options = std::fs::OpenOptions::new();
            options.write(true).create_new(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                options.mode(0o600);
            }
            options
                .open(path)
                .context("create center signing key")?
                .write_all(&bytes)?;
            Ok(bytes)
        }
        Err(error) => Err(error.into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn database_contention_yields_to_other_requests() {
        use std::{sync::mpsc, time::Duration};
        let center =
            Center::open(Path::new(":memory:"), &Authority::generate_pkcs8().unwrap()).unwrap();
        let other = center.clone();
        let (locked, ready) = mpsc::channel();
        let (release, wait) = mpsc::channel();
        let holder = std::thread::spawn(move || {
            let _guard = other.db.lock().unwrap();
            locked.send(()).unwrap();
            wait.recv_timeout(Duration::from_secs(3))
        });
        ready.recv().unwrap();
        let mut headers = HeaderMap::new();
        headers.insert("authorization", "Bearer fixture".parse().unwrap());
        let request = devices(State(center), headers);
        tokio::pin!(request);
        tokio::select! {
            biased;
            _ = &mut request => panic!("request blocked the runtime until the lock timed out"),
            _ = std::future::ready(()) => release.send(()).unwrap(),
        }
        holder.join().unwrap().unwrap();
        assert!(matches!(
            request.await,
            Err(Failure(StatusCode::UNAUTHORIZED))
        ));
    }

    #[tokio::test]
    async fn sql_failure_returns_generic_server_error() {
        use axum::{body::Body, http::Request};
        use http_body_util::BodyExt;
        use tower::ServiceExt;

        let center =
            Center::open(Path::new(":memory:"), &Authority::generate_pkcs8().unwrap()).unwrap();
        center
            .connection()
            .unwrap()
            .execute_batch(
                "DROP TABLE logins; CREATE VIEW logins AS SELECT * FROM private_sql_marker;",
            )
            .unwrap();
        let request = Request::get("/v1/devices")
            .header("authorization", "Bearer private_auth_marker")
            .body(Body::empty())
            .unwrap();
        let response = center.router().oneshot(request).await.unwrap();
        assert_eq!(response.status(), StatusCode::INTERNAL_SERVER_ERROR);
        let body = response.into_body().collect().await.unwrap().to_bytes();
        assert_eq!(
            &body[..],
            b"Request rejected. Check your credentials, code and device registration."
        );
    }

    #[test]
    fn code_lookup_database_failure_is_not_code_exhaustion() {
        let db = Connection::open_in_memory().unwrap();
        assert!(matches!(
            fresh_code(&db),
            Err(Failure(StatusCode::INTERNAL_SERVER_ERROR))
        ));
    }

    #[test]
    fn legacy_host_without_state_can_grant() {
        let dir = std::env::temp_dir().join(format!(
            "strokespan-center-unit-{}",
            uuid::Uuid::new_v4().simple()
        ));
        std::fs::create_dir(&dir).unwrap();
        let key = Authority::generate_pkcs8().unwrap();
        let center = Center::open(&dir.join("center.sqlite"), &key).unwrap();
        center.add_user("legacy01", "legacy-password").unwrap();
        let owner: String = center
            .db
            .lock()
            .unwrap()
            .query_row("SELECT id FROM users", [], |row| row.get(0))
            .unwrap();
        center
            .db
            .lock()
            .unwrap()
            .execute(
                "INSERT INTO hosts VALUES(?1,?2,?3,?4,?5,?6,?7)",
                params![
                    "legacy-host",
                    owner,
                    "Old PC",
                    "wss://192.168.1.5:45902/session",
                    "a".repeat(64),
                    None::<String>,
                    0
                ],
            )
            .unwrap();
        let grant = center
            .grant(&center.db.lock().unwrap(), &owner, "legacy-host")
            .unwrap();
        assert_eq!(grant.host_id, "legacy-host");
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod refresh_tests {
    use std::sync::Arc;

    use axum::http::HeaderMap;

    use super::*;

    struct Fixture {
        center: Arc<Center>,
        dir: std::path::PathBuf,
        owner: String,
    }

    impl Fixture {
        fn new() -> Self {
            let dir = std::env::temp_dir().join(format!(
                "strokespan-refresh-{}",
                uuid::Uuid::new_v4().simple()
            ));
            std::fs::create_dir(&dir).unwrap();
            let key = Authority::generate_pkcs8().unwrap();
            let center = Center::open(&dir.join("center.sqlite"), &key).unwrap();
            center.add_user("operator01", "original-password").unwrap();
            let owner = center
                .db
                .lock()
                .unwrap()
                .query_row("SELECT id FROM users", [], |row| row.get(0))
                .unwrap();
            Self { center, dir, owner }
        }

        fn issue(&self, now: u64) -> String {
            let token = random_token();
            let family = random_token();
            insert_refresh(
                &self.center.db.lock().unwrap(),
                &self.owner,
                &token,
                &family,
                now,
            )
            .unwrap();
            token
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    #[test]
    fn refresh_rotates_and_extends() {
        let fixture = Fixture::new();
        let now = 1_000_000;
        let token = fixture.issue(now);
        let first = fixture.center.refresh_at(&token, now).unwrap();
        assert_ne!(first.refresh_token, token);
        let expires: i64 = fixture
            .center
            .db
            .lock()
            .unwrap()
            .query_row(
                "SELECT expires FROM refresh WHERE hash=?1",
                [hash(&first.refresh_token)],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(expires, (now + 2_592_000) as i64);
        let replaced: Option<String> = fixture
            .center
            .db
            .lock()
            .unwrap()
            .query_row(
                "SELECT replaced_by FROM refresh WHERE hash=?1",
                [hash(&token)],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(replaced, Some(hash(&first.refresh_token)));
    }

    #[test]
    fn grace_returns_the_same_replacement() {
        let fixture = Fixture::new();
        let now = 1_000_000;
        let token = fixture.issue(now);
        let first = fixture.center.refresh_at(&token, now).unwrap();
        let again = fixture.center.refresh_at(&token, now + 30).unwrap();
        assert_eq!(first.refresh_token, again.refresh_token);
        assert_ne!(first.token, again.token);
    }

    #[test]
    fn grace_recovers_the_current_token_after_two_rotations() {
        let fixture = Fixture::new();
        let now = 1_000_000;
        let token = fixture.issue(now);
        let first = fixture.center.refresh_at(&token, now).unwrap();
        let second = fixture
            .center
            .refresh_at(&first.refresh_token, now + 1)
            .unwrap();
        let recovered = fixture.center.refresh_at(&token, now + 2).unwrap();
        assert_eq!(recovered.refresh_token, second.refresh_token);
        assert!(
            fixture
                .center
                .refresh_at(&recovered.refresh_token, now + 62)
                .is_ok()
        );
    }

    #[test]
    fn family_rotation_limit_does_not_block_grace_recovery() {
        let fixture = Fixture::new();
        let now = 1_000_000;
        let token = fixture.issue(now);
        let first = fixture.center.refresh_at(&token, now).unwrap();
        let second = fixture
            .center
            .refresh_at(&first.refresh_token, now + 1)
            .unwrap();
        assert!(matches!(
            fixture.center.refresh_at(&second.refresh_token, now + 2),
            Err(Failure(StatusCode::TOO_MANY_REQUESTS))
        ));
        let recovered = fixture.center.refresh_at(&token, now + 3).unwrap();
        assert_eq!(recovered.refresh_token, second.refresh_token);
        assert!(
            fixture
                .center
                .refresh_at(&second.refresh_token, now + 30)
                .is_ok()
        );
    }

    #[test]
    fn reuse_after_grace_revokes_the_family() {
        let fixture = Fixture::new();
        let now = 1_000_000;
        let token = fixture.issue(now);
        let first = fixture.center.refresh_at(&token, now).unwrap();
        assert!(fixture.center.refresh_at(&token, now + 61).is_err());
        assert!(
            fixture
                .center
                .refresh_at(&first.refresh_token, now + 61)
                .is_err()
        );
    }

    #[test]
    fn expired_refresh_is_rejected() {
        let fixture = Fixture::new();
        let now = 1_000_000;
        let token = fixture.issue(now);
        assert!(fixture.center.refresh_at(&token, now + 2_592_001).is_err());
    }

    #[test]
    fn rotation_issues_a_working_access_token() {
        let fixture = Fixture::new();
        let now = unix_time();
        let token = fixture.issue(now);
        let refreshed = fixture.center.refresh_at(&token, now).unwrap();
        let mut headers = HeaderMap::new();
        headers.insert(
            "Authorization",
            format!("Bearer {}", refreshed.token).parse().unwrap(),
        );
        assert_eq!(fixture.center.owner(&headers).unwrap(), fixture.owner);
    }

    #[test]
    fn password_change_revokes_refresh() {
        let fixture = Fixture::new();
        let now = 1_000_000;
        let token = fixture.issue(now);
        fixture
            .center
            .set_password("operator01", "replacement-password")
            .unwrap();
        assert!(fixture.center.refresh_at(&token, now).is_err());
    }

    #[test]
    fn legacy_password_reset_revokes_refresh_after_reopen() {
        let fixture = Fixture::new();
        let now = 1_000_000;
        let token = fixture.issue(now);
        let encoded = password_hash("replacement-password").unwrap();
        let key = Authority::generate_pkcs8().unwrap();
        {
            let mut db = Connection::open(fixture.dir.join("center.sqlite")).unwrap();
            let tx = db.transaction().unwrap();
            tx.execute(
                "UPDATE users SET hash=?1 WHERE email=?2",
                params![encoded, "operator01"],
            )
            .unwrap();
            tx.execute(
                "DELETE FROM logins WHERE owner=(SELECT id FROM users WHERE email=?1)",
                ["operator01"],
            )
            .unwrap();
            tx.commit().unwrap();
        }
        let reopened = Center::open(&fixture.dir.join("center.sqlite"), &key).unwrap();
        assert!(reopened.refresh_at(&token, now).is_err());
    }

    #[tokio::test]
    async fn revoked_refresh_never_leaves_plaintext_grace_tokens() {
        for action in ["logout", "password", "account"] {
            let fixture = Fixture::new();
            let now = unix_time();
            let token = fixture.issue(now);
            let rotated = fixture.center.refresh_at(&token, now).unwrap();
            match action {
                "logout" => {
                    let mut headers = HeaderMap::new();
                    headers.insert(
                        "Authorization",
                        format!("Bearer {}", rotated.token).parse().unwrap(),
                    );
                    let _ = logout(
                        State(Arc::clone(&fixture.center)),
                        headers,
                        Some(Json(LogoutRequest {
                            refresh_token: Some(rotated.refresh_token),
                        })),
                    )
                    .await
                    .unwrap();
                }
                "password" => fixture
                    .center
                    .set_password("operator01", "replacement-password")
                    .unwrap(),
                _ => fixture.center.remove_user("operator01").unwrap(),
            }
            let count: i64 = fixture
                .center
                .db
                .lock()
                .unwrap()
                .query_row("SELECT COUNT(*) FROM refresh_grace", [], |row| row.get(0))
                .unwrap();
            assert_eq!(count, 0, "{action} left plaintext tokens");
        }
    }

    #[test]
    fn rejected_refresh_commits_expiry_cleanup() {
        let fixture = Fixture::new();
        let now = 1_000_000;
        let token = fixture.issue(now);
        fixture.center.refresh_at(&token, now).unwrap();
        assert!(
            fixture
                .center
                .refresh_at("unknown", now + 2_592_001)
                .is_err()
        );
        let db = fixture.center.db.lock().unwrap();
        let refresh: i64 = db
            .query_row("SELECT COUNT(*) FROM refresh", [], |row| row.get(0))
            .unwrap();
        let grace: i64 = db
            .query_row("SELECT COUNT(*) FROM refresh_grace", [], |row| row.get(0))
            .unwrap();
        assert_eq!((refresh, grace), (0, 0));
    }

    #[tokio::test]
    async fn login_prunes_expired_grace_tokens() {
        let fixture = Fixture::new();
        let token = fixture.issue(1_000_000);
        fixture.center.refresh_at(&token, 1_000_000).unwrap();
        let _ = login(
            State(Arc::clone(&fixture.center)),
            Json(Credentials {
                email: "operator01".into(),
                password: "original-password".into(),
            }),
        )
        .await
        .unwrap();
        let count: i64 = fixture
            .center
            .db
            .lock()
            .unwrap()
            .query_row("SELECT COUNT(*) FROM refresh_grace", [], |row| row.get(0))
            .unwrap();
        assert_eq!(count, 0);
    }

    #[test]
    fn account_logs_expire_after_three_days_and_stay_bounded() {
        let center =
            Center::open(Path::new(":memory:"), &Authority::generate_pkcs8().unwrap()).unwrap();
        center
            .add_user("logs@example.com", "original-password")
            .unwrap();
        let owner = center.owner_for_email("logs@example.com").unwrap();
        let now = unix_time();
        {
            let db = center.connection().unwrap();
            db.execute(
                "INSERT INTO account_logs(owner,at,kind,method,route,status,detail)
                 VALUES(?1,?2,'auth_error','POST','auth.login',401,'old')",
                params![owner, now - LOG_RETENTION_SECS - 1],
            )
            .unwrap();
            db.execute(
                "INSERT INTO account_logs(owner,at,kind,method,route,status,detail)
                 VALUES(?1,?2,'timeout','GET','auth.me',408,'fresh')",
                params![owner, now - 3600],
            )
            .unwrap();
        }
        assert_eq!(center.prune_account_logs().unwrap(), 1);
        for _ in 0..LOG_LIMIT_PER_ACCOUNT + 25 {
            center.log_event(
                &owner,
                "request_error",
                "POST",
                "auth.login",
                StatusCode::BAD_REQUEST,
                "request rejected",
            );
        }
        let db = center.connection().unwrap();
        let count: i64 = db
            .query_row("SELECT COUNT(*) FROM account_logs", [], |r| r.get(0))
            .unwrap();
        assert_eq!(count as usize, LOG_LIMIT_PER_ACCOUNT);
        let (kind, detail): (String, String) = db
            .query_row(
                "SELECT kind,detail FROM account_logs ORDER BY id DESC LIMIT 1",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(
            (kind.as_str(), detail.as_str()),
            ("request_error", "request rejected")
        );
    }

    #[test]
    fn account_deletion_removes_refresh() {
        let fixture = Fixture::new();
        let now = 1_000_000;
        let token = fixture.issue(now);
        fixture.center.remove_user("operator01").unwrap();
        let count: i64 = fixture
            .center
            .db
            .lock()
            .unwrap()
            .query_row("SELECT COUNT(*) FROM refresh", [], |row| row.get(0))
            .unwrap();
        assert_eq!(count, 0);
        assert!(fixture.center.refresh_at(&token, now).is_err());
    }
}
