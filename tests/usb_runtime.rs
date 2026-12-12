use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use anyhow::Result;
use futures_util::{SinkExt, StreamExt};
use pencil_display::protocol::{ClickButton, DisplayRect, PenPhase, PixelPen};
use pencil_display::session::{FrameSource, PenSink, SessionBackend};
use pencil_display::usb_runtime::RunningUsbSession;
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::mpsc;
use tokio::time::timeout;
use tokio_tungstenite::tungstenite::Message;

const CODE: &str = "0123456789abcdef0123456789abcdef";

struct Backend {
    opens: AtomicUsize,
    events: mpsc::UnboundedSender<PixelPen>,
}

struct Screen(Option<Vec<u8>>);
struct Pen(mpsc::UnboundedSender<PixelPen>);

impl FrameSource for Screen {
    fn next_jpeg(&mut self) -> Result<Option<Vec<u8>>> {
        Ok(self.0.take())
    }
}

impl PenSink for Pen {
    fn inject(&mut self, pen: PixelPen) -> Result<()> {
        self.0.send(pen)?;
        Ok(())
    }
}

impl SessionBackend for Backend {
    fn open_capture(&self, _: DisplayRect) -> Result<Box<dyn FrameSource>> {
        self.opens.fetch_add(1, Ordering::SeqCst);
        Ok(Box::new(Screen(Some(vec![1, 2, 3]))))
    }

    fn open_pen(&self) -> Result<Box<dyn PenSink>> {
        self.opens.fetch_add(1, Ordering::SeqCst);
        Ok(Box::new(Pen(self.events.clone())))
    }
}

async fn exercise(token: &str, drag: bool) -> Result<()> {
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let client = TcpStream::connect(listener.local_addr()?).await?;
    let (peer, _) = listener.accept().await?;
    let (events, mut received) = mpsc::unbounded_channel();
    let backend = Arc::new(Backend {
        opens: AtomicUsize::new(0),
        events,
    });
    let start = RunningUsbSession::from_stream(
        Box::new(client),
        "test".into(),
        token.into(),
        backend.clone(),
        DisplayRect::new(0, 0, 100, 100).unwrap(),
        Duration::from_millis(10),
    );
    let handshake = async {
        let mut ws = tokio_tungstenite::accept_async(peer).await.unwrap();
        let auth = ws.next().await.unwrap().unwrap();
        let body: serde_json::Value = serde_json::from_str(auth.to_text().unwrap()).unwrap();
        assert_eq!(body["usb_token"], token);
        assert_eq!(backend.opens.load(Ordering::SeqCst), 0);
        let reply = if body["usb_token"] == CODE {
            "ready"
        } else {
            "denied"
        };
        ws.send(Message::Text(reply.into())).await.unwrap();
        ws
    };
    let (session, mut ws) = tokio::join!(start, handshake);
    if token != CODE {
        assert!(session.is_err());
        assert_eq!(backend.opens.load(Ordering::SeqCst), 0);
        return Ok(());
    }
    let session = session?;
    assert_eq!(
        ws.next().await.unwrap()?,
        Message::Binary(vec![1, 2, 3].into())
    );
    let sample = serde_json::json!({
        "phase":"down", "x":0.5, "y":0.5, "pressure":0.5,
        "tilt_x":0, "tilt_y":0, "click":drag.then_some("drag")
    });
    ws.send(Message::Text(sample.to_string().into())).await?;
    assert_eq!(received.recv().await.unwrap().phase, PenPhase::Down);
    if drag {
        session.stop().await?;
    } else {
        drop(ws);
        let _ = session.wait().await;
    }
    let up = received.try_recv()?;
    assert_eq!(up.phase, PenPhase::Up);
    assert_eq!(up.click, drag.then_some(ClickButton::Drag));
    assert_eq!(up.pressure, 0);
    assert!(received.try_recv().is_err());
    Ok(())
}

#[tokio::test]
async fn rejects_wrong_code_before_capture() -> Result<()> {
    timeout(Duration::from_secs(8), exercise(&"f".repeat(32), false)).await?
}

#[tokio::test]
async fn cable_loss_releases_pen() -> Result<()> {
    timeout(Duration::from_secs(8), exercise(CODE, false)).await?
}

#[tokio::test]
async fn manual_stop_releases_mouse_drag() -> Result<()> {
    timeout(Duration::from_secs(8), exercise(CODE, true)).await?
}
