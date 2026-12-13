use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use base64::Engine;
use base64::engine::general_purpose::STANDARD as B64;
use serde::{Deserialize, Serialize};

const FILE: &str = "identity.bin";

/// Persisted host identity. Losing this means registering the PC again.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Identity {
    pub host_id: String,
    pub host_token: String,
    pub origin: String,
    pub center_key: String,
    pub fingerprint: String,
    pub cert_ip: String,
    #[serde(with = "b64_bytes")]
    pub cert_der: Vec<u8>,
    #[serde(with = "b64_bytes")]
    pub key_der: Vec<u8>,
}

impl Identity {
    pub fn load(dir: &Path) -> Result<Option<Self>> {
        let path = dir.join(FILE);
        let sealed = match fs::read(&path) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => {
                return Err(error).with_context(|| format!("read {}", path.display()));
            }
        };
        let plain = unseal(&sealed)
            .with_context(|| format!("cannot decrypt identity file: {}", path.display()))?;
        let identity: Self = serde_json::from_slice(&plain)
            .with_context(|| format!("identity file is corrupt: {}", path.display()))?;
        #[cfg(target_os = "macos")]
        if sealed.starts_with(b"{") {
            identity.save(dir)?;
        }
        Ok(Some(identity))
    }

    pub fn save(&self, dir: &Path) -> Result<()> {
        fs::create_dir_all(dir).with_context(|| format!("create {}", dir.display()))?;
        let plain = serde_json::to_vec(self)?;
        write_atomic(&dir.join(FILE), &seal(&plain)?)
    }

    pub fn delete(dir: &Path) -> Result<()> {
        match fs::remove_file(dir.join(FILE)) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(error).with_context(|| format!("delete {}", dir.display())),
        }
    }
}

pub fn default_dir() -> Result<PathBuf> {
    #[cfg(windows)]
    {
        let base = std::env::var_os("LOCALAPPDATA").context("LOCALAPPDATA is not set")?;
        Ok(PathBuf::from(base).join("StrokeSpan"))
    }
    #[cfg(not(windows))]
    {
        let base = match std::env::var_os("XDG_DATA_HOME") {
            Some(dir) => PathBuf::from(dir),
            None => PathBuf::from(std::env::var_os("HOME").context("HOME is not set")?)
                .join(".local/share"),
        };
        Ok(base.join("strokespan"))
    }
}

pub(crate) fn write_atomic(path: &Path, bytes: &[u8]) -> Result<()> {
    let base = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or(FILE);
    let temp = path.with_file_name(format!(".{}.{}.tmp", base, uuid::Uuid::new_v4().simple()));
    {
        let mut options = fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options
            .open(&temp)
            .with_context(|| format!("create {}", temp.display()))?;
        use std::io::Write;
        file.write_all(bytes)?;
        file.sync_all()?;
    }
    fs::rename(&temp, path).with_context(|| {
        let _ = fs::remove_file(&temp);
        format!("replace {}", path.display())
    })
}

#[cfg(windows)]
pub(crate) fn seal(plain: &[u8]) -> Result<Vec<u8>> {
    use windows_sys::Win32::Foundation::LocalFree;
    use windows_sys::Win32::Security::Cryptography::{
        CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData,
    };

    let input = CRYPT_INTEGER_BLOB {
        cbData: plain.len() as u32,
        pbData: plain.as_ptr().cast_mut(),
    };
    let mut output = CRYPT_INTEGER_BLOB {
        cbData: 0,
        pbData: std::ptr::null_mut(),
    };
    // SAFETY: input points to `plain` for the duration of the call; output is
    // a LocalAlloc block released below.
    let ok = unsafe {
        CryptProtectData(
            &input,
            std::ptr::null(),
            std::ptr::null(),
            std::ptr::null(),
            std::ptr::null(),
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut output,
        )
    };
    if ok == 0 {
        return Err(io::Error::last_os_error()).context("CryptProtectData");
    }
    let sealed =
        unsafe { std::slice::from_raw_parts(output.pbData, output.cbData as usize) }.to_vec();
    unsafe { LocalFree(output.pbData.cast()) };
    Ok(sealed)
}

#[cfg(windows)]
pub(crate) fn unseal(cipher: &[u8]) -> Result<Vec<u8>> {
    use windows_sys::Win32::Foundation::LocalFree;
    use windows_sys::Win32::Security::Cryptography::{
        CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptUnprotectData,
    };

    let input = CRYPT_INTEGER_BLOB {
        cbData: cipher.len() as u32,
        pbData: cipher.as_ptr().cast_mut(),
    };
    let mut output = CRYPT_INTEGER_BLOB {
        cbData: 0,
        pbData: std::ptr::null_mut(),
    };
    // SAFETY: input points to `cipher` for the duration of the call; output
    // and the description string are LocalAlloc blocks released below.
    let ok = unsafe {
        CryptUnprotectData(
            &input,
            std::ptr::null_mut(),
            std::ptr::null(),
            std::ptr::null(),
            std::ptr::null(),
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut output,
        )
    };
    if ok == 0 {
        return Err(io::Error::last_os_error()).context("CryptUnprotectData");
    }
    let plain =
        unsafe { std::slice::from_raw_parts(output.pbData, output.cbData as usize) }.to_vec();
    unsafe { LocalFree(output.pbData.cast()) };
    Ok(plain)
}

#[cfg(not(any(windows, target_os = "macos")))]
pub(crate) fn seal(plain: &[u8]) -> Result<Vec<u8>> {
    Ok(plain.to_vec())
}

#[cfg(not(any(windows, target_os = "macos")))]
pub(crate) fn unseal(cipher: &[u8]) -> Result<Vec<u8>> {
    Ok(cipher.to_vec())
}

#[cfg(target_os = "macos")]
fn storage_key(create: bool) -> Result<[u8; 32]> {
    use ring::rand::{SecureRandom, SystemRandom};
    use security_framework::os::macos::{keychain::SecKeychain, passwords::find_generic_password};
    const SERVICE: &str = "online.pyochang.strokespan";
    const ACCOUNT: &str = "storage-key-v1";
    let read = || find_generic_password(None, SERVICE, ACCOUNT);
    let (data, _) = match read() {
        Ok(found) => found,
        Err(error) if create && error.code() == -25300 => {
            let mut key = [0; 32];
            SystemRandom::new()
                .fill(&mut key)
                .map_err(|_| anyhow::anyhow!("generate storage key"))?;
            // Add, never replace: another launch may have won the race.
            if let Err(error) = SecKeychain::default()?.add_generic_password(SERVICE, ACCOUNT, &key)
                && error.code() != -25299
            {
                return Err(error.into());
            }
            read()?
        }
        Err(error) => return Err(error.into()),
    };
    data.as_ref()
        .try_into()
        .context("invalid StrokeSpan Keychain key length")
}

#[cfg(target_os = "macos")]
pub(crate) fn seal(plain: &[u8]) -> Result<Vec<u8>> {
    protected::encrypt(&storage_key(true)?, plain)
}

#[cfg(target_os = "macos")]
pub(crate) fn unseal(cipher: &[u8]) -> Result<Vec<u8>> {
    if cipher.starts_with(b"{") {
        return Ok(cipher.to_vec());
    }
    protected::decrypt(&storage_key(false)?, cipher)
}

#[cfg(any(test, target_os = "macos"))]
mod protected {
    use anyhow::{Result, anyhow, ensure};
    use ring::{
        aead::{AES_256_GCM, Aad, LessSafeKey, Nonce, UnboundKey},
        rand::{SecureRandom, SystemRandom},
    };
    const HEADER: &[u8] = b"SSK1";
    fn key(bytes: &[u8; 32]) -> Result<LessSafeKey> {
        Ok(LessSafeKey::new(
            UnboundKey::new(&AES_256_GCM, bytes).map_err(|_| anyhow!("invalid storage key"))?,
        ))
    }
    pub(super) fn encrypt(bytes: &[u8; 32], plain: &[u8]) -> Result<Vec<u8>> {
        let mut iv = [0; 12];
        SystemRandom::new()
            .fill(&mut iv)
            .map_err(|_| anyhow!("generate storage nonce"))?;
        let mut body = plain.to_vec();
        key(bytes)?
            .seal_in_place_append_tag(
                Nonce::assume_unique_for_key(iv),
                Aad::from(HEADER),
                &mut body,
            )
            .map_err(|_| anyhow!("encrypt identity"))?;
        Ok([HEADER, &iv, &body].concat())
    }
    pub(super) fn decrypt(bytes: &[u8; 32], cipher: &[u8]) -> Result<Vec<u8>> {
        ensure!(
            cipher.starts_with(HEADER) && cipher.len() >= 32,
            "invalid encrypted file"
        );
        let mut body = cipher[16..].to_vec();
        let nonce = Nonce::assume_unique_for_key(cipher[4..16].try_into()?);
        Ok(key(bytes)?
            .open_in_place(nonce, Aad::from(HEADER), &mut body)
            .map_err(|_| anyhow!("identity authentication failed"))?
            .to_vec())
    }
}

mod b64_bytes {
    use super::*;

    pub fn serialize<S: serde::Serializer>(value: &[u8], serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&B64.encode(value))
    }

    pub fn deserialize<'de, D: serde::Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Vec<u8>, D::Error> {
        let text = String::deserialize(deserializer)?;
        B64.decode(text).map_err(serde::de::Error::custom)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct TempDir(PathBuf);

    impl TempDir {
        fn new() -> Self {
            let path = std::env::temp_dir().join(format!(
                "strokespan-identity-{}",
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

    fn sample() -> Identity {
        Identity {
            host_id: "host-1".into(),
            host_token: "token-1".into(),
            origin: "https://center.example".into(),
            center_key: "key".into(),
            fingerprint: "ab".repeat(32),
            cert_ip: "127.0.0.1".into(),
            cert_der: vec![1, 2, 3],
            key_der: vec![4, 5, 6],
        }
    }

    #[test]
    fn save_then_load_roundtrip() {
        let dir = TempDir::new();
        let identity = sample();
        identity.save(&dir.0).unwrap();
        assert_eq!(Identity::load(&dir.0).unwrap(), Some(identity));
    }

    #[test]
    fn missing_file_is_none() {
        let dir = TempDir::new();
        assert_eq!(Identity::load(&dir.0).unwrap(), None);
    }

    #[test]
    fn corrupt_file_is_error_and_survives() {
        let dir = TempDir::new();
        let path = dir.0.join(FILE);
        fs::write(&path, b"{").unwrap();
        assert!(Identity::load(&dir.0).is_err());
        assert!(path.exists());
    }

    #[cfg(windows)]
    #[test]
    fn dpapi_roundtrip() {
        let plain = b"identity payload";
        assert_eq!(unseal(&seal(plain).unwrap()).unwrap(), plain);
    }

    #[test]
    fn save_replaces_previous_contents() {
        let dir = TempDir::new();
        let mut identity = sample();
        identity.save(&dir.0).unwrap();
        identity.host_token = "token-2".into();
        identity.save(&dir.0).unwrap();
        assert_eq!(
            Identity::load(&dir.0).unwrap().unwrap().host_token,
            "token-2"
        );
    }
}

#[cfg(test)]
#[test]
fn protected_file_rejects_tampering_and_wrong_keys() {
    let key = [42; 32];
    let mut sealed = protected::encrypt(&key, b"test only").unwrap();
    assert_eq!(protected::decrypt(&key, &sealed).unwrap(), b"test only");
    assert!(protected::decrypt(&[41; 32], &sealed).is_err());
    sealed[12] ^= 1;
    assert!(protected::decrypt(&key, &sealed).is_err());
    assert!(protected::decrypt(&key, &sealed[..8]).is_err());
}
