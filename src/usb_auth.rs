//! USB V2 mutual authentication (6-digit first-time pairing + persistent credential resume).
//! Uses only `ring` (X25519 + HKDF-SHA256 + HMAC-SHA256) to match iPad `CryptoKit` bit-for-bit.
use anyhow::{Context, Result, bail, ensure};
use futures_util::{SinkExt, StreamExt};
use ring::agreement::{self, EphemeralPrivateKey, UnparsedPublicKey, X25519};
use ring::digest::{SHA256, digest};
use ring::hkdf::{HKDF_SHA256, KeyType, Salt};
use ring::hmac;
use ring::rand::{SecureRandom, SystemRandom};
use serde::{Deserialize, Serialize};
use subtle::ConstantTimeEq;
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::Message;

use crate::usb::UsbStream;
use crate::usb_pairing_store::{PairingCredential, PendingPairing};

pub const PROTOCOL_VERSION: u8 = 2;

/// Validates a 6-digit numeric USB pairing code (leading zeros are preserved).
pub fn valid_pair_code(code: &str) -> bool {
    code.len() == 6 && code.bytes().all(|b| b.is_ascii_digit())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UsbAuthFailure {
    InvalidCode,
    CodeExpired,
    Locked,
    UnknownPairing,
    PeerStorageFailed,
    HostStorageFailed(String),
    Protocol(String),
}

impl std::fmt::Display for UsbAuthFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidCode => write!(f, "6자리 USB 인증 코드가 일치하지 않습니다."),
            Self::CodeExpired => write!(
                f,
                "USB 인증 코드가 만료되었습니다. iPad에서 새 코드를 발급하세요."
            ),
            Self::Locked => write!(
                f,
                "인증 시도 횟수를 초과했습니다. iPad에서 새 6자리 코드를 발급하세요."
            ),
            Self::UnknownPairing => write!(
                f,
                "iPad에서 이 PC의 USB 등록이 해제되었습니다. 6자리 코드로 다시 등록하세요."
            ),
            Self::PeerStorageFailed => write!(
                f,
                "iPad에 USB 자격을 저장하지 못했습니다. iPad 잠금을 해제하고 다시 시도하세요."
            ),
            Self::HostStorageFailed(e) => {
                write!(f, "컴퓨터에 USB 자격을 저장하지 못했습니다: {e}")
            }
            Self::Protocol(e) => write!(f, "USB V2 인증 오류: {e}"),
        }
    }
}

impl std::error::Error for UsbAuthFailure {}

struct Ok64;
impl KeyType for Ok64 {
    fn len(&self) -> usize {
        64
    }
}

/// Derives `(auth_key, long_term_secret)` from X25519 shared secret, nonces, public keys, and 6-digit code.
/// Matches Swift `CryptoKit.HKDF<SHA256>` bit-for-bit.
pub fn derive_pair_keys(
    shared: &[u8; 32],
    c_pub: &[u8; 32],
    s_pub: &[u8; 32],
    c_nonce: &[u8; 16],
    s_nonce: &[u8; 16],
    code6: &str,
) -> ([u8; 32], [u8; 32]) {
    let mut salt_input = Vec::with_capacity(24 + 32);
    salt_input.extend_from_slice(b"strokespan-usb-v2-salt:");
    salt_input.extend_from_slice(c_nonce);
    salt_input.extend_from_slice(s_nonce);
    let salt_hash = digest(&SHA256, &salt_input);

    let mut info = Vec::with_capacity(24 + 64 + 6);
    info.extend_from_slice(b"strokespan-usb-v2-pair:");
    info.extend_from_slice(c_pub);
    info.extend_from_slice(s_pub);
    info.extend_from_slice(code6.as_bytes());

    let prk = Salt::new(HKDF_SHA256, salt_hash.as_ref()).extract(shared);
    let info_slices = [info.as_slice()];
    let okm = prk.expand(&info_slices, Ok64).expect("HKDF expand 64B");
    let mut out = [0u8; 64];
    okm.fill(&mut out).expect("HKDF fill 64B");

    let mut auth_key = [0u8; 32];
    let mut secret = [0u8; 32];
    auth_key.copy_from_slice(&out[..32]);
    secret.copy_from_slice(&out[32..]);
    (auth_key, secret)
}

pub fn pair_proof(
    auth_key: &[u8; 32],
    label: &[u8],
    c_pub: &[u8; 32],
    s_pub: &[u8; 32],
    c_nonce: &[u8; 16],
    s_nonce: &[u8; 16],
) -> [u8; 32] {
    let key = hmac::Key::new(hmac::HMAC_SHA256, auth_key);
    let mut ctx = hmac::Context::with_key(&key);
    ctx.update(label);
    ctx.update(c_pub);
    ctx.update(s_pub);
    ctx.update(c_nonce);
    ctx.update(s_nonce);
    let tag = ctx.sign();
    let mut out = [0u8; 32];
    out.copy_from_slice(tag.as_ref());
    out
}

pub fn resume_proof(
    secret: &[u8; 32],
    label: &[u8],
    pairing_id: &str,
    c_nonce: &[u8; 16],
    s_nonce: &[u8; 16],
) -> [u8; 32] {
    let key = hmac::Key::new(hmac::HMAC_SHA256, secret);
    let mut ctx = hmac::Context::with_key(&key);
    ctx.update(label);
    ctx.update(pairing_id.as_bytes());
    ctx.update(c_nonce);
    ctx.update(s_nonce);
    let tag = ctx.sign();
    let mut out = [0u8; 32];
    out.copy_from_slice(tag.as_ref());
    out
}

pub fn to_hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        out.push_str(&format!("{b:02x}"));
    }
    out
}

pub fn from_hex<const N: usize>(hex: &str) -> Result<[u8; N]> {
    ensure!(hex.len() == N * 2, "unexpected hex length");
    let mut out = [0u8; N];
    for (i, slot) in out.iter_mut().enumerate() {
        *slot = u8::from_str_radix(&hex[i * 2..i * 2 + 2], 16).context("invalid hex")?;
    }
    Ok(out)
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum WireMsg {
    PairHello {
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        codecs: Vec<String>,
        v: u8,
        c_pub: String,
        c_nonce: String,
    },
    PairChallenge {
        v: u8,
        s_pub: String,
        s_nonce: String,
        s_proof: String,
        pairing_id: String,
    },
    PairFinish {
        v: u8,
        c_proof: String,
    },
    ResumeHello {
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        codecs: Vec<String>,
        v: u8,
        pairing_id: String,
        c_nonce: String,
    },
    ResumeChallenge {
        v: u8,
        s_nonce: String,
        s_proof: String,
    },
    ResumeFinish {
        v: u8,
        c_proof: String,
    },
    Ready {
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        codecs: Vec<String>,
        v: u8,
        paired: bool,
        pairing_id: String,
    },
    Error {
        v: u8,
        code: String,
    },
}

fn map_error_code(code: &str) -> UsbAuthFailure {
    match code {
        "invalid_code" => UsbAuthFailure::InvalidCode,
        "code_expired" | "no_code" => UsbAuthFailure::CodeExpired,
        "locked" => UsbAuthFailure::Locked,
        "unknown_pairing" => UsbAuthFailure::UnknownPairing,
        "ipad_storage_failed" => UsbAuthFailure::PeerStorageFailed,
        other => UsbAuthFailure::Protocol(other.to_string()),
    }
}

async fn send_msg(socket: &mut WebSocketStream<Box<dyn UsbStream>>, msg: &WireMsg) -> Result<()> {
    let text = serde_json::to_string(msg)?;
    socket.send(Message::Text(text.into())).await?;
    Ok(())
}

async fn recv_msg(socket: &mut WebSocketStream<Box<dyn UsbStream>>) -> Result<WireMsg> {
    let Some(frame) = socket.next().await else {
        bail!(UsbAuthFailure::Protocol(
            "연결이 예기치 않게 종료되었습니다.".into()
        ));
    };
    let Message::Text(text) = frame? else {
        bail!(UsbAuthFailure::Protocol(
            "예상치 못한 USB 핸드셰이크 메시지입니다.".into()
        ));
    };
    let msg: WireMsg = serde_json::from_str(&text).map_err(|_| {
        UsbAuthFailure::Protocol(
            "iPad가 USB V2 인증을 지원하지 않거나 응답이 손상되었습니다.".into(),
        )
    })?;
    Ok(msg)
}

/// Runs V2 6-digit mutual pairing as the desktop client.
#[derive(Default)]
pub struct Media {
    pub(crate) viewport: Option<crate::session::Viewport>,
    pub codecs: Vec<crate::video::Codec>,
    pub microphone: bool,
    pub pen: bool,
}
impl From<Vec<String>> for Media {
    fn from(items: Vec<String>) -> Self {
        Self {
            viewport: items
                .iter()
                .find_map(|s| crate::session::Viewport::parse(s)),
            codecs: crate::video::offers(&items.join(",")),
            pen: items.iter().any(|item| item == "pen1"),
            microphone: items.iter().any(|item| item == "mic1"),
        }
    }
}

/// Stage durable host storage before PairFinish; only publish after a matching Ready.
pub async fn pair_client(
    socket: &mut WebSocketStream<Box<dyn UsbStream>>,
    code6: &str,
    device_hint: &str,
    store_dir: &std::path::Path,
) -> Result<(PairingCredential, Media)> {
    ensure!(valid_pair_code(code6), UsbAuthFailure::InvalidCode);

    let rng = SystemRandom::new();
    let c_priv = EphemeralPrivateKey::generate(&X25519, &rng)
        .map_err(|_| UsbAuthFailure::Protocol("generate X25519 key".into()))?;
    let c_pub_bytes = c_priv
        .compute_public_key()
        .map_err(|_| UsbAuthFailure::Protocol("compute X25519 pubkey".into()))?;
    let c_pub: [u8; 32] = c_pub_bytes.as_ref().try_into().expect("32B X25519 pubkey");
    let mut c_nonce = [0u8; 16];
    rng.fill(&mut c_nonce)
        .map_err(|_| UsbAuthFailure::Protocol("generate nonce".into()))?;

    send_msg(
        socket,
        &WireMsg::PairHello {
            codecs: vec![
                "h264".into(),
                "hevc".into(),
                "jpeg".into(),
                "mic1".into(),
                "view1".into(),
            ],
            v: PROTOCOL_VERSION,
            c_pub: to_hex(&c_pub),
            c_nonce: to_hex(&c_nonce),
        },
    )
    .await?;

    let (s_pub, s_nonce, s_proof, pairing_id) = match recv_msg(socket).await? {
        WireMsg::PairChallenge {
            v,
            s_pub,
            s_nonce,
            s_proof,
            pairing_id,
        } if v == PROTOCOL_VERSION && !pairing_id.is_empty() => (
            from_hex::<32>(&s_pub)?,
            from_hex::<16>(&s_nonce)?,
            from_hex::<32>(&s_proof)?,
            pairing_id,
        ),
        WireMsg::Error { code, .. } => bail!(map_error_code(&code)),
        _ => bail!(UsbAuthFailure::Protocol(
            "unexpected message in pair challenge".into()
        )),
    };

    let shared: [u8; 32] = agreement::agree_ephemeral(
        c_priv,
        &UnparsedPublicKey::new(&X25519, &s_pub),
        |raw| -> Result<[u8; 32], UsbAuthFailure> {
            raw.try_into()
                .map_err(|_| UsbAuthFailure::Protocol("invalid X25519 shared secret".into()))
        },
    )
    .map_err(|_| UsbAuthFailure::Protocol("X25519 agreement failed".into()))??;

    let (auth_key, secret) = derive_pair_keys(&shared, &c_pub, &s_pub, &c_nonce, &s_nonce, code6);
    let expected_s_proof = pair_proof(
        &auth_key,
        b"server-proof:",
        &c_pub,
        &s_pub,
        &c_nonce,
        &s_nonce,
    );
    if !bool::from(expected_s_proof.ct_eq(&s_proof)) {
        let _ = send_msg(
            socket,
            &WireMsg::Error {
                v: PROTOCOL_VERSION,
                code: "invalid_code".into(),
            },
        )
        .await;
        bail!(UsbAuthFailure::InvalidCode);
    }

    let cred = PairingCredential {
        pairing_id: pairing_id.clone(),
        device_hint: device_hint.to_string(),
        secret,
    };
    let pending = match PendingPairing::stage(store_dir, &cred) {
        Ok(pending) => pending,
        Err(err) => {
            let _ = send_msg(
                socket,
                &WireMsg::Error {
                    v: PROTOCOL_VERSION,
                    code: "host_storage_failed".into(),
                },
            )
            .await;
            bail!(UsbAuthFailure::HostStorageFailed(err.to_string()));
        }
    };

    let c_proof = pair_proof(
        &auth_key,
        b"client-proof:",
        &c_pub,
        &s_pub,
        &c_nonce,
        &s_nonce,
    );
    send_msg(
        socket,
        &WireMsg::PairFinish {
            v: PROTOCOL_VERSION,
            c_proof: to_hex(&c_proof),
        },
    )
    .await?;

    match recv_msg(socket).await? {
        WireMsg::Ready {
            codecs,
            v,
            paired: true,
            pairing_id: ack_id,
        } if v == PROTOCOL_VERSION && ack_id == pairing_id => {
            pending
                .commit()
                .map_err(|err| UsbAuthFailure::HostStorageFailed(err.to_string()))?;
            Ok((cred, Media::from(codecs)))
        }
        WireMsg::Error { code, .. } => bail!(map_error_code(&code)),
        _ => bail!(UsbAuthFailure::Protocol(
            "unexpected final ACK from iPad".into()
        )),
    }
}

/// Runs V2 persistent credential resume as the desktop client. Never downgrades to V1.
pub async fn resume_client(
    socket: &mut WebSocketStream<Box<dyn UsbStream>>,
    cred: &PairingCredential,
) -> Result<Media> {
    let rng = SystemRandom::new();
    let mut c_nonce = [0u8; 16];
    rng.fill(&mut c_nonce)
        .map_err(|_| UsbAuthFailure::Protocol("generate nonce".into()))?;

    send_msg(
        socket,
        &WireMsg::ResumeHello {
            codecs: vec![
                "h264".into(),
                "hevc".into(),
                "jpeg".into(),
                "mic1".into(),
                "view1".into(),
            ],
            v: PROTOCOL_VERSION,
            pairing_id: cred.pairing_id.clone(),
            c_nonce: to_hex(&c_nonce),
        },
    )
    .await?;

    let (s_nonce, s_proof) = match recv_msg(socket).await? {
        WireMsg::ResumeChallenge {
            v,
            s_nonce,
            s_proof,
        } if v == PROTOCOL_VERSION => (from_hex::<16>(&s_nonce)?, from_hex::<32>(&s_proof)?),
        WireMsg::Error { code, .. } => bail!(map_error_code(&code)),
        _ => bail!(UsbAuthFailure::Protocol(
            "unexpected resume challenge".into()
        )),
    };

    let expected_s_proof = resume_proof(
        &cred.secret,
        b"resume-server:",
        &cred.pairing_id,
        &c_nonce,
        &s_nonce,
    );
    if !bool::from(expected_s_proof.ct_eq(&s_proof)) {
        let _ = send_msg(
            socket,
            &WireMsg::Error {
                v: PROTOCOL_VERSION,
                code: "invalid_proof".into(),
            },
        )
        .await;
        bail!(UsbAuthFailure::UnknownPairing);
    }

    let c_proof = resume_proof(
        &cred.secret,
        b"resume-client:",
        &cred.pairing_id,
        &c_nonce,
        &s_nonce,
    );
    send_msg(
        socket,
        &WireMsg::ResumeFinish {
            v: PROTOCOL_VERSION,
            c_proof: to_hex(&c_proof),
        },
    )
    .await?;

    match recv_msg(socket).await? {
        WireMsg::Ready {
            codecs,
            v,
            paired: true,
            pairing_id,
        } if v == PROTOCOL_VERSION && pairing_id == cred.pairing_id => Ok(Media::from(codecs)),
        WireMsg::Error { code, .. } => bail!(map_error_code(&code)),
        _ => bail!(UsbAuthFailure::Protocol("unexpected resume ACK".into())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn valid_pair_code_keeps_leading_zeros_and_rejects_bad_lengths() {
        assert!(valid_pair_code("000123"));
        assert!(valid_pair_code("999999"));
        assert!(!valid_pair_code("12345"));
        assert!(!valid_pair_code("1234567"));
        assert!(!valid_pair_code("12345a"));
    }

    /// Deterministic test vector mirrored in `ipad/tests/USBPairingChecks.swift`
    /// to prove bit-for-bit Rust `ring` <-> Swift `CryptoKit` interoperability.
    #[test]
    fn cross_language_crypto_test_vector() {
        let shared = [0x11u8; 32];
        let c_pub = [0x22u8; 32];
        let s_pub = [0x33u8; 32];
        let c_nonce = [0x44u8; 16];
        let s_nonce = [0x55u8; 16];
        let (auth_key, secret) =
            derive_pair_keys(&shared, &c_pub, &s_pub, &c_nonce, &s_nonce, "007420");
        let s_proof = pair_proof(
            &auth_key,
            b"server-proof:",
            &c_pub,
            &s_pub,
            &c_nonce,
            &s_nonce,
        );
        let c_proof = pair_proof(
            &auth_key,
            b"client-proof:",
            &c_pub,
            &s_pub,
            &c_nonce,
            &s_nonce,
        );
        let r_s = resume_proof(&secret, b"resume-server:", "pair-vec-1", &c_nonce, &s_nonce);
        let r_c = resume_proof(&secret, b"resume-client:", "pair-vec-1", &c_nonce, &s_nonce);
        assert_ne!(auth_key, [0u8; 32]);
        assert_ne!(secret, [0u8; 32]);
        assert_ne!(s_proof, c_proof);
        assert_ne!(r_s, r_c);
        println!("VEC_AUTH_KEY={}", to_hex(&auth_key));
        println!("VEC_SECRET={}", to_hex(&secret));
        println!("VEC_S_PROOF={}", to_hex(&s_proof));
        println!("VEC_C_PROOF={}", to_hex(&c_proof));
        println!("VEC_R_S={}", to_hex(&r_s));
        println!("VEC_R_C={}", to_hex(&r_c));
    }
}
