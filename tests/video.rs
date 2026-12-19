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
        Some(Codec::Hevc)
    );
    assert_eq!(
        select(&[Codec::H264], &[Codec::H264, Codec::Hevc]),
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
#[test]
fn hardware_profiles_limit_bitrate_and_even_dimensions() {
    use pencil_display::video::settings;
    assert_eq!(settings(2560, 1440, 1920), (1920, 1080, 20_000_000));
    assert_eq!(settings(1440, 2560, 1280), (720, 1280, 6_000_000));
    assert_eq!(settings(1365, 767, 1600), (1364, 766, 12_000_000));
    assert_eq!(settings(2560, 1440, 2560), (2560, 1440, 35_000_000));
    assert_eq!(settings(1921, 1081, 2560), (1920, 1080, 20_000_000));
    assert_eq!(settings(720, 1280, 2560), (720, 1280, 6_000_000));
}

#[test]
fn hevc_candidates_keep_h264_fallback() {
    use pencil_display::video::candidates;
    assert_eq!(
        candidates(&[Codec::H264, Codec::Hevc], &[Codec::H264, Codec::Hevc]),
        vec![Codec::Hevc, Codec::H264]
    );
    assert_eq!(
        candidates(&[Codec::H264], &[Codec::H264, Codec::Hevc]),
        vec![Codec::H264]
    );
    assert_eq!(
        candidates(&[Codec::Hevc], &[Codec::H264, Codec::Hevc]),
        vec![Codec::Hevc]
    );
}

#[test]
fn congestion_reduces_bitrate_to_sixty_percent() {
    use pencil_display::video::congested_bitrate;
    assert_eq!(congested_bitrate(20_000_000, 0), 20_000_000);
    assert_eq!(congested_bitrate(20_000_000, 5), 18_000_000);
    assert_eq!(congested_bitrate(20_000_000, 20), 12_000_000);
    assert_eq!(congested_bitrate(20_000_000, 255), 12_000_000);
}

#[test]
fn streamed_packet_owns_mixed_start_codes_across_polls() {
    use pencil_display::video::Encoder;
    struct Screen(Vec<u8>);
    impl Encoder for Screen {
        fn next(&mut self, _: bool) -> anyhow::Result<Option<Vec<u8>>> {
            Ok(Some(std::mem::take(&mut self.0)))
        }
    }
    let annex = [0, 0, 0, 1, 0x67, 2, 0, 0, 1, 0x68, 3, 0, 0, 1, 0x65, 0x80];
    let mut screen = Screen(annex.to_vec());
    let start = std::time::Instant::now();
    let frame = screen
        .next_packet(true, Codec::H264, 42, start)
        .unwrap()
        .unwrap();
    assert!(screen.next_packet(false, Codec::H264, 43, start).is_err());
    assert_eq!(&frame[..9], b"VID1\x07\x2a\0\0\0");
    assert_eq!(&frame[17..], &annex);
}
