#![cfg(windows)]

//! Proves that a click command from the iPad becomes a real mouse button press
//! in an ordinary window, at the pixel the user touched.

use std::ffi::c_void;
use std::ptr::null_mut;
use std::sync::Mutex;
use std::thread;
use std::time::{Duration, Instant};

use pencil_display::desktop::{self, PenDevice};
use pencil_display::protocol::{ClickButton, PenPhase, PixelPen};
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::ClientToScreen;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CS_HREDRAW, CS_VREDRAW, CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW,
    GetClientRect, HWND_TOPMOST, MSG, PM_REMOVE, PeekMessageW, RegisterClassW, SW_SHOWNOACTIVATE,
    SWP_NOACTIVATE, SetWindowPos, ShowWindow, TranslateMessage, WM_LBUTTONDOWN, WM_LBUTTONUP,
    WM_RBUTTONDOWN, WM_RBUTTONUP, WNDCLASSW, WS_EX_TOPMOST, WS_OVERLAPPEDWINDOW, WS_VISIBLE,
    WindowFromPoint,
};

static SEEN: Mutex<Vec<(u32, i32, i32)>> = Mutex::new(Vec::new());

unsafe extern "system" fn window_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if matches!(
        message,
        WM_LBUTTONDOWN | WM_LBUTTONUP | WM_RBUTTONDOWN | WM_RBUTTONUP
    ) {
        let packed = lparam as i32;
        SEEN.lock().unwrap().push((
            message,
            (packed & 0xFFFF) as i16 as i32,
            ((packed >> 16) & 0xFFFF) as i16 as i32,
        ));
    }
    unsafe { DefWindowProcW(hwnd, message, wparam, lparam) }
}

fn pump(millis: u64) {
    let deadline = Instant::now() + Duration::from_millis(millis);
    let mut message: MSG = unsafe { std::mem::zeroed() };
    while Instant::now() < deadline {
        while unsafe { PeekMessageW(&mut message, null_mut(), 0, 0, PM_REMOVE) } != 0 {
            unsafe {
                TranslateMessage(&message);
                DispatchMessageW(&message);
            }
        }
        thread::sleep(Duration::from_millis(4));
    }
}

#[test]
fn click_commands_become_mouse_buttons_in_a_window() {
    desktop::initialize().expect("per-monitor DPI awareness");
    SEEN.lock().unwrap().clear();

    let class_name: Vec<u16> = "PencilDisplayMouseClickTest\0".encode_utf16().collect();
    let title: Vec<u16> = "Pencil Display click test\0".encode_utf16().collect();
    let class = WNDCLASSW {
        style: CS_HREDRAW | CS_VREDRAW,
        lpfnWndProc: Some(window_proc),
        hInstance: null_mut(),
        lpszClassName: class_name.as_ptr(),
        ..unsafe { std::mem::zeroed() }
    };
    assert_ne!(unsafe { RegisterClassW(&class) }, 0, "register test window");

    let hwnd = unsafe {
        CreateWindowExW(
            WS_EX_TOPMOST,
            class_name.as_ptr(),
            title.as_ptr(),
            WS_OVERLAPPEDWINDOW | WS_VISIBLE,
            220,
            180,
            520,
            400,
            null_mut(),
            null_mut(),
            null_mut(),
            std::ptr::null::<c_void>(),
        )
    };
    assert!(!hwnd.is_null(), "create test window");
    unsafe {
        ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        SetWindowPos(hwnd, HWND_TOPMOST, 220, 180, 520, 400, SWP_NOACTIVATE);
    }
    pump(200);

    let mut client = RECT::default();
    assert_ne!(unsafe { GetClientRect(hwnd, &mut client) }, 0);
    let mut point = POINT {
        x: (client.right - client.left) / 2,
        y: (client.bottom - client.top) / 2,
    };
    assert_ne!(unsafe { ClientToScreen(hwnd, &mut point) }, 0);
    if unsafe { WindowFromPoint(point) } != hwnd {
        unsafe { DestroyWindow(hwnd) };
        eprintln!("skipped: another window covers the test window");
        return;
    }

    let device = PenDevice::new().expect("create synthetic input device");
    let click = |button| PixelPen {
        phase: PenPhase::Down,
        x: point.x,
        y: point.y,
        pressure: 0,
        tilt_x: 0,
        tilt_y: 0,
        click: Some(button),
        scroll_y: 0,
    };

    device
        .inject(click(ClickButton::Left))
        .expect("inject left click");
    pump(200);
    device
        .inject(click(ClickButton::Right))
        .expect("inject right click");
    pump(200);
    drop(device);
    unsafe { DestroyWindow(hwnd) };

    let seen = SEEN.lock().unwrap().clone();
    eprintln!(
        "client center = ({}, {}), messages = {seen:?}",
        point.x, point.y
    );
    let expected = (
        (client.right - client.left) / 2,
        (client.bottom - client.top) / 2,
    );

    for (message, label) in [
        (WM_LBUTTONDOWN, "left down"),
        (WM_LBUTTONUP, "left up"),
        (WM_RBUTTONDOWN, "right down"),
        (WM_RBUTTONUP, "right up"),
    ] {
        let entry = seen
            .iter()
            .find(|entry| entry.0 == message)
            .unwrap_or_else(|| panic!("no {label} message; seen = {seen:?}"));
        assert!(
            (entry.1 - expected.0).abs() <= 4 && (entry.2 - expected.1).abs() <= 4,
            "{label} landed at ({}, {}), expected {expected:?}",
            entry.1,
            entry.2
        );
    }
}
