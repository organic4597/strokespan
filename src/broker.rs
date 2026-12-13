use std::fs::File;
#[cfg(windows)]
pub(crate) fn open(mic: bool) -> Option<File> {
    use std::os::windows::io::{FromRawHandle, RawHandle};
    unsafe extern "C" {
        fn ss_broker(mic: i32) -> RawHandle;
    }
    let handle = unsafe { ss_broker(mic.into()) };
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
