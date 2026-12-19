use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result, ensure};
use futures_util::{SinkExt, StreamExt};
use tokio::sync::{broadcast, oneshot};
use tokio::task::JoinHandle;
use tokio::time::timeout;
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::{Message, protocol::WebSocketConfig};

use crate::protocol::{ClientInput, DisplayRect};
use crate::session::{
    INPUT_LIMIT, SessionBackend, Workers, queue_sample_counted, queue_snapshot_counted,
};
use crate::usb::{self, UsbStream};
use crate::usb_auth;
use crate::usb_pairing_store::PairingCredential;

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub enum UsbPhase {
    #[default]
    Idle,
    Connecting,
    Streaming {
        serial: String,
    },
    Disconnected {
        reason: String,
    },
    Error {
        message: String,
    },
}

pub fn valid_token(token: &str) -> bool {
    token.len() == 32 && token.bytes().all(|c| c.is_ascii_hexdigit())
}

pub struct RunningUsbSession {
    stop: oneshot::Sender<()>,
    task: JoinHandle<Result<()>>,
    pub phase: UsbPhase,
}

impl RunningUsbSession {
    pub async fn start(
        device_id: u64,
        serial: String,
        token: String,
        backend: Arc<dyn SessionBackend>,
        display: DisplayRect,
        interval: Duration,
    ) -> Result<Self> {
        let stream = timeout(Duration::from_secs(10), usb::connect_device(device_id)).await??;
        Self::from_stream(stream, serial, token, backend, display, interval).await
    }

    pub async fn from_stream(
        stream: Box<dyn UsbStream>,
        serial: String,
        token: String,
        backend: Arc<dyn SessionBackend>,
        display: DisplayRect,
        interval: Duration,
    ) -> Result<Self> {
        ensure!(valid_token(&token), "USB code must contain 32 hex digits");
        let socket = timeout(Duration::from_secs(5), authenticate(stream, token))
            .await
            .context("USB authentication timed out")??;
        let (stop, cancel) = oneshot::channel();
        let task = tokio::spawn(run(
            socket,
            backend,
            display,
            interval,
            cancel,
            usb_auth::Media::default(),
        ));
        Ok(Self {
            stop,
            task,
            phase: UsbPhase::Streaming { serial },
        })
    }

    pub async fn start_pair_v2(
        device_id: u64,
        serial: String,
        code6: String,
        store_dir: &std::path::Path,
        backend: Arc<dyn SessionBackend>,
        display: DisplayRect,
        interval: Duration,
    ) -> Result<(Self, PairingCredential)> {
        let stream = timeout(Duration::from_secs(10), usb::connect_device(device_id)).await??;
        Self::pair_v2_from_stream(stream, serial, code6, store_dir, backend, display, interval)
            .await
    }

    pub async fn pair_v2_from_stream(
        stream: Box<dyn UsbStream>,
        serial: String,
        code6: String,
        store_dir: &std::path::Path,
        backend: Arc<dyn SessionBackend>,
        display: DisplayRect,
        interval: Duration,
    ) -> Result<(Self, PairingCredential)> {
        let mut socket = v2_socket(stream).await?;
        let (cred, codecs) = timeout(
            Duration::from_secs(10),
            usb_auth::pair_client(&mut socket, &code6, &serial, store_dir),
        )
        .await
        .context("USB V2 pairing timed out")??;
        let (stop, cancel) = oneshot::channel();
        let task = tokio::spawn(run(socket, backend, display, interval, cancel, codecs));
        Ok((
            Self {
                stop,
                task,
                phase: UsbPhase::Streaming { serial },
            },
            cred,
        ))
    }

    pub async fn start_resume_v2(
        device_id: u64,
        serial: String,
        cred: &PairingCredential,
        backend: Arc<dyn SessionBackend>,
        display: DisplayRect,
        interval: Duration,
    ) -> Result<Self> {
        let stream = timeout(Duration::from_secs(10), usb::connect_device(device_id)).await??;
        Self::resume_v2_from_stream(stream, serial, cred, backend, display, interval).await
    }

    pub async fn resume_v2_from_stream(
        stream: Box<dyn UsbStream>,
        serial: String,
        cred: &PairingCredential,
        backend: Arc<dyn SessionBackend>,
        display: DisplayRect,
        interval: Duration,
    ) -> Result<Self> {
        let mut socket = v2_socket(stream).await?;
        let codecs = timeout(
            Duration::from_secs(10),
            usb_auth::resume_client(&mut socket, cred),
        )
        .await
        .context("USB V2 resume timed out")??;
        let (stop, cancel) = oneshot::channel();
        let task = tokio::spawn(run(socket, backend, display, interval, cancel, codecs));
        Ok(Self {
            stop,
            task,
            phase: UsbPhase::Streaming { serial },
        })
    }

    pub async fn wait(self) -> Result<()> {
        let Self { stop, task, .. } = self;
        let result = task.await?;
        drop(stop);
        result
    }

    pub async fn stop(self) -> Result<()> {
        let _ = self.stop.send(());
        self.task.await?
    }

    pub async fn wait_or_stop(self, cancel: oneshot::Receiver<()>) -> Result<()> {
        let Self { stop, mut task, .. } = self;
        tokio::select! {
            result = &mut task => result?,
            _ = cancel => {
                let _ = stop.send(());
                task.await?
            }
        }
    }
}

type Socket = WebSocketStream<Box<dyn UsbStream>>;

async fn v2_socket(stream: Box<dyn UsbStream>) -> Result<Socket> {
    let (socket, _) = timeout(
        Duration::from_secs(5),
        tokio_tungstenite::client_async_with_config(
            "ws://localhost/usb",
            stream,
            Some(WebSocketConfig::default().max_message_size(Some(INPUT_LIMIT))),
        ),
    )
    .await
    .context("USB WebSocket handshake timed out")??;
    Ok(socket)
}

async fn authenticate(stream: Box<dyn UsbStream>, token: String) -> Result<Socket> {
    let (mut socket, _) = tokio_tungstenite::client_async_with_config(
        "ws://localhost/usb",
        stream,
        Some(WebSocketConfig::default().max_message_size(Some(INPUT_LIMIT))),
    )
    .await?;
    let body = serde_json::json!({"usb_token": token.to_ascii_lowercase()});
    socket.send(Message::Text(body.to_string().into())).await?;
    ensure!(
        matches!(socket.next().await, Some(Ok(Message::Text(text))) if text == "ready"),
        "USB 인증에 실패했습니다. iPad에 표시된 코드를 확인하세요."
    );
    Ok(socket)
}

async fn run(
    socket: Socket,
    backend: Arc<dyn SessionBackend>,
    display: DisplayRect,
    interval: Duration,
    cancel: oneshot::Receiver<()>,
    media: usb_auth::Media,
) -> Result<()> {
    let started = std::time::Instant::now();
    let mut drops = 0;
    let (audio_tx, mut audio_rx) = broadcast::channel(16);
    let mut skipped_audio = 0;
    let _audio_guard = if backend.audio_enabled() {
        crate::audio::spawn_loopback_capture(audio_tx)
    } else {
        None
    };
    let mic_enabled = backend.mic_enabled();
    let mic_device = backend.mic_output_device();
    let Workers {
        frames: mut rx,
        mut compressed,
        control,
        input,
        capture,
        pen,
        mut budget,
        view_updates: _,
    } = Workers::start(
        backend.clone(),
        display,
        interval,
        media.codecs,
        media.viewport,
    );
    let (updates, mut quality) =
        tokio::sync::watch::channel(media.viewport.is_none_or(|v| v.adaptive));
    budget.set_adaptive(*quality.borrow());
    let (mut writer, mut reader) = socket.split();
    let mut microphone =
        crate::audio::Microphone::open(media.microphone, mic_enabled, mic_device).await;
    let mic_ready = microphone.ready();
    let outcome: Result<()> = tokio::select! {
        _ = cancel => Ok(()),
        _ = input.closed() => Ok(()),
        result = async {
            if media.viewport.is_some(){timeout(Duration::from_secs(4),writer.send(Message::Binary(axum::body::Bytes::from_static(b"QOK1")))).await??;}
            if mic_ready {timeout(Duration::from_secs(4),writer.send(Message::Binary(axum::body::Bytes::from_static(b"MOK1")))).await??;}
            let mut heartbeat = tokio::time::interval(Duration::from_secs(5));
            heartbeat.tick().await;
            let mut progress = crate::session::VideoProgress::default();
            loop {
                let mut video = None;
                let message = tokio::select! {
                    biased;
                    Ok(()) = quality.changed()=>{budget.set_adaptive(*quality.borrow_and_update());continue;}
                    Some(audio_pkt) = crate::audio::next_audio(&mut audio_rx, &mut skipped_audio) => Message::Binary(audio_pkt),
                    Some(packet)=compressed.recv()=>{
                        video = progress.classify(&packet);
                        Message::Binary(packet)
                    },
                    changed = rx.changed() => {
                        if changed.is_err() { break Ok(()); }
                        let frame = rx.borrow_and_update().clone();
                        let Some(bytes) = frame else { continue };
                        video = Some("JPEG");
                        Message::Binary(bytes)
                    }
                    _ = heartbeat.tick() => Message::Ping(Default::default()),
                };
                let before = std::time::Instant::now();
                timeout(Duration::from_secs(4), writer.send(message)).await??;
                if video.is_some() { budget.record(before.elapsed()); }
                progress.written(video, backend.as_ref());
            }
        } => result,
        result = async {
            loop {
                match timeout(Duration::from_secs(20), reader.next()).await? {
                    Some(Ok(Message::Binary(data)))=>ensure!(microphone.accept(&data),"unexpected binary packet"),
                    Some(Ok(Message::Text(text))) => {
                        ensure!(text.len()<=INPUT_LIMIT,"oversized USB control");
                        if crate::session::quality_command(text.as_str(),&updates) || control.handle(text.as_str()){continue;}
                        let message: ClientInput = serde_json::from_str(&text)?;
                        let accepted = match message {
                            ClientInput::Sample(sample) => queue_sample_counted(&input, sample, display, &mut drops).await,
                            ClientInput::Snapshot(snapshot) => queue_snapshot_counted(&input, snapshot, display).await,
                        };
                        ensure!(accepted, "invalid USB input or stalled queue");
                    }
                    Some(Ok(Message::Ping(_) | Message::Pong(_))) => {}
                    Some(Ok(Message::Close(_))) | None => break Ok(()),
                    Some(Err(error)) => break Err(error.into()),
                    _ => anyhow::bail!("unexpected USB message"),
                }
            }
        } => result,
    };
    drop((input, rx, compressed, reader, writer));
    let (pen, capture) = tokio::join!(pen, capture);
    eprintln!(
        "USB closed duration_ms={} queue_drops={drops} failed={}",
        started.elapsed().as_millis(),
        outcome.is_err()
    );
    pen.context("USB pen cleanup")??;
    capture.context("USB capture cleanup")??;
    outcome
}
