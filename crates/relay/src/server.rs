//! Relay server. Runs behind a TLS terminator that holds a wildcard
//! certificate for `*.<domain>` (see `docs/RELAY.md`).

use axum::body::{Body, Bytes};
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{FromRequestParts, Request, State};
use axum::http::{header, HeaderMap, HeaderName, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::any;
use axum::Router;
use futures_util::{SinkExt, Stream, StreamExt};
use std::collections::HashMap;
use std::pin::Pin;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};
use std::time::Duration;
use tokio::sync::{mpsc, oneshot};

use crate::frame::{self, RequestHead, ResponseHead, Welcome};

/// Streams one host may have open at once.
const MAX_STREAMS: usize = 256;
const HEAD_TIMEOUT: Duration = Duration::from_secs(60);
const PING_EVERY: Duration = Duration::from_secs(20);

#[derive(Debug, Clone)]
pub struct Config {
    /// Relay domain, e.g. `relay.example.com`; hosts are `<id>.relay.example.com`.
    pub domain: String,
    /// Optional key hosts must present (until accounts exist).
    pub access: Option<String>,
    /// Scheme phones use, normally `https` (`http` only for local tests).
    pub scheme: String,
}

struct Relay {
    config: Config,
    hosts: Mutex<HashMap<String, Arc<Tunnel>>>,
}

struct Pending {
    head: Option<oneshot::Sender<ResponseHead>>,
    body: mpsc::UnboundedSender<Result<Bytes, std::io::Error>>,
}

struct Tunnel {
    out: mpsc::UnboundedSender<Message>,
    streams: Mutex<HashMap<u32, Pending>>,
    next: AtomicU32,
}

impl Tunnel {
    fn send(&self, stream: u32, kind: u8, payload: &[u8]) {
        let _ = self.out.send(Message::Binary(frame::encode(stream, kind, payload).into()));
    }

    /// Fails every open stream (tunnel closed or replaced).
    fn fail_all(&self) {
        for (_, pending) in self.streams.lock().unwrap().drain() {
            let _ = pending.body.send(Err(std::io::Error::other("host disconnected")));
        }
    }
}

pub fn router(config: Config) -> Router {
    let relay = Arc::new(Relay { config, hosts: Mutex::new(HashMap::new()) });
    Router::new().fallback(any(entry)).with_state(relay)
}

/// Number of connected hosts (for health output).
fn online(relay: &Relay) -> usize {
    relay.hosts.lock().unwrap().len()
}

async fn entry(State(relay): State<Arc<Relay>>, request: Request) -> Response {
    let host = request.headers().get(header::HOST).and_then(|v| v.to_str().ok()).unwrap_or("").to_ascii_lowercase();
    // Ignore a port (only present when the relay is reached directly, e.g. in tests).
    let host = match host.rsplit_once(':') {
        Some((name, port)) if port.bytes().all(|b| b.is_ascii_digit()) => name.to_string(),
        _ => host,
    };
    let domain = &relay.config.domain;
    if host == *domain {
        if request.uri().path() == frame::TUNNEL_PATH {
            return connect(relay, request).await;
        }
        if request.uri().path() == "/healthz" {
            return format!("ok {}\n", online(&relay)).into_response();
        }
        return (StatusCode::NOT_FOUND, "VideoDownloader relay\n").into_response();
    }
    match host.strip_suffix(domain.as_str()).and_then(|rest| rest.strip_suffix('.')) {
        Some(id) if !id.is_empty() && !id.contains('.') => proxy(relay, id.to_string(), request).await,
        _ => (StatusCode::NOT_FOUND, "unknown host\n").into_response(),
    }
}

async fn connect(relay: Arc<Relay>, request: Request) -> Response {
    let headers = request.headers();
    let secret = headers.get(header::AUTHORIZATION).and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer ")).unwrap_or("").to_string();
    if !frame::valid_secret(&secret) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    if let Some(access) = &relay.config.access {
        let given = headers.get(frame::ACCESS_HEADER).and_then(|v| v.to_str().ok()).unwrap_or("");
        if given.as_bytes() != access.as_bytes() {
            return StatusCode::FORBIDDEN.into_response();
        }
    }
    let (mut parts, _) = request.into_parts();
    let upgrade = match WebSocketUpgrade::from_request_parts(&mut parts, &()).await {
        Ok(upgrade) => upgrade,
        Err(rejection) => return rejection.into_response(),
    };
    let id = frame::host_id(&secret);
    upgrade.max_message_size(frame::CHUNK + 4096 + 64 * 1024)
        .on_upgrade(move |socket| serve_tunnel(relay, id, socket))
}

async fn serve_tunnel(relay: Arc<Relay>, id: String, socket: WebSocket) {
    let (mut sink, mut incoming) = socket.split();
    let (out, mut queue) = mpsc::unbounded_channel::<Message>();
    let tunnel = Arc::new(Tunnel { out, streams: Mutex::new(HashMap::new()), next: AtomicU32::new(1) });
    let origin = format!("{}://{id}.{}", relay.config.scheme, relay.config.domain);
    let welcome = serde_json::to_string(&Welcome { origin }).unwrap_or_default();
    if sink.send(Message::Text(welcome.into())).await.is_err() {
        return;
    }
    // A host reconnecting replaces its previous tunnel.
    if let Some(previous) = relay.hosts.lock().unwrap().insert(id.clone(), tunnel.clone()) {
        previous.fail_all();
        let _ = previous.out.send(Message::Close(None));
    }

    let writer = tokio::spawn(async move {
        let mut ping = tokio::time::interval(PING_EVERY);
        loop {
            tokio::select! {
                message = queue.recv() => {
                    let Some(message) = message else { break };
                    let close = matches!(message, Message::Close(_));
                    if sink.send(message).await.is_err() || close {
                        break;
                    }
                }
                _ = ping.tick() => {
                    if sink.send(Message::Ping(Bytes::new())).await.is_err() {
                        break;
                    }
                }
            }
        }
    });

    while let Ok(Some(Ok(message))) = tokio::time::timeout(PING_EVERY * 3, incoming.next()).await {
        let Message::Binary(bytes) = message else {
            if matches!(message, Message::Close(_)) { break }
            continue;
        };
        let Some((stream, kind, payload)) = frame::decode(&bytes) else { break };
        let mut streams = tunnel.streams.lock().unwrap();
        match kind {
            frame::HEAD => {
                let head = serde_json::from_slice::<ResponseHead>(payload);
                if let (Ok(head), Some(sender)) = (head, streams.get_mut(&stream).and_then(|p| p.head.take())) {
                    let _ = sender.send(head);
                }
            }
            frame::DATA => {
                if let Some(pending) = streams.get(&stream) {
                    let _ = pending.body.send(Ok(Bytes::copy_from_slice(payload)));
                }
            }
            frame::END => {
                streams.remove(&stream);
            }
            frame::RESET => {
                if let Some(pending) = streams.remove(&stream) {
                    let _ = pending.body.send(Err(std::io::Error::other("reset by host")));
                }
            }
            _ => {}
        }
    }

    {
        let mut hosts = relay.hosts.lock().unwrap();
        if hosts.get(&id).is_some_and(|current| Arc::ptr_eq(current, &tunnel)) {
            hosts.remove(&id);
        }
    }
    tunnel.fail_all();
    let _ = tunnel.out.send(Message::Close(None));
    let _ = writer.await;
}

fn offline() -> Response {
    let page = "<!doctype html><meta charset=utf-8><meta name=viewport content='width=device-width'>\
        <title>主機離線</title><body style='font:16px system-ui;background:#09090b;color:#e4e4e7;\
        display:grid;place-items:center;height:90vh;text-align:center'><div><h1>主機目前離線</h1>\
        <p>請確認家裡的電腦已開機並開啟 VideoDownloader。</p></div>";
    (StatusCode::BAD_GATEWAY, [(header::CONTENT_TYPE, "text/html; charset=utf-8"), (header::CACHE_CONTROL, "no-store")], page)
        .into_response()
}

fn forwarded_headers(headers: &HeaderMap) -> Vec<(String, Vec<u8>)> {
    headers.iter()
        .filter(|(name, _)| {
            let name = name.as_str();
            !frame::hop_by_hop(name) && !name.starts_with("x-forwarded-") && name != "forwarded" && name != "content-length"
        })
        .map(|(name, value)| (name.as_str().to_string(), value.as_bytes().to_vec()))
        .collect()
}

async fn proxy(relay: Arc<Relay>, id: String, request: Request) -> Response {
    let Some(tunnel) = relay.hosts.lock().unwrap().get(&id).cloned() else {
        return offline();
    };
    let (head_tx, head_rx) = oneshot::channel();
    let (body_tx, body_rx) = mpsc::unbounded_channel();
    let stream = tunnel.next.fetch_add(1, Ordering::Relaxed);
    {
        let mut streams = tunnel.streams.lock().unwrap();
        if streams.len() >= MAX_STREAMS {
            return StatusCode::SERVICE_UNAVAILABLE.into_response();
        }
        streams.insert(stream, Pending { head: Some(head_tx), body: body_tx });
    }
    let guard = StreamGuard { tunnel: tunnel.clone(), stream };

    let (parts, body) = request.into_parts();
    let head = RequestHead {
        method: parts.method.to_string(),
        uri: parts.uri.path_and_query().map(|p| p.as_str()).unwrap_or("/").to_string(),
        headers: forwarded_headers(&parts.headers),
    };
    tunnel.send(stream, frame::HEAD, &serde_json::to_vec(&head).unwrap_or_default());
    let pump = tunnel.clone();
    tokio::spawn(async move {
        let mut data = body.into_data_stream();
        let mut total = 0;
        while let Some(chunk) = data.next().await {
            let Ok(chunk) = chunk else {
                pump.send(stream, frame::RESET, &[]);
                return;
            };
            total += chunk.len();
            if total > frame::MAX_REQUEST_BODY {
                pump.send(stream, frame::RESET, &[]);
                return;
            }
            for piece in chunk.chunks(frame::CHUNK) {
                pump.send(stream, frame::DATA, piece);
            }
        }
        pump.send(stream, frame::END, &[]);
    });

    let head = match tokio::time::timeout(HEAD_TIMEOUT, head_rx).await {
        Ok(Ok(head)) => head,
        Ok(Err(_)) => return offline(),
        Err(_) => return StatusCode::GATEWAY_TIMEOUT.into_response(),
    };
    let mut response = Response::new(Body::from_stream(Forward { body: body_rx, guard }));
    *response.status_mut() = StatusCode::from_u16(head.status).unwrap_or(StatusCode::BAD_GATEWAY);
    for (name, value) in head.headers {
        if frame::hop_by_hop(&name) {
            continue;
        }
        if let (Ok(name), Ok(value)) = (HeaderName::from_bytes(name.as_bytes()), HeaderValue::from_bytes(&value)) {
            response.headers_mut().append(name, value);
        }
    }
    response
}

/// Resets the stream on the host when the phone goes away early.
struct StreamGuard {
    tunnel: Arc<Tunnel>,
    stream: u32,
}

impl Drop for StreamGuard {
    fn drop(&mut self) {
        if self.tunnel.streams.lock().unwrap().remove(&self.stream).is_some() {
            self.tunnel.send(self.stream, frame::RESET, &[]);
        }
    }
}

/// Response body: hands bytes to the phone and returns credit to the host.
struct Forward {
    body: mpsc::UnboundedReceiver<Result<Bytes, std::io::Error>>,
    guard: StreamGuard,
}

impl Stream for Forward {
    type Item = Result<Bytes, std::io::Error>;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        let polled = self.body.poll_recv(cx);
        if let Poll::Ready(Some(Ok(chunk))) = &polled {
            let credit = u32::try_from(chunk.len()).unwrap_or(u32::MAX);
            self.guard.tunnel.send(self.guard.stream, frame::WINDOW, &credit.to_be_bytes());
        }
        polled
    }
}
