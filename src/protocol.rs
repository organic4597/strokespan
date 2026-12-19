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
    Hover,
    Eraser,
}

/// Live writing-mode commands rendered on the PC screen itself instead of
/// being injected into the foreground application.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum OverlayCommand {
    Stroke,
    Clear,
    Hide,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum InkTool {
    Pen,
    Pencil,
    Marker,
}

/// Appearance of a live writing stroke, normalized for the selected monitor.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq)]
pub struct InkStyle {
    /// 0xRRGGBB color picked on the iPad.
    pub color: u32,
    /// Stroke width as a fraction of the monitor width.
    pub width: f64,
    /// 0..=1 opacity; Windows uses the color without alpha blending.
    pub opacity: f64,
    pub tool: InkTool,
    /// Write contact number, absent on legacy clients.
    pub stroke_id: Option<u64>,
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
    /// Live writing overlay command. Older iPad clients omit this field.
    #[serde(default)]
    pub overlay: Option<OverlayCommand>,
    /// Live writing ink style. Legacy blue strokes and older clients omit it.
    #[serde(default)]
    pub style: Option<InkStyle>,
}

/// One atomic redraw of the live ink overlay after erasing or another edit.
#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct OverlaySnapshot {
    /// Must be `"replace"`; kept separately from per-point commands.
    pub overlay: ReplaceOverlay,
    pub strokes: Vec<OverlayStroke>,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ReplaceOverlay {
    Replace,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct OverlayStroke {
    pub style: Option<InkStyle>,
    /// Flat normalized `x, y, pressure` triples quantized to 0...65535.
    pub points: Vec<u16>,
}

impl OverlayStroke {
    pub fn normalized_points(&self) -> impl Iterator<Item = [f64; 3]> + '_ {
        self.points.as_chunks::<3>().0.iter().map(|point| {
            [
                f64::from(point[0]) / 65535.0,
                f64::from(point[1]) / 65535.0,
                f64::from(point[2]) / 65535.0,
            ]
        })
    }
}

impl OverlaySnapshot {
    pub fn is_valid(&self) -> bool {
        self.strokes
            .iter()
            .all(|stroke| stroke.points.len() % 3 == 0)
    }
}

#[derive(Debug, Deserialize)]
#[serde(untagged)]
pub enum ClientInput {
    Sample(PenSample),
    Snapshot(OverlaySnapshot),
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

impl PixelPen {
    pub fn hid_report_fitted(self, display: DisplayRect) -> [u8; 10] {
        let (left, top) = display.origin();
        let (width, height) = display.size();
        let axis = |value: i32, origin: i32, size: i32| {
            let span = i64::from(size - 1).max(1);
            (((i64::from(value) - i64::from(origin)).clamp(0, span) * 32767 / span) as u16)
                .to_le_bytes()
        };
        let [xl, xh] = axis(self.x, left, width);
        let [yl, yh] = axis(self.y, top, height);
        let flags = match (self.phase, self.click) {
            (PenPhase::Up, _) => 0,
            (_, Some(ClickButton::Hover)) => 2,
            (_, Some(ClickButton::Eraser)) => 15,
            _ => 3,
        };
        let [pl, ph] = if flags <= 2 {
            0u16
        } else {
            self.pressure.min(1024) as u16
        }
        .to_le_bytes();
        [
            1,
            flags,
            xl,
            xh,
            yl,
            yh,
            pl,
            ph,
            self.tilt_x.clamp(-90, 90) as u8,
            self.tilt_y.clamp(-90, 90) as u8,
        ]
    }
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
        self.try_inject(sample, display, |_| Ok::<_, std::convert::Infallible>(()))
            .unwrap()
    }

    /// A rejected transition is skipped; a device error leaves the last contact intact.
    pub fn try_inject<E>(
        &mut self,
        sample: PenSample,
        display: DisplayRect,
        inject: impl FnOnce(PixelPen) -> Result<(), E>,
    ) -> Result<Option<PixelPen>, E> {
        let Some(pen) = sample.to_pixels(display) else {
            return Ok(None);
        };
        let contact = match pen.click {
            Some(ClickButton::Hover) => {
                if self.pen.is_some() || self.smart.is_some() || pen.phase == PenPhase::Down {
                    return Ok(None);
                }
                inject(pen)?;
                return Ok(Some(pen));
            }
            None | Some(ClickButton::Eraser) => &mut self.pen,
            Some(ClickButton::Drag) => &mut self.drag,
            Some(ClickButton::Smart) => &mut self.smart,
            Some(ClickButton::Left | ClickButton::Right | ClickButton::Scroll) => {
                inject(pen)?;
                return Ok(Some(pen));
            }
        };
        let next = match (contact.is_some(), pen.phase) {
            (false, PenPhase::Down) | (true, PenPhase::Move) => Some(pen),
            (true, PenPhase::Up) => None,
            _ => return Ok(None),
        };
        inject(pen)?;
        *contact = next;
        Ok(Some(pen))
    }

    pub fn release(&mut self) -> Option<PixelPen> {
        if let Some(active) = self.pen.take() {
            return Some(PixelPen {
                phase: PenPhase::Up,
                pressure: 0,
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
