//! A second TLS connection is authorized once, by the live desktop session.
use super::*;
use tokio::sync::{broadcast, oneshot};

struct Offer {
    key: String,
    created: Instant,
    deliver: oneshot::Sender<WebSocket>,
}

#[derive(Default, Clone)]
pub(super) struct AudioLane(Arc<Mutex<Option<Offer>>>);

impl AudioLane {
    pub fn offer(&self) -> (Bytes, oneshot::Receiver<WebSocket>) {
        let key = Uuid::new_v4().simple().to_string();
        let ticket = Bytes::from(format!("SND1{key}"));
        let (deliver, receive) = oneshot::channel();
        *self.0.lock().unwrap() = Some(Offer {
            key,
            created: Instant::now(),
            deliver,
        });
        (ticket, receive)
    }

    pub fn clear(&self) {
        self.0.lock().unwrap().take();
    }
}

pub(super) async fn upgrade_audio(
    State(config): State<SessionConfig>,
    headers: HeaderMap,
    socket: WebSocketUpgrade,
) -> Response {
    let Some(key) = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.strip_prefix("Bearer "))
    else {
        return StatusCode::UNAUTHORIZED.into_response();
    };
    let mut pending = config.lane.0.lock().unwrap();
    let Some(offer) = pending.as_ref() else {
        return StatusCode::UNAUTHORIZED.into_response();
    };
    if offer.created.elapsed() >= Duration::from_secs(10)
        || offer.deliver.is_closed()
        || !bool::from(offer.key.as_bytes().ct_eq(key.as_bytes()))
    {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let offer = pending.take().expect("checked under lock");
    socket
        .max_message_size(128)
        .max_frame_size(128)
        .on_upgrade(move |socket| async move {
            let _ = offer.deliver.send(socket);
        })
}

pub(super) async fn stream(
    offered: Option<(oneshot::Receiver<WebSocket>, bool)>,
    audio: broadcast::Receiver<Bytes>,
    active: &watch::Sender<bool>,
) {
    let Some((offer, opus)) = offered else { return };
    let Ok(Ok(mut socket)) = timeout(Duration::from_secs(10), offer).await else {
        return;
    };
    let mut encoder = opus.then(crate::audio::WireEncoder::new);
    let mut packets = audio.resubscribe();
    let mut dropped = 0;
    let mut heartbeat = tokio::time::interval(Duration::from_secs(5));
    heartbeat.tick().await;
    let mut last_reply = Instant::now();
    let mut message = Message::Binary(Bytes::from_static(b"AOK1"));
    loop {
        if !matches!(
            timeout(Duration::from_secs(2), socket.send(message)).await,
            Ok(Ok(()))
        ) {
            break;
        }
        if !*active.borrow() {
            packets = audio.resubscribe();
            active.send_replace(true);
        }
        message = tokio::select! {
            packet=crate::audio::next_audio(&mut packets,&mut dropped) => {
                let Some(packet)=packet else {break};
                Message::Binary(match &mut encoder {Some(e)=>e.encode(packet),None=>packet})
            }
            incoming=socket.recv()=>match incoming {
                Some(Ok(Message::Pong(_))) => {last_reply=Instant::now();Message::Binary(Bytes::from_static(b"AOK1"))},
                _ => break,
            },
            _=heartbeat.tick()=>{
                if last_reply.elapsed()>Duration::from_secs(15){break;}
                Message::Ping(Bytes::new())
            }
        };
    }
    if *active.borrow() {
        active.send_replace(false);
    }
    eprintln!("audio lane ended; returning to PCM (skipped={dropped})");
}
