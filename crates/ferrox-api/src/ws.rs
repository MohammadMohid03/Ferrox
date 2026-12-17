//! WebSocket feeds at `GET /ws`.
//!
//! Client → server (JSON text):
//! ```json
//! {"op": "subscribe",   "channel": "book" | "trades", "market": "<address>"}
//! {"op": "unsubscribe", "channel": "book" | "trades", "market": "<address>"}
//! ```
//! Server → client:
//! - `{"type": "subscribed" | "unsubscribed", "channel", "market"}`
//! - `{"type": "book_snapshot", "market", "seq", "bids": [...], "asks": [...]}`, then
//!   `{"type": "book_delta", "market", "seq", "side", "price", "size", ...}`.
//!   `seq` increases strictly; a delta replaces the size at its level
//!   (`"0"` removes it).
//! - `{"type": "trade", ...}`
//! - `{"type": "error", "code", "message"}`. Code `lagged` means the client
//!   fell too far behind and that subscription was dropped: resubscribe to
//!   get a fresh snapshot.
//!
//! Gap-free book: the session subscribes to the feed *before* taking the
//! snapshot, then forwards only deltas with `seq` greater than the
//! snapshot's. Nothing committed in between is missed or applied twice.

use std::collections::HashMap;
use std::time::Duration;

use axum::extract::ws::{Message, Utf8Bytes, WebSocket, WebSocketUpgrade};
use axum::extract::State;
use axum::response::Response;
use futures_util::{SinkExt, StreamExt};
use serde::Deserialize;
use tokio::sync::{broadcast, mpsc};
use tokio::task::JoinHandle;
use tracing::debug;

use crate::extract::address;
use crate::feed::Kind;
use crate::routes::book_snapshot;
use crate::state::AppState;
use crate::telemetry;

/// Subscriptions allowed per connection.
pub const MAX_SUBSCRIPTIONS: usize = 32;
/// Levels per side in a WebSocket snapshot.
const SNAPSHOT_DEPTH: i64 = 100;
/// Outbound messages buffered per connection; a client that falls further
/// behind is disconnected.
const OUTBOUND_BUFFER: usize = 1024;

#[derive(Debug, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Op {
    Subscribe,
    Unsubscribe,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "lowercase")]
enum Channel {
    Book,
    Trades,
}

impl Channel {
    fn name(self) -> &'static str {
        match self {
            Self::Book => "book",
            Self::Trades => "trades",
        }
    }
}

#[derive(Debug, Deserialize)]
struct Request {
    op: Op,
    channel: Channel,
    market: String,
}

/// Upgrades to a WebSocket session.
pub async fn handler(ws: WebSocketUpgrade, State(state): State<AppState>) -> Response {
    ws.max_message_size(4096)
        .on_upgrade(move |socket| session(socket, state))
}

fn text(v: serde_json::Value) -> Message {
    Message::Text(Utf8Bytes::from(v.to_string()))
}

fn error(code: &str, message: impl Into<String>) -> Message {
    text(serde_json::json!({ "type": "error", "code": code, "message": message.into() }))
}

async fn session(socket: WebSocket, state: AppState) {
    metrics::gauge!(telemetry::WS_CONNECTIONS).increment(1.0);
    let (mut sink, mut stream) = socket.split();
    let (out_tx, mut out_rx) = mpsc::channel::<Message>(OUTBOUND_BUFFER);

    let writer = tokio::spawn(async move {
        while let Some(msg) = out_rx.recv().await {
            if sink.send(msg).await.is_err() {
                break;
            }
        }
    });

    let mut subs: HashMap<(Channel, String), JoinHandle<()>> = HashMap::new();
    let mut ping = tokio::time::interval(Duration::from_secs(30));
    loop {
        tokio::select! {
            incoming = stream.next() => {
                let Some(Ok(msg)) = incoming else { break };
                let reply = match msg {
                    Message::Text(t) => handle_request(&state, &out_tx, &mut subs, t.as_str()).await,
                    Message::Close(_) => break,
                    // Pings are answered by the protocol layer.
                    _ => None,
                };
                if let Some(reply) = reply {
                    if out_tx.try_send(reply).is_err() {
                        break;
                    }
                }
            }
            _ = ping.tick() => {
                if out_tx.try_send(Message::Ping(Default::default())).is_err() {
                    break;
                }
            }
            () = out_tx.closed() => break,
        }
    }
    for (_, task) in subs {
        task.abort();
    }
    writer.abort();
    metrics::gauge!(telemetry::WS_CONNECTIONS).decrement(1.0);
}

async fn handle_request(
    state: &AppState,
    out: &mpsc::Sender<Message>,
    subs: &mut HashMap<(Channel, String), JoinHandle<()>>,
    raw: &str,
) -> Option<Message> {
    let req: Request = match serde_json::from_str(raw) {
        Ok(r) => r,
        Err(e) => return Some(error("bad_request", format!("invalid request: {e}"))),
    };
    let market = match address(&req.market, "market") {
        Ok(m) => m,
        Err(e) => return Some(error("bad_request", e.to_string())),
    };
    let key = (req.channel, market.clone());
    let ack = |kind: &str| {
        text(serde_json::json!({ "type": kind, "channel": req.channel.name(), "market": market }))
    };
    match req.op {
        Op::Unsubscribe => {
            if let Some(task) = subs.remove(&key) {
                task.abort();
            }
            Some(ack("unsubscribed"))
        }
        Op::Subscribe => {
            subs.retain(|_, task| !task.is_finished());
            if subs.contains_key(&key) {
                return Some(ack("subscribed"));
            }
            if subs.len() >= MAX_SUBSCRIPTIONS {
                return Some(error(
                    "bad_request",
                    format!("at most {MAX_SUBSCRIPTIONS} subscriptions"),
                ));
            }
            match state.markets.units(&state.pool, &market).await {
                Ok(Some(_)) => {}
                Ok(None) => return Some(error("not_found", format!("market {market} not found"))),
                Err(e) => {
                    tracing::error!(error = %e, "subscribe failed");
                    return Some(error("internal", "internal error"));
                }
            }
            let rx = match state.feed.subscribe(&market).await {
                Ok(rx) => rx,
                Err(e) => {
                    tracing::error!(error = %e, "subscribe failed");
                    return Some(error("internal", "internal error"));
                }
            };
            if out.try_send(ack("subscribed")).is_err() {
                return None;
            }
            let task = tokio::spawn(forward(state.clone(), req.channel, market, rx, out.clone()));
            subs.insert(key, task);
            None
        }
    }
}

async fn forward(
    state: AppState,
    channel: Channel,
    market: String,
    mut rx: broadcast::Receiver<crate::feed::FeedItem>,
    out: mpsc::Sender<Message>,
) {
    // Snapshot after subscribing; skip deltas it already includes.
    let mut min_seq = 0;
    if channel == Channel::Book {
        match book_snapshot(&state, &market, SNAPSHOT_DEPTH).await {
            Ok(book) => {
                min_seq = book.seq;
                let mut v = serde_json::to_value(&book).unwrap_or_default();
                if let Some(obj) = v.as_object_mut() {
                    obj.insert("type".into(), "book_snapshot".into());
                }
                if out.send(text(v)).await.is_err() {
                    return;
                }
            }
            Err(e) => {
                let _ = out.send(error("internal", e.to_string())).await;
                return;
            }
        }
    }
    let wanted = match channel {
        Channel::Book => Kind::Book,
        Channel::Trades => Kind::Trade,
    };
    loop {
        match rx.recv().await {
            Ok(item) if item.kind == wanted && !(wanted == Kind::Book && item.seq <= min_seq) => {
                metrics::counter!(telemetry::WS_MESSAGES, "channel" => channel.name()).increment(1);
                // A full outbound buffer means a stalled client: close it.
                if out
                    .try_send(Message::Text(Utf8Bytes::from(item.json.as_ref())))
                    .is_err()
                {
                    return;
                }
            }
            Ok(_) => {}
            Err(broadcast::error::RecvError::Lagged(n)) => {
                debug!(market, missed = n, "subscriber lagged");
                let _ = out
                    .send(error(
                        "lagged",
                        format!("missed {n} {} messages; resubscribe", channel.name()),
                    ))
                    .await;
                return;
            }
            Err(broadcast::error::RecvError::Closed) => return,
        }
    }
}
