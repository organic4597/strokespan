use serde::Deserialize;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DisplayRect {
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
}

impl DisplayRect {
    pub fn new(left: i32, top: i32, right: i32, bottom: i32) -> Option<Self> {
        (right.checked_sub(left)? > 0 && bottom.checked_sub(top)? > 0).then_some(Self {
            left,
            top,
            right,
            bottom,
        })
    }

    pub fn origin(self) -> (i32, i32) {
        (self.left, self.top)
    }

    pub fn size(self) -> (i32, i32) {
        (self.right - self.left, self.bottom - self.top)
    }
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum PenPhase {
    Down,
    Move,
    Up,
}

/// A discrete mouse click sent instead of a pen contact.
///
/// Drawing apps treat a pen tap as ink, so pressing a button in a Windows
/// application needs a real mouse event rather than another pen sample.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ClickButton {
    Left,
    Right,
    Drag,
    Smart,
    Scroll,
}

#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PenSample {
    pub phase: PenPhase,
    pub x: f64,
    pub y: f64,
    pub pressure: f64,
    pub tilt_x: f64,
    pub tilt_y: f64,
    /// When present the sample is a click, drag, smart stroke, or scroll command.
    pub click: Option<ClickButton>,
    /// Vertical wheel scroll notches (positive = up, negative = down) for `ClickButton::Scroll`.
    #[serde(default)]
    pub scroll_y: Option<f64>,
}

#[derive(Clone, Copy, Debug)]
pub struct PixelPen {
    pub phase: PenPhase,
    pub x: i32,
    pub y: i32,
    pub pressure: u32,
    pub tilt_x: i32,
    pub tilt_y: i32,
    pub click: Option<ClickButton>,
    pub scroll_y: i32,
}

impl PenSample {
    pub fn to_pixels(self, display: DisplayRect) -> Option<PixelPen> {
        if ![self.x, self.y, self.pressure]
            .iter()
            .all(|value| (0.0..=1.0).contains(value))
            || ![self.tilt_x, self.tilt_y]
                .iter()
                .all(|value| (-90.0..=90.0).contains(value))
        {
            return None;
        }

        let scroll_y = match self.scroll_y {
            Some(delta) if (-20.0..=20.0).contains(&delta) => (delta * 120.0).round() as i32,
            Some(_) => return None,
            None => 0,
        };

        let (left, top) = display.origin();
        let (width, height) = display.size();
        Some(PixelPen {
            phase: self.phase,
            x: left + (self.x * f64::from(width - 1)).round() as i32,
            y: top + (self.y * f64::from(height - 1)).round() as i32,
            pressure: if self.phase == PenPhase::Up {
                0
            } else {
                (self.pressure * 1024.0).round() as u32
            },
            tilt_x: self.tilt_x.round() as i32,
            tilt_y: self.tilt_y.round() as i32,
            click: self.click,
            scroll_y,
        })
    }
}

#[derive(Default)]
pub struct Stroke {
    pen: Option<PixelPen>,
    drag: Option<PixelPen>,
    smart: Option<PixelPen>,
}

impl Stroke {
    pub fn accept(&mut self, sample: PenSample, display: DisplayRect) -> Option<PixelPen> {
        let pen = sample.to_pixels(display)?;
        match pen.click {
            Some(ClickButton::Left | ClickButton::Right | ClickButton::Scroll) => {
                // One-shot clicks and scroll ticks must not disturb stroke tracking.
                return Some(pen);
            }
            Some(ClickButton::Drag) => {
                match (self.drag.is_some(), pen.phase) {
                    (false, PenPhase::Down) | (true, PenPhase::Move) => self.drag = Some(pen),
                    (true, PenPhase::Up) => self.drag = None,
                    _ => return None,
                }
                return Some(pen);
            }
            Some(ClickButton::Smart) => {
                match (self.smart.is_some(), pen.phase) {
                    (false, PenPhase::Down) | (true, PenPhase::Move) => self.smart = Some(pen),
                    (true, PenPhase::Up) => self.smart = None,
                    _ => return None,
                }
                return Some(pen);
            }
            None => {}
        }
        match (self.pen.is_some(), pen.phase) {
            (false, PenPhase::Down) | (true, PenPhase::Move) => self.pen = Some(pen),
            (true, PenPhase::Up) => self.pen = None,
            _ => return None,
        }
        Some(pen)
    }

    pub fn release(&mut self) -> Option<PixelPen> {
        if let Some(active) = self.pen.take() {
            return Some(PixelPen {
                phase: PenPhase::Up,
                pressure: 0,
                click: None,
                ..active
            });
        }
        if let Some(active) = self.release_smart() {
            return Some(active);
        }
        self.release_drag()
    }

    pub fn release_drag(&mut self) -> Option<PixelPen> {
        let active = self.drag.take()?;
        Some(PixelPen {
            phase: PenPhase::Up,
            pressure: 0,
            click: Some(ClickButton::Drag),
            ..active
        })
    }

    pub fn release_smart(&mut self) -> Option<PixelPen> {
        let active = self.smart.take()?;
        Some(PixelPen {
            phase: PenPhase::Up,
            pressure: 0,
            click: Some(ClickButton::Smart),
            ..active
        })
    }

    pub fn release_all(&mut self) -> Vec<PixelPen> {
        let mut out = Vec::new();
        if let Some(active) = self.pen.take() {
            out.push(PixelPen {
                phase: PenPhase::Up,
                pressure: 0,
                click: None,
                ..active
            });
        }
        if let Some(active) = self.release_smart() {
            out.push(active);
        }
        if let Some(active) = self.release_drag() {
            out.push(active);
        }
        out
    }
}
