use std::fs;
use std::path::PathBuf;

use pencil_display::identity;
use pencil_display::profile::{
    DEFAULT_CENTER_ORIGIN, DEFAULT_LISTEN_PORT, HostPhase, Profile, normalize_origin,
    validate_listen_ip,
};

struct TempDir(PathBuf);

impl TempDir {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!(
            "strokespan-profile-{}",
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

#[test]
fn default_profile_is_valid_and_uses_expected_defaults() {
    let profile = Profile::default();
    profile.validate().unwrap();
    assert_eq!(profile.center_origin, DEFAULT_CENTER_ORIGIN);
    assert_eq!(profile.listen_port, DEFAULT_LISTEN_PORT);
    assert_eq!(profile.fps, 60);
    assert_eq!(profile.max_dim, 1600);
    assert_eq!(profile.jpeg_quality, 75);
    assert!(profile.minimize_to_tray);
    assert_eq!(HostPhase::Stopped, HostPhase::Stopped);
}

#[test]
fn missing_profile_returns_none() {
    let dir = TempDir::new();
    assert_eq!(Profile::load(&dir.0).unwrap(), None);
}

#[test]
fn profile_json_roundtrip_and_contains_no_secrets() {
    let dir = TempDir::new();
    let profile = Profile {
        center_origin: "HTTPS://StrokeSpan.Pyochang.Online/".into(),
        account: "pyoing4597".into(),
        device_name: "Work PC".into(),
        listen_ip: Some("192.168.1.18".into()),
        listen_port: 45902,
        monitor_index: 1,
        fps: 45,
        max_dim: 1600,
        jpeg_quality: 80,
        minimize_to_tray: false,
        audio_mirror: true,
        mic_input_enabled: true,
        mic_output_device: Some("CABLE Input (VB-Audio Virtual Cable)".into()),
        quality_preset: pencil_display::profile::QualityPreset::Balanced,
    };
    profile.save(&dir.0).unwrap();

    let raw = fs::read_to_string(dir.0.join("profile.json")).unwrap();
    for forbidden in ["password", "token", "secret", "key_der", "refresh"] {
        assert!(
            !raw.to_ascii_lowercase().contains(forbidden),
            "profile.json must never contain secret field {forbidden}: {raw}"
        );
    }

    let loaded = Profile::load(&dir.0).unwrap().expect("saved profile");
    assert_eq!(loaded.center_origin, "https://strokespan.pyochang.online");
    assert_eq!(loaded.account, "pyoing4597");
    assert_eq!(loaded.device_name, "Work PC");
    assert_eq!(loaded.listen_ip.as_deref(), Some("192.168.1.18"));
    assert_eq!(loaded.monitor_index, 1);
    assert_eq!(loaded.fps, 45);
    assert_eq!(loaded.max_dim, 1600);
    assert_eq!(loaded.jpeg_quality, 80);
    assert!(!loaded.minimize_to_tray);
    assert!(loaded.mic_input_enabled);
    assert_eq!(
        loaded.mic_output_device.as_deref(),
        Some("CABLE Input (VB-Audio Virtual Cable)")
    );
}

#[test]
fn legacy_profile_without_mic_fields_loads_with_defaults() {
    let dir = TempDir::new();
    let legacy = r#"{
        "center_origin": "https://strokespan.pyochang.online",
        "account": "user@example.com",
        "device_name": "Old PC",
        "listen_port": 45902,
        "monitor_index": 0,
        "fps": 60,
        "max_dim": 1600,
        "jpeg_quality": 78,
        "minimize_to_tray": true,
        "audio_mirror": true
    }"#;
    fs::write(dir.0.join("profile.json"), legacy).unwrap();
    let loaded = Profile::load(&dir.0).unwrap().expect("legacy profile");
    assert!(loaded.mic_input_enabled);
    assert_eq!(loaded.mic_output_device, None);
}

#[test]
fn corrupt_profile_returns_error_and_preserves_original_file() {
    let dir = TempDir::new();
    let path = dir.0.join("profile.json");
    let original = b"{not valid json";
    fs::write(&path, original).unwrap();
    assert!(Profile::load(&dir.0).is_err());
    assert_eq!(fs::read(&path).unwrap(), original);
}

#[test]
fn out_of_range_settings_and_invalid_origin_or_ip_are_rejected() {
    assert!(
        Profile {
            fps: 23,
            ..Default::default()
        }
        .validate()
        .is_err()
    );
    assert!(
        Profile {
            fps: 61,
            ..Default::default()
        }
        .validate()
        .is_err()
    );
    assert!(
        Profile {
            max_dim: 639,
            ..Default::default()
        }
        .validate()
        .is_err()
    );
    assert!(
        Profile {
            max_dim: 2561,
            ..Default::default()
        }
        .validate()
        .is_err()
    );
    assert!(
        Profile {
            jpeg_quality: 39,
            ..Default::default()
        }
        .validate()
        .is_err()
    );
    assert!(
        Profile {
            jpeg_quality: 96,
            ..Default::default()
        }
        .validate()
        .is_err()
    );
    assert!(
        Profile {
            listen_port: 0,
            ..Default::default()
        }
        .validate()
        .is_err()
    );

    for bad_ip in ["0.0.0.0", "8.8.8.8", "not-an-ip", "::1"] {
        assert!(
            validate_listen_ip(bad_ip).is_err(),
            "should reject {bad_ip}"
        );
    }
    for good_ip in [
        "192.168.1.18",
        "10.0.0.5",
        "172.16.1.2",
        "100.83.173.66",
        "127.0.0.1",
    ] {
        assert!(
            validate_listen_ip(good_ip).is_ok(),
            "should accept {good_ip}"
        );
    }

    for bad_origin in [
        "ftp://strokespan.pyochang.online",
        "https://user:pass@strokespan.pyochang.online",
        "https://strokespan.pyochang.online/v1",
        "https://strokespan.pyochang.online?x=1",
        "not-a-url",
    ] {
        assert!(
            normalize_origin(bad_origin).is_err(),
            "should reject {bad_origin}"
        );
    }
    assert_eq!(
        normalize_origin("HTTPS://Example.COM:8443/").unwrap(),
        "https://example.com:8443"
    );
}

#[test]
fn profile_and_identity_coexist_in_same_directory() {
    let dir = TempDir::new();
    let id = identity::Identity {
        host_id: "h1".into(),
        host_token: "t1".into(),
        origin: DEFAULT_CENTER_ORIGIN.into(),
        center_key: "ck".into(),
        fingerprint: "aa".repeat(32),
        cert_ip: "192.168.1.18".into(),
        cert_der: vec![1],
        key_der: vec![2],
    };
    id.save(&dir.0).unwrap();
    Profile::default().save(&dir.0).unwrap();

    assert_eq!(identity::Identity::load(&dir.0).unwrap(), Some(id));
    assert_eq!(Profile::load(&dir.0).unwrap(), Some(Profile::default()));
}
