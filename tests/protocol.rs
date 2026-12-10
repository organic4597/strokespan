use pencil_display::protocol::{DisplayRect, PenPhase, PenSample, Stroke};

fn sample(phase: PenPhase) -> PenSample {
    PenSample {
        phase,
        x: 1.0,
        y: 0.0,
        pressure: 0.5,
        tilt_x: -25.0,
        tilt_y: 20.0,
        click: None,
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
fn rejects_unknown_message_fields_and_phases() {
    let unexpected_input =
        r#"{"phase":"down","x":0,"y":1,"pressure":1,"tilt_x":0,"tilt_y":0,"key":"A"}"#;
    let unexpected_phase = r#"{"phase":"scroll","x":0,"y":1,"pressure":1,"tilt_x":0,"tilt_y":0}"#;
    assert!(serde_json::from_str::<PenSample>(unexpected_input).is_err());
    assert!(serde_json::from_str::<PenSample>(unexpected_phase).is_err());
}
