use std::sync::Arc;
use std::time::Duration;

use anyhow::Result;
use pencil_display::protocol::DisplayRect;
use pencil_display::session::SessionBackend;
use pencil_display::usb;
use pencil_display::usb_runtime::RunningUsbSession;

pub async fn run(
    backend: Arc<dyn SessionBackend>,
    display: DisplayRect,
    interval: Duration,
    serial: Option<&str>,
) -> Result<()> {
    let token = rpassword::prompt_password("USB code from the iPad (hidden): ")?;
    let stream = tokio::time::timeout(Duration::from_secs(10), usb::connect(serial)).await??;
    let session = RunningUsbSession::from_stream(
        stream,
        serial.unwrap_or_default().to_owned(),
        token,
        backend,
        display,
        interval,
    )
    .await?;
    println!("USB direct session established.");
    session.wait().await
}
