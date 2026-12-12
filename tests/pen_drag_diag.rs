#![cfg(windows)]

//! Diagnostic for a real pen drag: the existing pen test injects down, move and
//! up at the *same* coordinate, so it cannot tell whether a moving contact
//! actually reaches the window. This one drags across the window and records
//! every pointer and legacy mouse message together with the pointer flags.

use std::ffi::c_void;
use std::ptr::null_mut;
use std::sync::Mutex;
use std::thread;
use std::time::{Duration, Instant};

use pencil_display::desktop::{self, PenDevice};
use pencil_display::protocol::{PenPhase, PixelPen};
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::ClientToScreen;
use windows_sys::Win32::UI::Input::Pointer::{GetPointerInfo, POINTER_INFO};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CS_HREDRAW, CS_VREDRAW, CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW,
    GetClientRect, HWND_TOPMOST, MSG, PM_REMOVE, PeekMessageW, RegisterClassW, SW_SHOWNOACTIVATE,
    SWP_NOACTIVATE, SetWindowPos, ShowWindow, TranslateMessage, WM_LBUTTONDOWN, WM_LBUTTONUP,
    WM_MOUSEMOVE, WM_POINTERDOWN, WM_POINTERUP, WM_POINTERUPDATE, WNDCLASSW, WS_EX_TOPMOST,
    WS_OVERLAPPEDWINDOW, WS_VISIBLE, WindowFromPoint,
};

#[derive(Clone, Copy, Debug)]
struct Seen {
    message: u32,
    flags: u32,
    point: (i32, i32),
}

static SEEN: Mutex<Vec<Seen>> = Mutex::new(Vec::new());

unsafe extern "system" fn window_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let pointer_message = matches!(message, WM_POINTERDOWN | WM_POINTERUPDATE | WM_POINTERUP);
    let mouse_message = matches!(message, WM_MOUSEMOVE | WM_LBUTTONDOWN | WM_LBUTTONUP);
    if pointer_message {
        let pointer = (wparam & 0xFFFF) as u32;
        let mut info = POINTER_INFO::default();
        if unsafe { GetPointerInfo(pointer, &mut info) } != 0 {
            SEEN.lock().unwrap().push(Seen {
                message,
                flags: info.pointerFlags,
                point: (info.ptPixelLocation.x, info.ptPixelLocation.y),
            });
        } else {
            SEEN.lock().unwrap().push(Seen {
                message,
                flags: 0,
                point: (0, 0),
            });
        }
    } else if mouse_message {
        let x = (lparam as i32) & 0xFFFF;
        let y = ((lparam as i32) >> 16) & 0xFFFF;
        SEEN.lock().unwrap().push(Seen {
            message,
            flags: 0,
            point: (x as i16 as i32, y as i16 as i32),
        });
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

fn client_point(hwnd: HWND, dx: i32, dy: i32) -> POINT {
    let mut client = RECT::default();
    assert_ne!(unsafe { GetClientRect(hwnd, &mut client) }, 0);
    let mut point = POINT {
        x: (client.right - client.left) / 2 + dx,
        y: (client.bottom - client.top) / 2 + dy,
    };
    assert_ne!(unsafe { ClientToScreen(hwnd, &mut point) }, 0);
    point
}

#[test]
fn pen_drag_moves_the_contact_across_the_window() {
    desktop::initialize().expect("per-monitor DPI awareness");
    SEEN.lock().unwrap().clear();

    let class_name: Vec<u16> = "PencilDisplayPenDragDiag\0".encode_utf16().collect();
    let title: Vec<u16> = "Pencil Display drag diagnostic\0".encode_utf16().collect();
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
            200,
            160,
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
        SetWindowPos(hwnd, HWND_TOPMOST, 200, 160, 520, 400, SWP_NOACTIVATE);
    }
    pump(200);

    let start = client_point(hwnd, -120, -80);
    if unsafe { WindowFromPoint(start) } != hwnd {
        unsafe { DestroyWindow(hwnd) };
        eprintln!("skipped: another window covers the test window");
        return;
    }

    let pen = PenDevice::new().expect("create synthetic pen device");
    let at = |phase, point: POINT| PixelPen {
        phase,
        x: point.x,
        y: point.y,
        pressure: 512,
        tilt_x: 0,
        tilt_y: 0,
        click: None,
        scroll_y: 0,
    };

    pen.inject(at(PenPhase::Down, start)).expect("pen down");
    pump(80);
    for step in 1..=6 {
        let point = client_point(hwnd, -120 + step * 40, -80 + step * 26);
        pen.inject(at(PenPhase::Move, point)).expect("pen move");
        pump(40);
    }
    let end = client_point(hwnd, 120, 76);
    pen.inject(at(PenPhase::Up, end)).expect("pen up");
    pump(200);
    drop(pen);
    unsafe { DestroyWindow(hwnd) };

    let seen = SEEN.lock().unwrap().clone();
    let updates: Vec<Seen> = seen
        .iter()
        .copied()
        .filter(|s| s.message == WM_POINTERUPDATE)
        .collect();
    let mouse: Vec<Seen> = seen
        .iter()
        .copied()
        .filter(|s| matches!(s.message, WM_MOUSEMOVE | WM_LBUTTONDOWN | WM_LBUTTONUP))
        .collect();

    eprintln!(
        "pointer={} update={} down={} up={} legacy_mouse={}",
        seen.len(),
        updates.len(),
        seen.iter().filter(|s| s.message == WM_POINTERDOWN).count(),
        seen.iter().filter(|s| s.message == WM_POINTERUP).count(),
        mouse.len()
    );
    eprintln!("downs/updates:");
    for entry in seen.iter().filter(|s| s.message != WM_MOUSEMOVE).take(12) {
        eprintln!("  {entry:?}");
    }

    let first = seen
        .iter()
        .find(|s| s.message == WM_POINTERDOWN)
        .unwrap_or_else(|| panic!("no WM_POINTERDOWN; seen={seen:?}"));
    assert!(
        (first.point.0 - start.x).abs() <= 2 && (first.point.1 - start.y).abs() <= 2,
        "pen down landed at {:?}, expected ({}, {})",
        first.point,
        start.x,
        start.y
    );

    let last_update = updates
        .last()
        .unwrap_or_else(|| panic!("no WM_POINTERUPDATE"));
    eprintln!(
        "last update at {:?} flags={:#x} (expected near ({}, {}))",
        last_update.point, last_update.flags, end.x, end.y
    );
    assert!(
        (last_update.point.0 - end.x).abs() <= 60,
        "contact did not travel with the drag: last update {:?}, expected near ({}, {})",
        last_update.point,
        end.x,
        end.y
    );
    assert!(
        !mouse.is_empty(),
        "no legacy mouse messages were produced, so apps that use WM_MOUSE* cannot drag"
    );
}
