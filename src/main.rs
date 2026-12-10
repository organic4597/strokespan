#[cfg(any(windows, target_os = "macos"))]
mod host;
#[cfg(any(windows, target_os = "macos"))]
mod usb_host;

#[cfg(any(windows, target_os = "macos"))]
#[tokio::main]
async fn main() -> anyhow::Result<()> {
    host::run().await
}

#[cfg(not(any(windows, target_os = "macos")))]
fn main() {
    eprintln!("The desktop host requires Windows or macOS. Use strokespan-center on a server.");
    std::process::exit(1);
}
