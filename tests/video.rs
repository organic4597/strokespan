use pencil_display::video::{Codec, packet, select};
#[test]
fn vid1_swift_vector_and_limits() {
    let frame = packet(
        Codec::H264,
        0x12345678,
        0x0102030405060708,
        &[0, 0, 0, 1, 0x65, 0x80],
    )
    .unwrap();
    assert_eq!(
        &frame[..],
        b"VID1\x01\x78\x56\x34\x12\x08\x07\x06\x05\x04\x03\x02\x01\x00\x00\x00\x01\x65\x80"
    );
    for bad in [
        &[][..],
        &[0, 0, 1],
        &[0, 0, 1, 0x65],
        &[0, 0, 1, 0xff, 0x80],
        &[1, 2, 3, 4],
    ] {
        assert!(packet(Codec::H264, 1, 0, bad).is_err());
    }
    assert_eq!(select(&[], &[Codec::H264]), None);
    assert_eq!(select(&[Codec::Hevc], &[Codec::H264]), None);
    assert_eq!(
        select(&[Codec::Hevc, Codec::H264], &[Codec::H264, Codec::Hevc]),
        Some(Codec::H264)
    );
}
#[test]
fn hevc_parameter_sets_and_unknown_peers() {
    use pencil_display::video::offers;
    assert_eq!(offers("jpeg, unknown"), vec![]);
    assert_eq!(offers("hevc,h264,jpeg"), vec![Codec::Hevc, Codec::H264]);
    let bytes = packet(
        Codec::Hevc,
        0,
        0,
        &[
            0, 0, 0, 1, 64, 1, 0x80, 0, 0, 1, 66, 1, 0x80, 0, 0, 1, 68, 1, 0x80, 0, 0, 0, 1, 38, 1,
            0x80,
        ],
    )
    .unwrap();
    assert_eq!(bytes[4], 15);
}
