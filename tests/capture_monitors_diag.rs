#![cfg(windows)]

//! Captures every monitor once and writes the JPEGs to the temp directory.
//! Used to check whether a non-primary monitor (negative or offset origin) is
//! actually captured, or comes back as a black frame.

use pencil_display::desktop::{self, Capture};

#[test]
fn capture_each_monitor_to_temp() {
    desktop::initialize().expect("per-monitor DPI awareness");
    let monitors = desktop::monitors().expect("enumerate monitors");
    let directory = std::env::temp_dir().join("pencil-monitors");
    std::fs::create_dir_all(&directory).expect("create output directory");

    for (index, monitor) in monitors.iter().enumerate() {
        let (left, top) = monitor.rect.origin();
        let (width, height) = monitor.rect.size();
        let mut capture = Capture::new(monitor.rect, 320, 80).expect("open capture");
        let jpeg = capture
            .jpeg_if_changed()
            .expect("capture monitor")
            .expect("first frame is always new");
        let path = directory.join(format!("monitor{}.jpg", index + 1));
        std::fs::write(&path, &jpeg).expect("write jpeg");
        eprintln!(
            "monitor {}: {width}x{height} at ({left}, {top}) primary={} jpeg={} bytes -> {}",
            index + 1,
            monitor.primary,
            jpeg.len(),
            path.display()
        );
    }
}
