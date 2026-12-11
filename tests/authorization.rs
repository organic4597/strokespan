use pencil_display::authorization::{Authority, DirectVerifier};

#[test]
fn ticket_store_is_exclusive_until_the_first_owner_exits() {
    use pencil_display::authorization::TicketStore;
    let dir = std::env::temp_dir().join(format!("strokespan-ticket-lock-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir(&dir).unwrap();
    let path = dir.join("used_tickets");
    let first = TicketStore::open(&path).unwrap();
    let second = TicketStore::open(&path);
    assert!(
        second.is_err(),
        "two host processes may not share the replay store"
    );
    assert!(first.consume("nonce", 190, 100).unwrap());
    drop(first);
    let reopened = TicketStore::open(&path).unwrap();
    assert!(!reopened.consume("nonce", 190, 100).unwrap());
    drop(reopened);
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn ticket_is_bound_to_host_certificate_and_single_use() {
    let authority = Authority::generate().unwrap();
    let verifier = DirectVerifier::new(&authority.public_key(), "host-a", "fingerprint").unwrap();
    let ticket = authority.issue("host-a", "fingerprint", 100).unwrap();
    assert!(verifier.consume(&ticket, 100).is_some());
    assert!(verifier.consume(&ticket, 100).is_none());
    assert!(
        DirectVerifier::new(&authority.public_key(), "host-b", "fingerprint")
            .unwrap()
            .consume(&ticket, 100)
            .is_none()
    );
    assert!(
        DirectVerifier::new(&authority.public_key(), "host-a", "different")
            .unwrap()
            .consume(&ticket, 100)
            .is_none()
    );
}

#[test]
fn expired_future_and_tampered_tickets_are_rejected() {
    let authority = Authority::generate().unwrap();
    let verifier = DirectVerifier::new(&authority.public_key(), "h", "f").unwrap();
    let ticket = authority.issue("h", "f", 100).unwrap();
    assert!(verifier.consume(&ticket, 99).is_none());
    assert!(verifier.consume(&ticket, 191).is_none());
    assert!(verifier.consume(&(ticket.clone() + "x"), 100).is_none());
    let other = Authority::generate().unwrap().issue("h", "f", 100).unwrap();
    assert!(verifier.consume(&other, 100).is_none());
    assert!(verifier.consume(&ticket, 110).is_some());
}

#[test]
fn consumed_ticket_is_rejected_after_host_restart() {
    use pencil_display::authorization::TicketStore;

    let dir = std::env::temp_dir().join(format!(
        "strokespan-tickets-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir(&dir).unwrap();
    let path = dir.join("used_tickets");
    let authority = Authority::generate().unwrap();
    let key = authority.public_key();
    let ticket = authority.issue("host-a", "fingerprint", 100).unwrap();
    {
        let verifier = DirectVerifier::new(&key, "host-a", "fingerprint")
            .unwrap()
            .with_store(TicketStore::open(&path).unwrap());
        assert!(verifier.consume(&ticket, 100).is_some());
    }
    let verifier = DirectVerifier::new(&key, "host-a", "fingerprint")
        .unwrap()
        .with_store(TicketStore::open(&path).unwrap());
    assert!(verifier.consume(&ticket, 100).is_none());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn corrupt_ticket_store_is_reported_and_not_replaced() {
    use pencil_display::authorization::TicketStore;

    let dir = std::env::temp_dir().join(format!(
        "strokespan-tickets-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir(&dir).unwrap();
    let path = dir.join("used_tickets");
    std::fs::write(&path, "broken line with too many fields\n").unwrap();
    assert!(TicketStore::open(&path).is_err());
    assert_eq!(
        std::fs::read_to_string(&path).unwrap(),
        "broken line with too many fields\n"
    );
    let _ = std::fs::remove_dir_all(&dir);
}
