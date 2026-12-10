use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD as B64};
use ring::signature::{ED25519, Ed25519KeyPair, KeyPair, UnparsedPublicKey};
use serde::{Deserialize, Serialize};

pub struct Authority(Ed25519KeyPair);

#[derive(Deserialize, Serialize)]
struct Grant {
    host: String,
    fingerprint: String,
    nonce: String,
    issued: u64,
    connect_before: u64,
    session_until: u64,
}

impl Authority {
    pub fn generate() -> Result<Self> {
        Self::from_pkcs8(&Self::generate_pkcs8()?)
    }

    pub fn generate_pkcs8() -> Result<Vec<u8>> {
        Ed25519KeyPair::generate_pkcs8(&ring::rand::SystemRandom::new())
            .map(|key| key.as_ref().to_vec())
            .map_err(|_| anyhow::anyhow!("generate center signing key"))
    }

    pub fn from_pkcs8(bytes: &[u8]) -> Result<Self> {
        Ed25519KeyPair::from_pkcs8(bytes)
            .map(Self)
            .map_err(|_| anyhow::anyhow!("invalid center signing key"))
    }

    pub fn public_key(&self) -> String {
        B64.encode(self.0.public_key().as_ref())
    }

    pub fn issue(&self, host: &str, fingerprint: &str, now: u64) -> Result<String> {
        let body = serde_json::to_vec(&Grant {
            host: host.to_owned(),
            fingerprint: fingerprint.to_owned(),
            nonce: uuid::Uuid::new_v4().to_string(),
            issued: now,
            connect_before: now + 90,
            session_until: now + 3600,
        })?;
        Ok(format!(
            "s1.{}.{}",
            B64.encode(&body),
            B64.encode(self.0.sign(&body))
        ))
    }
}

pub struct DirectVerifier {
    key: Vec<u8>,
    host: String,
    fingerprint: String,
    consumed: Mutex<HashMap<String, u64>>,
}

impl DirectVerifier {
    pub fn new(key: &str, host: &str, fingerprint: &str) -> Result<Self> {
        let key = B64.decode(key).context("decode center public key")?;
        anyhow::ensure!(key.len() == 32, "invalid center public key length");
        Ok(Self {
            key,
            host: host.into(),
            fingerprint: fingerprint.into(),
            consumed: Mutex::default(),
        })
    }

    /// Returns the session deadline. Called only after reserving the client slot.
    pub fn consume(&self, ticket: &str, now: u64) -> Option<u64> {
        if ticket.len() > 2048 {
            return None;
        }
        let mut parts = ticket.split('.');
        if parts.next()? != "s1" {
            return None;
        }
        let body = B64.decode(parts.next()?).ok()?;
        let sig = B64.decode(parts.next()?).ok()?;
        if parts.next().is_some() {
            return None;
        }
        UnparsedPublicKey::new(&ED25519, &self.key)
            .verify(&body, &sig)
            .ok()?;
        let grant: Grant = serde_json::from_slice(&body).ok()?;
        if grant.host != self.host
            || grant.fingerprint != self.fingerprint
            || now < grant.issued
            || now >= grant.connect_before
            || grant.connect_before > grant.issued.checked_add(90)?
            || grant.session_until > grant.issued.checked_add(3600)?
            || grant.session_until <= now
        {
            return None;
        }
        let mut consumed = self.consumed.lock().ok()?;
        consumed.retain(|_, deadline| *deadline > now);
        if consumed.contains_key(&grant.nonce) || consumed.len() >= 4096 {
            return None;
        }
        consumed.insert(grant.nonce, grant.connect_before);
        Some(grant.session_until)
    }
}

pub fn unix_time() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}
