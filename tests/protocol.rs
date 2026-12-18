use pencil_display::protocol::{
    ClickButton, DisplayRect, InkStyle, InkTool, OverlayCommand, PenPhase, PenSample, Stroke,
};

fn sample(phase: PenPhase) -> PenSample {
    PenSample {
        phase,
        x: 1.0,
        y: 0.0,
        pressure: 0.5,
        tilt_x: -25.0,
        tilt_y: 20.0,
        click: None,
        scroll_y: None,
        overlay: None,
        style: None,
    }
}

#[test]
fn maps_edge_to_last_pixel_on_a_left_hand_monitor() {
    let display = DisplayRect::new(-1920, 0, 0, 1080).unwrap();
    let pen = sample(PenPhase::Down).to_pixels(display).unwrap();
    assert_eq!((pen.x, pen.y, pen.pressure), (-1, 0, 512));
    assert_eq!((pen.tilt_x, pen.tilt_y), (-25, 20));
}

#[test]
fn rejects_invalid_input_before_mapping() {
    let display = DisplayRect::new(0, 0, 1920, 1080).unwrap();
    let mut pen = sample(PenPhase::Down);
    pen.pressure = f64::NAN;
    assert!(pen.to_pixels(display).is_none());
    pen.pressure = 0.5;
    pen.x = 1.1;
    assert!(pen.to_pixels(display).is_none());
}

#[test]
fn releases_contact_when_a_session_ends_without_an_up_event() {
    let display = DisplayRect::new(0, 0, 1920, 1080).unwrap();
    let mut stroke = Stroke::default();
    assert!(stroke.accept(sample(PenPhase::Move), display).is_none());
    let down = stroke.accept(sample(PenPhase::Down), display).unwrap();
    assert!(stroke.accept(sample(PenPhase::Down), display).is_none());
    let up = stroke.release().unwrap();
    assert_eq!(
        (up.x, up.y, up.phase, up.pressure),
        (down.x, down.y, PenPhase::Up, 0)
    );
    assert!(stroke.release().is_none());
}

#[test]
fn overlay_commands_are_optional_and_known() {
    let legacy: PenSample =
        serde_json::from_str(r#"{"phase":"down","x":0,"y":1,"pressure":1,"tilt_x":0,"tilt_y":0}"#)
            .unwrap();
    assert_eq!(legacy.overlay, None);
    for (name, expected) in [
        ("stroke", OverlayCommand::Stroke),
        ("clear", OverlayCommand::Clear),
        ("hide", OverlayCommand::Hide),
    ] {
        let sample: PenSample = serde_json::from_str(&format!(
            r#"{{"phase":"move","x":0,"y":1,"pressure":1,"tilt_x":0,"tilt_y":0,"overlay":"{name}"}}"#
        ))
        .unwrap();
        assert_eq!(sample.overlay, Some(expected));
    }
    let styled: PenSample = serde_json::from_str(
        r#"{"phase":"down","x":0.2,"y":0.3,"pressure":0.5,"tilt_x":0,"tilt_y":0,"overlay":"stroke","style":{"color":16711680,"width":0.02,"opacity":0.45,"tool":"marker"}}"#,
    )
    .unwrap();
    assert_eq!(
        styled.style,
        Some(InkStyle {
            color: 0xFF0000,
            width: 0.02,
            opacity: 0.45,
            tool: InkTool::Marker,
            stroke_id: None,
        })
    );
}

#[test]
fn rejects_unknown_message_fields_and_phases() {
    let unexpected_input =
        r#"{"phase":"down","x":0,"y":1,"pressure":1,"tilt_x":0,"tilt_y":0,"key":"A"}"#;
    let unexpected_phase = r#"{"phase":"scroll","x":0,"y":1,"pressure":1,"tilt_x":0,"tilt_y":0}"#;
    assert!(serde_json::from_str::<PenSample>(unexpected_input).is_err());
    assert!(serde_json::from_str::<PenSample>(unexpected_phase).is_err());
}

#[test]
fn mouse_drag_tracks_lifecycle_and_releases_on_disconnect() {
    let display = DisplayRect::new(0, 0, 1920, 1080).unwrap();
    let mut stroke = Stroke::default();
    let down: PenSample = serde_json::from_str(
        r#"{"phase":"down","x":0.2,"y":0.3,"pressure":0.0,"tilt_x":0.0,"tilt_y":0.0,"click":"drag"}"#,
    )
    .unwrap();
    let mv: PenSample = serde_json::from_str(
        r#"{"phase":"move","x":0.5,"y":0.3,"pressure":0.0,"tilt_x":0.0,"tilt_y":0.0,"click":"drag"}"#,
    )
    .unwrap();
    assert_eq!(
        stroke.accept(down, display).unwrap().click,
        Some(ClickButton::Drag)
    );
    assert_eq!(stroke.accept(mv, display).unwrap().phase, PenPhase::Move);
    let released = stroke.release_all();
    assert_eq!(released.len(), 1);
    assert_eq!(released[0].phase, PenPhase::Up);
    assert_eq!(released[0].click, Some(ClickButton::Drag));
}

#[test]
fn smart_stroke_tracks_lifecycle_and_scroll_maps_wheel_units() {
    let display = DisplayRect::new(0, 0, 1920, 1080).unwrap();
    let mut stroke = Stroke::default();
    let down: PenSample = serde_json::from_str(
        r#"{"phase":"down","x":0.3,"y":0.4,"pressure":0.7,"tilt_x":5.0,"tilt_y":-5.0,"click":"smart"}"#,
    )
    .unwrap();
    let scroll: PenSample = serde_json::from_str(
        r#"{"phase":"move","x":0.5,"y":0.5,"pressure":0.0,"tilt_x":0.0,"tilt_y":0.0,"click":"scroll","scroll_y":1.5}"#,
    )
    .unwrap();
    let bad_scroll: PenSample = serde_json::from_str(
        r#"{"phase":"move","x":0.5,"y":0.5,"pressure":0.0,"tilt_x":0.0,"tilt_y":0.0,"click":"scroll","scroll_y":99.0}"#,
    )
    .unwrap();

    assert_eq!(
        stroke.accept(down, display).unwrap().click,
        Some(ClickButton::Smart)
    );
    let sc = stroke.accept(scroll, display).unwrap();
    assert_eq!(sc.click, Some(ClickButton::Scroll));
    assert_eq!(sc.scroll_y, 180);
    assert!(bad_scroll.to_pixels(display).is_none());

    let released = stroke.release_all();
    assert_eq!(released.len(), 1);
    assert_eq!(released[0].click, Some(ClickButton::Smart));
    assert_eq!(released[0].phase, PenPhase::Up);
}

#[test]
fn rejected_release_keeps_each_contact_available_for_cleanup() {
    let display = DisplayRect::new(0, 0, 100, 100).unwrap();
    let mut stroke = Stroke::default();
    for click in [None, Some(ClickButton::Drag), Some(ClickButton::Smart)] {
        stroke
            .accept(
                PenSample {
                    click,
                    ..sample(PenPhase::Down)
                },
                display,
            )
            .unwrap();
        let result = stroke.try_inject(
            PenSample {
                click,
                ..sample(PenPhase::Up)
            },
            display,
            |_| Err("failed"),
        );
        assert_eq!(result.unwrap_err(), "failed");
    }
    let releases = stroke.release_all();
    assert_eq!(releases.len(), 3);
    assert!(
        releases
            .iter()
            .all(|p| p.phase == PenPhase::Up && p.pressure == 0)
    );
}

#[test]
fn vhf_contact_hover_and_eraser_are_distinct() {
    let display = DisplayRect::new(-100, 0, 100, 200).unwrap();
    let mut stroke = Stroke::default();
    let mut sample = sample(PenPhase::Move);
    sample.click = Some(ClickButton::Hover);
    let pen = stroke.accept(sample, display).unwrap();
    assert_eq!(
        pen.hid_report_fitted(display),
        [1, 2, 255, 127, 0, 0, 0, 0, 231, 20]
    );
    assert!(stroke.release_all().is_empty());
    sample.click = Some(ClickButton::Eraser);
    sample.phase = PenPhase::Down;
    let pen = stroke.accept(sample, display).unwrap();
    assert_eq!(
        pen.hid_report_fitted(display),
        [1, 15, 255, 127, 0, 0, 0, 2, 231, 20]
    );
    let lifted = stroke.release_all()[0].hid_report_fitted(display);
    assert_eq!(&lifted[0..2], &[1, 0]);
    assert_eq!(&lifted[6..8], &[0, 0]);
}

#[test]
fn parses_atomic_overlay_snapshot_after_sample_variants() {
    use pencil_display::protocol::ClientInput;
    let text = r#"{"overlay":"replace","strokes":[{"style":{"color":255,"width":0.01,"opacity":1,"tool":"pen","stroke_id":7},"points":[6554,13107,19661,58982,52428,26214]}]}"#;
    let ClientInput::Snapshot(snapshot) = serde_json::from_str(text).unwrap() else {
        panic!("expected overlay snapshot");
    };
    assert!(snapshot.is_valid());
    assert_eq!(snapshot.strokes.len(), 1);
    assert_eq!(snapshot.strokes[0].points.len(), 6);
    assert_eq!(snapshot.strokes[0].style.unwrap().stroke_id, Some(7));
    let legacy: ClientInput = serde_json::from_str(
        r#"{"phase":"down","x":0.2,"y":0.3,"pressure":0.5,"tilt_x":0,"tilt_y":0}"#,
    )
    .unwrap();
    assert!(matches!(legacy, ClientInput::Sample(_)));
}

#[test]
fn rejects_truncated_overlay_snapshot_points() {
    use pencil_display::protocol::ClientInput;
    let text = r#"{"overlay":"replace","strokes":[{"points":[6554,13107]}]}"#;
    let ClientInput::Snapshot(snapshot) = serde_json::from_str(text).unwrap() else {
        panic!("expected snapshot");
    };
    assert!(!snapshot.is_valid());
}
