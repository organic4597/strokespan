use std::io;
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread::{self, JoinHandle};

use anyhow::{Context, Result, bail};

use crate::protocol::{DisplayRect, OverlaySnapshot, PenPhase, PenSample};
use crate::session::OverlaySink;

const COLOR_KEY: u32 = 0x00ff_00ff;
const INK_COLOR: u32 = 0x00ff_7800;
const TIMER_ID: usize = 1;

enum Command {
    Stroke(PenSample),
    Replace(OverlaySnapshot),
    Clear,
    Hide,
    Close,
}

struct Stroke {
    id: Option<u64>,
    points: Vec<(i32, i32)>,
    width: i32,
    color: u32,
}

fn colorref(rgb: u32) -> u32 {
    let red = (rgb >> 16) & 0xff;
    let green = (rgb >> 8) & 0xff;
    let blue = rgb & 0xff;
    red | (green << 8) | (blue << 16)
}

struct BackBuffer {
    dc: windows_sys::Win32::Graphics::Gdi::HDC,
    bitmap: windows_sys::Win32::Graphics::Gdi::HBITMAP,
    old_bitmap: windows_sys::Win32::Graphics::Gdi::HGDIOBJ,
    width: i32,
    height: i32,
}

impl BackBuffer {
    fn new(hdc: windows_sys::Win32::Graphics::Gdi::HDC, width: i32, height: i32) -> Option<Self> {
        use windows_sys::Win32::Graphics::Gdi::{
            CreateCompatibleBitmap, CreateCompatibleDC, DeleteDC, DeleteObject, SelectObject,
        };
        let dc = unsafe { CreateCompatibleDC(hdc) };
        if dc.is_null() {
            return None;
        }
        let bitmap = unsafe { CreateCompatibleBitmap(hdc, width, height) };
        if bitmap.is_null() {
            unsafe { DeleteDC(dc) };
            return None;
        }
        let old_bitmap = unsafe { SelectObject(dc, bitmap) };
        if old_bitmap.is_null() {
            unsafe {
                DeleteObject(bitmap);
                DeleteDC(dc);
            }
            return None;
        }
        Some(Self {
            dc,
            bitmap,
            old_bitmap,
            width,
            height,
        })
    }
}

impl Drop for BackBuffer {
    fn drop(&mut self) {
        use windows_sys::Win32::Graphics::Gdi::{DeleteDC, DeleteObject, SelectObject};
        unsafe {
            SelectObject(self.dc, self.old_bitmap);
            DeleteObject(self.bitmap);
            DeleteDC(self.dc);
        }
    }
}

struct State {
    display: DisplayRect,
    rx: Receiver<Command>,
    strokes: Vec<Stroke>,
    current: Option<usize>,
    backbuffer: Option<BackBuffer>,
}

pub struct Overlay {
    tx: Sender<Command>,
    join: Option<JoinHandle<()>>,
}

impl Overlay {
    pub fn new(display: DisplayRect) -> Result<Self> {
        let (tx, rx) = mpsc::channel();
        let (ready_tx, ready_rx) = mpsc::sync_channel(1);
        let join = thread::Builder::new()
            .name("strokespan-overlay".into())
            .spawn(move || {
                if let Err(error) = run(display, rx, ready_tx) {
                    eprintln!("overlay: {error}");
                }
            })
            .context("start overlay thread")?;
        match ready_rx.recv() {
            Ok(Ok(())) => Ok(Self {
                tx,
                join: Some(join),
            }),
            Ok(Err(error)) => {
                let _ = join.join();
                bail!(error);
            }
            Err(_) => {
                let _ = join.join();
                bail!("overlay thread exited during startup");
            }
        }
    }

    fn send(&self, command: Command) -> Result<()> {
        self.tx.send(command).context("overlay thread stopped")
    }
}

impl OverlaySink for Overlay {
    fn stroke(&mut self, sample: PenSample) -> Result<()> {
        self.send(Command::Stroke(sample))
    }

    fn replace(&mut self, snapshot: &OverlaySnapshot) -> Result<()> {
        self.send(Command::Replace(snapshot.clone()))
    }

    fn clear(&mut self) -> Result<()> {
        self.send(Command::Clear)
    }

    fn hide(&mut self) -> Result<()> {
        self.send(Command::Hide)
    }
}

impl Drop for Overlay {
    fn drop(&mut self) {
        let _ = self.tx.send(Command::Close);
        if let Some(join) = self.join.take() {
            let _ = join.join();
        }
    }
}

fn run(
    display: DisplayRect,
    rx: Receiver<Command>,
    ready: mpsc::SyncSender<Result<(), String>>,
) -> Result<()> {
    use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        CS_HREDRAW, CS_VREDRAW, CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW,
        GWLP_USERDATA, GetMessageW, GetWindowLongPtrW, LWA_COLORKEY, PostQuitMessage,
        RegisterClassExW, SW_HIDE, SetLayeredWindowAttributes, SetTimer, SetWindowDisplayAffinity,
        SetWindowLongPtrW, ShowWindow, TranslateMessage, WDA_EXCLUDEFROMCAPTURE, WM_CLOSE,
        WM_DESTROY, WM_ERASEBKGND, WM_PAINT, WM_TIMER, WNDCLASSEXW, WS_EX_LAYERED,
        WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
    };

    unsafe extern "system" fn wnd_proc(
        hwnd: HWND,
        message: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        match message {
            WM_ERASEBKGND => 1,
            WM_PAINT => {
                paint(hwnd);
                0
            }
            WM_TIMER => {
                if wparam == TIMER_ID {
                    drain(hwnd);
                }
                0
            }
            WM_CLOSE => {
                unsafe { DestroyWindow(hwnd) };
                0
            }
            WM_DESTROY => {
                let state = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) };
                if state != 0 {
                    unsafe { SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0) };
                    drop(unsafe { Box::from_raw(state as *mut State) });
                }
                unsafe { PostQuitMessage(0) };
                0
            }
            _ => unsafe { DefWindowProcW(hwnd, message, wparam, lparam) },
        }
    }

    let hinstance = unsafe { GetModuleHandleW(std::ptr::null()) };
    if hinstance.is_null() {
        let error = io::Error::last_os_error();
        let message = format!("GetModuleHandleW failed: {error}");
        let _ = ready.send(Err(message.clone()));
        bail!(message);
    }
    let class_name = windows_sys::core::w!("StrokeSpanOverlay");
    let class = WNDCLASSEXW {
        cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
        style: CS_HREDRAW | CS_VREDRAW,
        lpfnWndProc: Some(wnd_proc),
        hInstance: hinstance,
        lpszClassName: class_name,
        ..Default::default()
    };
    // A reused process keeps the class registered for the lifetime of the app.
    unsafe { RegisterClassExW(&class) };
    let (left, top) = display.origin();
    let (width, height) = display.size();
    let hwnd = unsafe {
        CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            class_name,
            windows_sys::core::w!("StrokeSpan Overlay"),
            WS_POPUP,
            left,
            top,
            width,
            height,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            hinstance,
            std::ptr::null(),
        )
    };
    if hwnd.is_null() {
        let error = io::Error::last_os_error();
        let message = format!("CreateWindowExW failed: {error}");
        let _ = ready.send(Err(message.clone()));
        bail!(message);
    }
    let state = Box::new(State {
        display,
        rx,
        strokes: Vec::new(),
        current: None,
        backbuffer: None,
    });
    unsafe { SetWindowLongPtrW(hwnd, GWLP_USERDATA, Box::into_raw(state) as isize) };
    let layered = unsafe { SetLayeredWindowAttributes(hwnd, COLOR_KEY, 0, LWA_COLORKEY) };
    if layered == 0 {
        let error = io::Error::last_os_error();
        unsafe { DestroyWindow(hwnd) };
        let message = format!("SetLayeredWindowAttributes failed: {error}");
        let _ = ready.send(Err(message.clone()));
        bail!(message);
    }
    if unsafe { SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE) } == 0 {
        eprintln!(
            "overlay: SetWindowDisplayAffinity failed: {}",
            io::Error::last_os_error()
        );
    }
    if unsafe { SetTimer(hwnd, TIMER_ID, 8, None) } == 0 {
        let error = io::Error::last_os_error();
        unsafe { DestroyWindow(hwnd) };
        let message = format!("SetTimer failed: {error}");
        let _ = ready.send(Err(message.clone()));
        bail!(message);
    }
    unsafe { ShowWindow(hwnd, SW_HIDE) };
    let _ = ready.send(Ok(()));

    let mut message = windows_sys::Win32::UI::WindowsAndMessaging::MSG::default();
    while unsafe { GetMessageW(&mut message, std::ptr::null_mut(), 0, 0) } > 0 {
        unsafe {
            TranslateMessage(&message);
            DispatchMessageW(&message);
        }
    }
    Ok(())
}

fn state(hwnd: windows_sys::Win32::Foundation::HWND) -> Option<&'static mut State> {
    use windows_sys::Win32::UI::WindowsAndMessaging::{GWLP_USERDATA, GetWindowLongPtrW};

    let pointer = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) };
    (pointer != 0).then(|| unsafe { &mut *(pointer as *mut State) })
}

fn apply_stroke(state: &mut State, sample: PenSample) {
    let (display_width, display_height) = state.display.size();
    let x = (sample.x.clamp(0.0, 1.0) * f64::from(display_width - 1)).round() as i32;
    let y = (sample.y.clamp(0.0, 1.0) * f64::from(display_height - 1)).round() as i32;
    let (color, width) = match sample.style {
        Some(style) => {
            let width =
                (style.width.clamp(0.0005, 0.2) * f64::from(display_width - 1)).round() as i32;
            (colorref(style.color), width.clamp(2, 300))
        }
        None => (
            INK_COLOR,
            2 + (sample.pressure.clamp(0.0, 1.0) * 6.0).round() as i32,
        ),
    };
    let id = sample.style.and_then(|style| style.stroke_id);
    // Never draw a segment across contacts, even if the boundary events are missing.
    if let Some(index) = state.current {
        let stroke = &mut state.strokes[index];
        if let (Some(incoming), Some(active)) = (id, stroke.id)
            && incoming < active
        {
            return;
        }
        if stroke.id == id && sample.phase != PenPhase::Down {
            stroke.points.push((x, y));
            if sample.phase == PenPhase::Up {
                state.current = None;
            }
            return;
        }
    }
    if sample.phase != PenPhase::Up {
        state.current = Some(state.strokes.len());
        state.strokes.push(Stroke {
            id,
            points: vec![(x, y)],
            width,
            color,
        });
    }
}

fn apply_snapshot(state: &mut State, snapshot: &OverlaySnapshot) {
    state.strokes.clear();
    state.current = None;
    for item in &snapshot.strokes {
        let points: Vec<[f64; 3]> = item.normalized_points().collect();
        let Some(&first) = points.first() else {
            continue;
        };
        let make = |phase, point: [f64; 3]| PenSample {
            phase,
            x: point[0],
            y: point[1],
            pressure: if phase == PenPhase::Up { 0.0 } else { point[2] },
            tilt_x: 0.0,
            tilt_y: 0.0,
            click: None,
            scroll_y: None,
            overlay: Some(crate::protocol::OverlayCommand::Stroke),
            style: item.style,
        };
        apply_stroke(state, make(PenPhase::Down, first));
        if points.len() > 2 {
            for &point in &points[1..points.len() - 1] {
                apply_stroke(state, make(PenPhase::Move, point));
            }
        }
        apply_stroke(
            state,
            make(PenPhase::Up, *points.last().expect("non-empty stroke")),
        );
    }
}

enum WindowAction {
    None,
    Show,
    Hide,
    Destroy,
}

fn drain(hwnd: windows_sys::Win32::Foundation::HWND) {
    use windows_sys::Win32::Graphics::Gdi::InvalidateRect;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        DestroyWindow, HWND_TOPMOST, SW_HIDE, SW_SHOWNOACTIVATE, SWP_NOACTIVATE, SWP_NOMOVE,
        SWP_NOSIZE, SWP_SHOWWINDOW, SetWindowPos, ShowWindow,
    };

    let mut commands = Vec::new();
    if let Some(state) = state(hwnd) {
        while let Ok(command) = state.rx.try_recv() {
            commands.push(command);
        }
    }
    if commands.is_empty() {
        return;
    }
    let mut action = WindowAction::None;
    for command in commands {
        match command {
            Command::Stroke(sample) => {
                if let Some(state) = state(hwnd) {
                    apply_stroke(state, sample);
                }
                action = WindowAction::Show;
            }
            Command::Replace(snapshot) => {
                if let Some(state) = state(hwnd) {
                    apply_snapshot(state, &snapshot);
                }
                action = WindowAction::Show;
            }
            Command::Clear | Command::Hide => {
                if let Some(state) = state(hwnd) {
                    state.strokes.clear();
                    state.current = None;
                }
                action = WindowAction::Hide;
            }
            Command::Close => {
                action = WindowAction::Destroy;
                break;
            }
        }
    }
    match action {
        WindowAction::None => {}
        WindowAction::Show => unsafe {
            ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            SetWindowPos(
                hwnd,
                HWND_TOPMOST,
                0,
                0,
                0,
                0,
                SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE | SWP_SHOWWINDOW,
            );
            InvalidateRect(hwnd, std::ptr::null(), 0);
        },
        WindowAction::Hide => unsafe {
            ShowWindow(hwnd, SW_HIDE);
        },
        WindowAction::Destroy => unsafe {
            DestroyWindow(hwnd);
        },
    }
}

fn paint(hwnd: windows_sys::Win32::Foundation::HWND) {
    use windows_sys::Win32::Foundation::RECT;
    use windows_sys::Win32::Graphics::Gdi::{
        BeginPaint, BitBlt, CreatePen, CreateSolidBrush, DeleteObject, Ellipse, EndPaint, FillRect,
        GetStockObject, LineTo, MoveToEx, NULL_PEN, PAINTSTRUCT, PS_SOLID, SRCCOPY, SelectObject,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::GetClientRect;

    let Some(state) = state(hwnd) else {
        return;
    };
    let mut paint = PAINTSTRUCT::default();
    let hdc = unsafe { BeginPaint(hwnd, &mut paint) };
    if hdc.is_null() {
        return;
    }
    let mut rect = RECT::default();
    unsafe { GetClientRect(hwnd, &mut rect) };
    let width = rect.right - rect.left;
    let height = rect.bottom - rect.top;
    if width <= 0 || height <= 0 {
        unsafe { EndPaint(hwnd, &paint) };
        return;
    }
    let reusable = state
        .backbuffer
        .as_ref()
        .is_some_and(|buffer| buffer.width == width && buffer.height == height);
    if !reusable {
        state.backbuffer = BackBuffer::new(hdc, width, height);
    }
    let Some(buffer) = state.backbuffer.as_ref() else {
        unsafe { EndPaint(hwnd, &paint) };
        return;
    };
    let memory = buffer.dc;
    let background = unsafe { CreateSolidBrush(COLOR_KEY) };
    if !background.is_null() {
        unsafe {
            FillRect(memory, &rect, background);
            DeleteObject(background);
        }
    }
    for stroke in &state.strokes {
        let Some(&(first_x, first_y)) = stroke.points.first() else {
            continue;
        };
        if stroke.points.len() == 1 {
            let radius = (stroke.width / 2).max(1);
            let brush = unsafe { CreateSolidBrush(stroke.color) };
            if brush.is_null() {
                continue;
            }
            unsafe {
                let old_brush = SelectObject(memory, brush);
                let old_pen = SelectObject(memory, GetStockObject(NULL_PEN));
                Ellipse(
                    memory,
                    first_x - radius,
                    first_y - radius,
                    first_x + radius + 1,
                    first_y + radius + 1,
                );
                SelectObject(memory, old_pen);
                SelectObject(memory, old_brush);
                DeleteObject(brush);
            }
            continue;
        }
        let pen = unsafe { CreatePen(PS_SOLID, stroke.width, stroke.color) };
        if pen.is_null() {
            continue;
        }
        unsafe {
            let old_pen = SelectObject(memory, pen);
            MoveToEx(memory, first_x, first_y, std::ptr::null_mut());
            for &(x, y) in &stroke.points[1..] {
                LineTo(memory, x, y);
            }
            SelectObject(memory, old_pen);
            DeleteObject(pen);
        }
    }
    unsafe {
        BitBlt(hdc, 0, 0, width, height, memory, 0, 0, SRCCOPY);
        EndPaint(hwnd, &paint);
    }
}

#[cfg(test)]
#[test]
fn separate_write_contacts_never_share_a_polyline() {
    let mut state = State {
        display: DisplayRect::new(0, 0, 101, 101).unwrap(),
        rx: mpsc::channel().1,
        strokes: Vec::new(),
        current: None,
        backbuffer: None,
    };
    let mut push = |phase: &str, x: f64, id: u64| {
        let sample = serde_json::from_value(serde_json::json!({
            "phase":phase, "x":x, "y":0.5, "pressure":1, "tilt_x":0, "tilt_y":0,
            "overlay":"stroke", "style":{"color":255,"width":0.01,"opacity":1,"tool":"pen","stroke_id":id}
        })).unwrap();
        apply_stroke(&mut state, sample);
    };
    push("down", 0.1, 1);
    push("move", 0.2, 1);
    // The next contact arrives without the intervening up/down pair.
    push("move", 0.8, 2);
    push("up", 0.3, 1);
    push("up", 0.9, 2);
    assert_eq!(state.strokes[0].points, [(10, 50), (20, 50)]);
    assert_eq!(state.strokes[1].points, [(80, 50), (90, 50)]);
}

#[cfg(test)]
#[test]
fn replacement_discards_old_ink_and_redraws_separate_strokes() {
    let mut state = State {
        display: DisplayRect::new(0, 0, 101, 101).unwrap(),
        rx: mpsc::channel().1,
        strokes: Vec::new(),
        current: None,
        backbuffer: None,
    };
    let message: crate::protocol::ClientInput = serde_json::from_value(serde_json::json!({
        "overlay":"replace",
        "strokes":[
            {"style":{"color":255,"width":0.01,"opacity":1,"tool":"pen","stroke_id":4},
             "points":[6554,32768,65535,13107,32768,65535,19661,32768,65535]},
            {"style":{"color":16711680,"width":0.02,"opacity":0.45,"tool":"marker","stroke_id":5},
             "points":[52428,32768,32768,58982,32768,32768]}
        ]
    }))
    .unwrap();
    let crate::protocol::ClientInput::Snapshot(snapshot) = message else {
        panic!("expected replacement");
    };
    apply_snapshot(&mut state, &snapshot);
    assert_eq!(state.strokes.len(), 2);
    assert_eq!(state.strokes[0].id, Some(4));
    assert_eq!(state.strokes[0].points, [(10, 50), (20, 50), (30, 50)]);
    assert_eq!(state.strokes[1].id, Some(5));
    assert_eq!(state.strokes[1].points, [(80, 50), (90, 50)]);
    assert!(state.current.is_none());
}
