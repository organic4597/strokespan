use std::fs::File;
#[cfg(windows)]
pub(crate) fn open(mic: bool) -> Option<File> {
    connect(mic.into())
}
#[cfg(windows)]
pub fn display_lease() -> Option<File> {
    connect(2)
}
#[cfg(windows)]
fn connect(kind: i32) -> Option<File> {
    use std::os::windows::io::{FromRawHandle, RawHandle};
    unsafe extern "C" {
        fn ss_broker(kind: i32) -> RawHandle;
    }
    let handle = unsafe { ss_broker(kind) };
    if handle.is_null() {
        return None;
    }
    Some(unsafe { File::from_raw_handle(handle) })
}
#[cfg(not(windows))]
pub(crate) fn open(_: bool) -> Option<File> {
    None
}

pub(crate) async fn pen(offered: bool) -> Option<File> {
    if !offered {
        return None;
    }
    tokio::task::spawn_blocking(|| open(false))
        .await
        .ok()
        .flatten()
}
