#[cfg(windows)]
mod gui;
#[cfg(any(windows, target_os = "macos"))]
mod host;
#[cfg(any(windows, target_os = "macos"))]
mod usb_host;

#[cfg(windows)]
fn main() -> anyhow::Result<()> {
    let _display = pencil_display::display_lease();
    if std::env::args_os().len() == 1 {
        return gui::run();
    }
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?;
    runtime.block_on(host::run())
}

#[cfg(target_os = "macos")]
#[tokio::main]
async fn main() -> anyhow::Result<()> {
    host::run().await
}

#[cfg(not(any(windows, target_os = "macos")))]
fn main() {
    eprintln!("The desktop host requires Windows or macOS. Use strokespan-center on a server.");
    std::process::exit(1);
}
