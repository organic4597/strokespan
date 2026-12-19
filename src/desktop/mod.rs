//! Capture of a physical display and injection of pen or mouse input.
//!
//! The two supported hosts share the protocol and the streaming session, but
//! the operating systems disagree about almost everything else: how a display
//! is identified, how pixels are read, and how an input event is delivered.
//! Each backend therefore exposes the same four items and nothing more.

use crate::protocol::DisplayRect;

#[cfg(windows)]
mod dxgi;
#[cfg(windows)]
mod windows;
#[cfg(windows)]
mod windows_overlay;
#[cfg(windows)]
pub use windows::{Capture, PenDevice, initialize, monitors};
#[cfg(windows)]
pub use windows_overlay::Overlay;

#[cfg(target_os = "macos")]
pub(crate) mod macos;
#[cfg(target_os = "macos")]
pub use macos::{Capture, PenDevice, initialize, monitors};

/// A display that can be streamed, in virtual desktop coordinates.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Monitor {
    pub rect: DisplayRect,
    pub primary: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Headless CI machines report no displays, which a streaming host cannot
    /// use anyway; only assert the enumeration itself works there.
    #[test]
    fn every_backend_reports_at_least_one_display() {
        initialize().expect("platform initialization");
        let monitors = monitors().expect("enumerate displays");
        if std::env::var_os("CI").is_some() && monitors.is_empty() {
            eprintln!("skipped: this machine has no display");
            return;
        }
        assert!(!monitors.is_empty(), "no displays found");
    }
}
