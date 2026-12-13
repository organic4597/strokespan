use std::sync::Arc;
use std::time::Duration;

use anyhow::{Result, ensure};
use pencil_display::protocol::DisplayRect;
use pencil_display::session::SessionBackend;
use pencil_display::usb_auth::{UsbAuthFailure, valid_pair_code};
use pencil_display::usb_runtime::RunningUsbSession;
use pencil_display::{identity, usb, usb_pairing_store};

pub async fn run(
    backend: Arc<dyn SessionBackend>,
    display: DisplayRect,
    interval: Duration,
    serial: Option<&str>,
) -> Result<()> {
    let device = usb::resolve_device(serial).await?;
    ensure!(
        !device.serial.is_empty(),
        "Apple device service returned no USB serial"
    );
    let dir = identity::default_dir()?;
    let pairings = usb_pairing_store::load(&dir)?;
    if let Some(cred) = pairings.iter().find(|c| c.device_hint == device.serial) {
        match RunningUsbSession::start_resume_v2(
            device.device_id,
            device.serial.clone(),
            cred,
            backend.clone(),
            display,
            interval,
        )
        .await
        {
            Ok(session) => {
                println!("USB direct session resumed.");
                return session.wait().await;
            }
            Err(err)
                if err.downcast_ref::<UsbAuthFailure>()
                    == Some(&UsbAuthFailure::UnknownPairing) =>
            {
                eprintln!("Saved USB pairing was not recognized. Request a new code on the iPad.");
            }
            Err(err) => return Err(err),
        }
    }
    let code = rpassword::prompt_password("6-digit USB code from the iPad (hidden): ")?;
    ensure!(valid_pair_code(&code), "USB code must contain six digits");
    let (session, _) = RunningUsbSession::start_pair_v2(
        device.device_id,
        device.serial,
        code,
        &dir,
        backend,
        display,
        interval,
    )
    .await?;
    println!("USB direct session established.");
    session.wait().await
}
