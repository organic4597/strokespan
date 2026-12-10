use anyhow::{Context, Result, ensure};
use futures_util::{SinkExt, StreamExt};
use pencil_display::{
    protocol::{DisplayRect, PenSample},
    session::SessionBackend,
    usb,
};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::{mpsc, watch};
use tokio_tungstenite::tungstenite::{Message, protocol::WebSocketConfig};

pub async fn run(
    backend: Arc<dyn SessionBackend>,
    display: DisplayRect,
    interval: Duration,
    serial: Option<&str>,
) -> Result<()> {
    let token = rpassword::prompt_password("USB code from the iPad (hidden): ")?;
    ensure!(
        token.len() == 32 && token.bytes().all(|c| c.is_ascii_hexdigit()),
        "USB code must contain 32 hexadecimal characters"
    );
    let stream = tokio::time::timeout(Duration::from_secs(10), usb::connect(serial)).await??;
    let (socket, _) = tokio_tungstenite::client_async_with_config(
        "ws://localhost/usb",
        stream,
        Some(WebSocketConfig::default().max_message_size(Some(512))),
    )
    .await?;
    let (mut writer, mut reader) = socket.split();
    writer
        .send(Message::Text(
            serde_json::json!({"usb_token":token}).to_string().into(),
        ))
        .await?;
    let ack = tokio::time::timeout(Duration::from_secs(5), reader.next())
        .await?
        .context("iPad closed the USB connection")??;
    ensure!(
        ack == Message::Text("ready".into()),
        "iPad rejected USB authentication"
    );
    println!(
        "USB direct session established. No screen or pen data passes through the login center."
    );

    let (frames, mut rx) = watch::channel(None::<Vec<u8>>);
    let capture_backend = Arc::clone(&backend);
    let capture = tokio::task::spawn_blocking(move || -> Result<()> {
        let mut capture = capture_backend.open_capture(display)?;
        while !frames.is_closed() {
            let start = Instant::now();
            if let Some(jpeg) = capture.next_jpeg()?
                && frames.send(Some(jpeg)).is_err()
            {
                break;
            }
            std::thread::sleep(interval.saturating_sub(start.elapsed()));
        }
        Ok(())
    });
    let (input, events) = mpsc::channel(64);
    let mut pen = tokio::task::spawn_blocking(move || {
        pencil_display::session::inject_samples(backend, display, events)
    });
    let mut heartbeat = tokio::time::interval(Duration::from_secs(5));
    let mut last_read = Instant::now();
    let mut pen_finished = false;
    let outcome = loop {
        tokio::select! {
            result=&mut pen => {
                pen_finished = true;
                break result.unwrap_or_else(|error| Err(error.into()));
            }
            changed=rx.changed() => {
                if changed.is_err() { break Ok(()); }
                let frame=rx.borrow_and_update().clone();
                if let Some(jpeg)=frame
                    && !matches!(tokio::time::timeout(Duration::from_secs(4),writer.send(Message::Binary(jpeg.into()))).await,Ok(Ok(()))) {
                    break Err(anyhow::anyhow!("USB frame write timed out or failed"));
                }
            }
            message=reader.next() => {
                last_read=Instant::now();
                match message {
                    Some(Ok(Message::Text(text))) => {
                        let Ok(sample)=serde_json::from_str::<PenSample>(&text) else { break Err(anyhow::anyhow!("invalid USB pen sample")); };
                        if sample.to_pixels(display).is_none() || input.try_send(sample).is_err() { break Err(anyhow::anyhow!("USB input queue rejected sample")); }
                    },
                    Some(Ok(Message::Pong(_))) => (),
                    Some(Ok(Message::Ping(data))) => { if writer.send(Message::Pong(data)).await.is_err() { break Ok(()); } },
                    _ => break Ok(()),
                }
            }
            _=heartbeat.tick() => {
                if last_read.elapsed()>Duration::from_secs(20) { break Err(anyhow::anyhow!("USB peer stopped responding")); }
                if writer.send(Message::Ping(Vec::new().into())).await.is_err() { break Ok(()); }
            }
        }
    };
    drop(input);
    drop(rx);
    let pen_result = if pen_finished {
        Ok(())
    } else {
        pen.await
            .context("USB pen cleanup")
            .and_then(|result| result)
    };
    let capture_result = capture
        .await
        .context("USB capture cleanup")
        .and_then(|result| result);
    outcome.and(pen_result).and(capture_result)
}
