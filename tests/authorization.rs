use pencil_display::authorization::{Authority, DirectVerifier};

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
