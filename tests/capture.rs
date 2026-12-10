#![cfg(windows)]

//! Verifies the GDI capture path: a static window produces no repeated frames,
//! and a pixel change produces a fresh, valid JPEG.

use std::ffi::c_void;
use std::ptr::null_mut;
use std::thread;
use std::time::{Duration, Instant};

use pencil_display::desktop::{self, Capture};
use pencil_display::protocol::DisplayRect;
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    CreateSolidBrush, DeleteObject, FillRect, GdiFlush, GetDC, ReleaseDC,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CS_HREDRAW, CS_VREDRAW, CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW,
    GetWindowRect, HWND_TOPMOST, MSG, PM_REMOVE, PeekMessageW, RegisterClassW, SW_SHOWNOACTIVATE,
    SWP_NOACTIVATE, SetWindowPos, ShowWindow, TranslateMessage, WNDCLASSW, WS_EX_TOPMOST,
    WS_OVERLAPPEDWINDOW, WS_VISIBLE, WindowFromPoint,
};

unsafe extern "system" fn window_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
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

fn assert_jpeg(bytes: &[u8]) {
    assert!(bytes.len() > 4, "JPEG too short: {} bytes", bytes.len());
    assert_eq!(&bytes[..2], &[0xFF, 0xD8], "missing JPEG SOI");
    assert_eq!(&bytes[bytes.len() - 2..], &[0xFF, 0xD9], "missing JPEG EOI");
}

#[test]
fn captures_a_change_once_and_skips_a_static_desktop() {
    desktop::initialize().expect("per-monitor DPI awareness");

    let class_name: Vec<u16> = "PencilDisplayCaptureTest\0".encode_utf16().collect();
    let title: Vec<u16> = "Pencil Display capture test\0".encode_utf16().collect();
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
    pump(300);

    let mut rect = RECT::default();
    assert_ne!(unsafe { GetWindowRect(hwnd, &mut rect) }, 0, "window rect");
    let center = POINT {
        x: (rect.left + rect.right) / 2,
        y: (rect.top + rect.bottom) / 2,
    };
    if unsafe { WindowFromPoint(center) } != hwnd {
        unsafe { DestroyWindow(hwnd) };
        eprintln!("skipped: another window covers the capture test window");
        return;
    }

    let display = DisplayRect::new(rect.left, rect.top, rect.right, rect.bottom).expect("display");
    let mut capture = Capture::new(display, 400, 80).expect("open capture");

    let mut latest = capture
        .jpeg_if_changed()
        .expect("first capture")
        .expect("first capture must produce a frame");
    assert_jpeg(&latest);
    let mut settled = false;
    for _ in 0..60 {
        pump(50);
        match capture.jpeg_if_changed().expect("settling capture") {
            Some(frame) => latest = frame,
            None => {
                settled = true;
                break;
            }
        }
    }
    assert!(settled, "the test window never stopped changing");

    let brush = unsafe { CreateSolidBrush(0x0020_80C0) };
    assert!(!brush.is_null(), "create brush");
    let dc = unsafe { GetDC(hwnd) };
    assert!(!dc.is_null(), "window DC");
    unsafe {
        FillRect(dc, &rect, brush);
        GdiFlush();
        ReleaseDC(hwnd, dc);
        DeleteObject(brush);
    }
    pump(80);

    let changed = capture
        .jpeg_if_changed()
        .expect("changed capture")
        .expect("a repainted window must produce a new frame");
    assert_jpeg(&changed);
    assert_ne!(latest, changed, "changed pixels should re-encode the frame");
    assert_eq!(
        capture.jpeg_if_changed().expect("stable capture"),
        None,
        "the repainted window is static again"
    );

    unsafe { DestroyWindow(hwnd) };
}
