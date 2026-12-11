use pencil_display::identity::Identity;
use pencil_display::session::{create_identity_tls, prepare_host_tls};

struct Directory(std::path::PathBuf);

impl Directory {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!("strokespan-host-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&path).unwrap();
        Self(path)
    }
}

impl Drop for Directory {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn save_identity(dir: &std::path::Path) -> Identity {
    let tls = create_identity_tls("127.0.0.1").unwrap();
    let identity = Identity {
        host_id: "host-id".into(),
        host_token: "host-token".into(),
        origin: "https://center.example".into(),
        center_key: "center-key".into(),
        fingerprint: tls.fingerprint,
        cert_ip: tls.cert_ip,
        cert_der: tls.cert_der,
        key_der: tls.key_der,
    };
    identity.save(dir).unwrap();
    identity
}

#[test]
fn changed_ip_identity_is_stable_on_the_next_restart() {
    let dir = Directory::new();
    let first = save_identity(&dir.0);
    let (identity, moved) = prepare_host_tls(Some(&first.origin), &dir.0, "127.0.0.2").unwrap();
    let (_, restarted) = prepare_host_tls(Some(&first.origin), &dir.0, "127.0.0.2").unwrap();
    assert_ne!(moved.fingerprint, first.fingerprint);
    assert_eq!(restarted.cert_der, moved.cert_der);
    assert_eq!(restarted.fingerprint, moved.fingerprint);
    assert_eq!(identity.as_ref().unwrap().host_id, first.host_id);
    assert_eq!(identity.as_ref().unwrap().host_token, first.host_token);
    assert_eq!(restarted.key_der, first.key_der);
    let persisted = Identity::load(&dir.0).unwrap().unwrap();
    assert_eq!(persisted.cert_ip, "127.0.0.2");
    assert_eq!(persisted.fingerprint, moved.fingerprint);
}

#[test]
fn manual_mode_ignores_a_corrupt_center_identity() {
    let dir = Directory::new();
    std::fs::write(dir.0.join("identity.bin"), b"broken").unwrap();
    let (identity, tls) = prepare_host_tls(None, &dir.0, "127.0.0.1").unwrap();
    assert!(identity.is_none());
    assert!(!tls.fingerprint.is_empty());
    assert_eq!(
        std::fs::read(dir.0.join("identity.bin")).unwrap(),
        b"broken"
    );
}

#[test]
fn origin_mismatch_preserves_the_saved_identity() {
    let dir = Directory::new();
    let first = save_identity(&dir.0);
    assert!(prepare_host_tls(Some("https://other.example"), &dir.0, "127.0.0.2").is_err());
    assert_eq!(Identity::load(&dir.0).unwrap(), Some(first));
}
