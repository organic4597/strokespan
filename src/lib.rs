pub mod audio;
pub mod authorization;
#[cfg(any(windows, target_os = "macos"))]
pub mod desktop;
pub mod heartbeat;
pub mod host_runtime;
pub mod identity;
pub mod profile;
pub mod protocol;
pub mod registration;
mod scale;
pub mod session;
pub mod usb;
pub mod usb_auth;
pub mod usb_pairing_store;
pub mod usb_runtime;
pub mod video;

#[cfg(target_os = "macos")]
mod mac_gui;
