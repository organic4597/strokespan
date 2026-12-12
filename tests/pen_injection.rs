#![cfg(windows)]

//! Proves that the synthetic pen path lands in an ordinary application window
//! with the pressure and tilt values the iPad would send.

use std::ffi::c_void;
use std::ptr::null_mut;
use std::sync::Mutex;
use std::thread;
use std::time::{Duration, Instant};

use pencil_display::desktop::{self, PenDevice};
use pencil_display::protocol::{PenPhase, PixelPen};
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::ClientToScreen;
use windows_sys::Win32::UI::Input::Pointer::{GetPointerPenInfo, POINTER_PEN_INFO};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CS_HREDRAW, CS_VREDRAW, CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW,
    GetClientRect, HWND_TOPMOST, MSG, PM_REMOVE, PeekMessageW, RegisterClassW, SW_SHOWNOACTIVATE,
    SWP_NOACTIVATE, SetWindowPos, ShowWindow, TranslateMessage, WM_POINTERDOWN, WM_POINTERUP,
    WM_POINTERUPDATE, WNDCLASSW, WS_EX_TOPMOST, WS_OVERLAPPEDWINDOW, WS_VISIBLE, WindowFromPoint,
};

#[derive(Clone, Copy, Debug)]
struct Seen {
    message: u32,
    pressure: u32,
    tilt_x: i32,
    tilt_y: i32,
    point: (i32, i32),
}

static SEEN: Mutex<Vec<Seen>> = Mutex::new(Vec::new());

unsafe extern "system" fn window_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if matches!(message, WM_POINTERDOWN | WM_POINTERUPDATE | WM_POINTERUP) {
        // GET_POINTERID_WPARAM: pointer ids are the low word of wParam.
        let pointer = (wparam & 0xFFFF) as u32;
        let mut info = POINTER_PEN_INFO::default();
        if unsafe { GetPointerPenInfo(pointer, &mut info) } != 0 {
            SEEN.lock().unwrap().push(Seen {
                message,
                pressure: info.pressure,
                tilt_x: info.tiltX,
                tilt_y: info.tiltY,
                point: (
                    info.pointerInfo.ptPixelLocation.x,
                    info.pointerInfo.ptPixelLocation.y,
                ),
            });
        }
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

fn client_center(hwnd: HWND) -> POINT {
    let mut client = RECT::default();
    assert_ne!(
        unsafe { GetClientRect(hwnd, &mut client) },
        0,
        "read test window client rect"
    );
    let mut point = POINT {
        x: (client.right - client.left) / 2,
        y: (client.bottom - client.top) / 2,
    };
    assert_ne!(
        unsafe { ClientToScreen(hwnd, &mut point) },
        0,
        "map test window point to the screen"
    );
    point
}

#[test]
fn synthetic_pen_reaches_a_window_with_pressure_and_tilt() {
    desktop::initialize().expect("per-monitor DPI awareness");
    SEEN.lock().unwrap().clear();

    let class_name: Vec<u16> = "PencilDisplayPenInjectionTest\0".encode_utf16().collect();
    let title: Vec<u16> = "Pencil Display pen test\0".encode_utf16().collect();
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
            160,
            120,
            460,
            340,
            null_mut(),
            null_mut(),
            null_mut(),
            std::ptr::null::<c_void>(),
        )
    };
    assert!(!hwnd.is_null(), "create test window");
    unsafe {
        ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        SetWindowPos(hwnd, HWND_TOPMOST, 160, 120, 460, 340, SWP_NOACTIVATE);
    }
    pump(150);

    let center = client_center(hwnd);
    let target = unsafe { WindowFromPoint(center) };
    if target != hwnd {
        unsafe { DestroyWindow(hwnd) };
        eprintln!(
            "skipped: another window covers the test window (target {target:?}, expected {hwnd:?})"
        );
        return;
    }

    let pen = PenDevice::new().expect("create synthetic pen device");
    let at = |phase, pressure, tilt_x, tilt_y| PixelPen {
        phase,
        x: center.x,
        y: center.y,
        pressure,
        tilt_x,
        tilt_y,
        click: None,
        scroll_y: 0,
    };

    pen.inject(at(PenPhase::Down, 512, 20, -15))
        .expect("inject pen down");
    pump(120);
    pen.inject(at(PenPhase::Move, 300, 10, -8))
        .expect("inject pen move");
    pump(120);
    pen.inject(at(PenPhase::Up, 0, 10, -8))
        .expect("inject pen up");
    pump(250);
    drop(pen);
    unsafe { DestroyWindow(hwnd) };

    let seen = SEEN.lock().unwrap().clone();
    let down = seen
        .iter()
        .find(|seen| seen.message == WM_POINTERDOWN)
        .unwrap_or_else(|| panic!("no WM_POINTERDOWN received; messages: {seen:?}"));
    let update = seen
        .iter()
        .find(|seen| seen.message == WM_POINTERUPDATE)
        .unwrap_or_else(|| panic!("no WM_POINTERUPDATE received; messages: {seen:?}"));
    assert!(
        seen.iter().any(|seen| seen.message == WM_POINTERUP),
        "no WM_POINTERUP received; messages: {seen:?}"
    );

    assert!(
        down.pressure.abs_diff(512) <= 8,
        "pen pressure did not survive injection: {down:?}"
    );
    assert!(
        down.tilt_x.abs_diff(20) <= 2 && down.tilt_y.abs_diff(-15) <= 2,
        "pen tilt did not survive injection: {down:?}"
    );
    assert!(
        update.pressure.abs_diff(300) <= 8,
        "later pen sample kept stale pressure: {update:?}"
    );
    assert!(
        (down.point.0 - center.x).abs() <= 2 && (down.point.1 - center.y).abs() <= 2,
        "pen landed at {:?}, expected ({}, {})",
        down.point,
        center.x,
        center.y
    );
}
