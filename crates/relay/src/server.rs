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
use crate::license::{self, License, Signer};
use crate::store::Store;
use crate::billing;

/// Streams one host may have open at once.
const MAX_STREAMS: usize = 256;
const HEAD_TIMEOUT: Duration = Duration::from_secs(60);
const PING_EVERY: Duration = Duration::from_secs(20);

#[derive(Clone, Default)]
pub struct Config {
    /// Relay domain, e.g. `relay.example.com`; hosts are `<id>.relay.example.com`.
    pub domain: String,
    /// Key for staff / beta hosts; lets a host in without a license.
    pub access: Option<String>,
    /// Scheme phones use, normally `https` (`http` only for local tests).
    pub scheme: String,
    /// Base64 PKCS#8 Ed25519 key. When set, hosts need a Pro license.
    pub license_key: Option<String>,
    /// JSON file for accounts and traffic.
    pub data: Option<std::path::PathBuf>,
    /// Stripe webhook signing secret (`whsec_…`).
    pub stripe_secret: Option<String>,
    /// Stripe Payment Link for Pro and customer portal URL.
    pub payment_link: Option<String>,
    pub portal_url: Option<String>,
}

struct Relay {
    config: Config,
    hosts: Mutex<HashMap<String, Arc<Tunnel>>>,
    signer: Option<Signer>,
    store: Store,
}

struct Pending {
    head: Option<oneshot::Sender<ResponseHead>>,
    body: mpsc::UnboundedSender<Result<Bytes, std::io::Error>>,
}

struct Tunnel {
    /// Paying account, when licenses are required.
    account: Option<License>,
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

/// Saves accounts and traffic (call on shutdown).
pub struct Saver(Arc<Relay>);

impl Saver {
    pub fn save(&self) {
        self.0.store.flush();
    }
}

/// Builds the relay. Must be called inside a Tokio runtime (traffic is saved periodically).
pub fn router(config: Config) -> Router {
    build(config).0
}

pub fn build(config: Config) -> (Router, Saver) {
    let signer = config.license_key.as_deref().map(|key| Signer::from_base64(key).expect("valid RELAY_LICENSE_KEY"));
    let store = Store::open(config.data.clone());
    let relay = Arc::new(Relay { config, hosts: Mutex::new(HashMap::new()), signer, store });
    let saver = relay.clone();
    tokio::spawn(async move {
        loop {
            tokio::time::sleep(Duration::from_secs(30)).await;
            let saver = saver.clone();
            let _ = tokio::task::spawn_blocking(move || saver.store.flush()).await;
        }
    });
    (Router::new().fallback(any(entry)).with_state(relay.clone()), Saver(relay))
}

fn page(status: StatusCode, title: &str, body: &str) -> Response {
    let html = format!("<!doctype html><meta charset=utf-8><meta name=viewport content='width=device-width'>\
        <title>{title}</title><body style='font:16px system-ui;background:#09090b;color:#e4e4e7;\
        display:grid;place-items:center;min-height:90vh;text-align:center;padding:0 20px'><div><h1>{title}</h1>{body}</div>");
    (status, [(header::CONTENT_TYPE, "text/html; charset=utf-8"), (header::CACHE_CONTROL, "no-store")], html).into_response()
}

fn redirect(target: &Option<String>) -> Response {
    match target {
        Some(url) => (StatusCode::FOUND, [(header::LOCATION, url.clone())]).into_response(),
        None => StatusCode::NOT_FOUND.into_response(),
    }
}

/// Payment routes on the relay's own domain.
async fn billing_route(relay: Arc<Relay>, request: Request) -> Response {
    let now = license::now();
    let path = request.uri().path().to_string();
    let query = request.uri().query().unwrap_or("").to_string();
    match path.as_str() {
        "/billing/upgrade" => redirect(&relay.config.payment_link),
        "/billing/manage" => redirect(&relay.config.portal_url),
        "/billing/stripe" => {
            let Some(secret) = relay.config.stripe_secret.clone() else { return StatusCode::NOT_FOUND.into_response() };
            let signature = request.headers().get("stripe-signature").and_then(|v| v.to_str().ok()).unwrap_or("").to_string();
            let Ok(body) = axum::body::to_bytes(request.into_body(), 512 * 1024).await else {
                return StatusCode::PAYLOAD_TOO_LARGE.into_response();
            };
            if !billing::verify(&secret, &signature, &body, now) {
                return StatusCode::BAD_REQUEST.into_response();
            }
            let Ok(event) = serde_json::from_slice(&body) else { return StatusCode::BAD_REQUEST.into_response() };
            billing::apply(&relay.store, &event, now);
            relay.store.flush();
            StatusCode::OK.into_response()
        }
        "/billing/license" => {
            let session = query.split('&').find_map(|pair| pair.strip_prefix("session=")).unwrap_or("");
            let token = relay.signer.as_ref().zip(relay.store.session_account(session))
                .and_then(|(signer, account)| billing::issue(&relay.store, signer, &account, now));
            match token {
                Some(token) => page(StatusCode::OK, "感謝訂閱 Pro",
                    &format!("<p>在電腦的 Reelden 設定中貼上授權碼：</p>\
                        <textarea readonly rows=6 style='width:100%;max-width:520px;background:#131316;color:#f4f4f5;\
                        border:1px solid #27272a;border-radius:12px;padding:12px;font:13px ui-monospace,monospace'>{token}</textarea>\
                        <p style='color:#a1a1aa'>授權會自動續期；換新電腦時貼上同一組授權碼即可。</p>")),
                None => page(StatusCode::ACCEPTED, "付款處理中", "<p>請稍候幾秒後重新整理此頁。</p>"),
            }
        }
        "/billing/refresh" => {
            let Ok(body) = axum::body::to_bytes(request.into_body(), 16 * 1024).await else {
                return StatusCode::PAYLOAD_TOO_LARGE.into_response();
            };
            let given: serde_json::Value = serde_json::from_slice(&body).unwrap_or_default();
            let Some(signer) = &relay.signer else { return StatusCode::NOT_FOUND.into_response() };
            // An expired but genuine license may renew; only the signature is checked here.
            let account = given["license"].as_str().and_then(|token| {
                match license::verify(&signer.public_key(), token, now) {
                    Ok(found) => Some(found.id),
                    Err(license::Invalid::Expired) => license::peek(token).map(|found| found.id),
                    Err(_) => None,
                }
            });
            let Some(account) = account else {
                return (StatusCode::FORBIDDEN, axum::Json(serde_json::json!({"error": "license_invalid"}))).into_response();
            };
            match billing::issue(&relay.store, signer, &account, now) {
                Some(token) => axum::Json(serde_json::json!({
                    "license": token,
                    "used_bytes": relay.store.usage(&account, now),
                })).into_response(),
                None => (StatusCode::PAYMENT_REQUIRED, axum::Json(serde_json::json!({"error": "license_expired"}))).into_response(),
            }
        }
        _ => StatusCode::NOT_FOUND.into_response(),
    }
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
        if request.uri().path().starts_with("/billing/") {
            return billing_route(relay, request).await;
        }
        if request.uri().path() == "/healthz" {
            return format!("ok {}\n", online(&relay)).into_response();
        }
        return (StatusCode::NOT_FOUND, "Reelden relay\n").into_response();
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
    let staff = relay.config.access.as_ref().is_some_and(|access| {
        headers.get(frame::ACCESS_HEADER).and_then(|v| v.to_str().ok()).unwrap_or("").as_bytes() == access.as_bytes()
    });
    let mut account = None;
    if !staff {
        if let Some(signer) = &relay.signer {
            let token = headers.get(frame::LICENSE_HEADER).and_then(|v| v.to_str().ok()).unwrap_or("");
            if token.is_empty() {
                return (StatusCode::PAYMENT_REQUIRED, "license_required").into_response();
            }
            match license::verify(&signer.public_key(), token, license::now()) {
                Ok(found) if !relay.store.revoked(&found.id) => account = Some(found),
                Ok(_) | Err(license::Invalid::Expired) => return (StatusCode::PAYMENT_REQUIRED, "license_expired").into_response(),
                Err(_) => return (StatusCode::FORBIDDEN, "license_invalid").into_response(),
            }
        } else if relay.config.access.is_some() {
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
        .on_upgrade(move |socket| serve_tunnel(relay, id, account, socket))
}

async fn serve_tunnel(relay: Arc<Relay>, id: String, account: Option<License>, socket: WebSocket) {
    let (mut sink, mut incoming) = socket.split();
    let (out, mut queue) = mpsc::unbounded_channel::<Message>();
    let tunnel = Arc::new(Tunnel { account, out, streams: Mutex::new(HashMap::new()), next: AtomicU32::new(1) });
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
        <p>請確認家裡的電腦已開機並開啟 Reelden。</p></div>";
    (StatusCode::BAD_GATEWAY, [(header::CONTENT_TYPE, "text/html; charset=utf-8"), (header::CACHE_CONTROL, "no-store")], page)
        .into_response()
}

fn forwarded_headers(headers: &HeaderMap) -> Vec<(String, Vec<u8>)> {
    headers.iter()
        .filter(|(name, _)| {
            let name = name.as_str();
            !frame::hop_by_hop(name) && !name.starts_with("x-forwarded-") && name != "forwarded"
                && name != "content-length" && name != frame::VIA_HEADER
        })
        .map(|(name, value)| (name.as_str().to_string(), value.as_bytes().to_vec()))
        .collect()
}

async fn proxy(relay: Arc<Relay>, id: String, request: Request) -> Response {
    let Some(tunnel) = relay.hosts.lock().unwrap().get(&id).cloned() else {
        return offline();
    };
    if let Some(account) = &tunnel.account {
        let now = license::now();
        if account.expires <= now || relay.store.revoked(&account.id) {
            return page(StatusCode::PAYMENT_REQUIRED, "方案已到期", "<p>請在電腦的 Reelden 續訂 Pro，或改用 Tailscale 連線。</p>");
        }
        if relay.store.usage(&account.id, now) >= account.quota_gb.saturating_mul(1_000_000_000) {
            return page(StatusCode::TOO_MANY_REQUESTS, "本月中繼流量已用完",
                "<p>下個月會自動恢復；同一個 Wi-Fi 或 Tailscale 連線不受影響。</p>");
        }
    }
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
    let mut response = Response::new(Body::from_stream(Forward {
        body: body_rx, guard, meter: tunnel.account.as_ref().map(|a| (relay.clone(), a.id.clone())),
    }));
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
    /// Counts traffic against the account's monthly quota.
    meter: Option<(Arc<Relay>, String)>,
}

impl Stream for Forward {
    type Item = Result<Bytes, std::io::Error>;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        let polled = self.body.poll_recv(cx);
        if let Poll::Ready(Some(Ok(chunk))) = &polled {
            let credit = u32::try_from(chunk.len()).unwrap_or(u32::MAX);
            self.guard.tunnel.send(self.guard.stream, frame::WINDOW, &credit.to_be_bytes());
            if let Some((relay, account)) = &self.meter {
                relay.store.add_usage(account, chunk.len() as u64, license::now());
            }
        }
        polled
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The relay must not let a phone's own `x-reelden-via` reach the host: it is
    /// stripped here, so only the relay client's own stamp survives. Header names
    /// are case-insensitive (HeaderMap normalises them), so a mixed-case variant is
    /// caught too. Removing the `name != frame::VIA_HEADER` clause turns this red.
    #[test]
    fn forwarded_headers_strip_the_relay_via_header() {
        let mut headers = HeaderMap::new();
        headers.insert(HeaderName::from_bytes(b"X-Reelden-Via").unwrap(), HeaderValue::from_static("relay"));
        headers.insert(header::COOKIE, HeaderValue::from_static("__Host-video-device=abc"));
        headers.insert(HeaderName::from_bytes(b"X-Forwarded-For").unwrap(), HeaderValue::from_static("1.2.3.4"));
        let forwarded = forwarded_headers(&headers);
        let names: Vec<&str> = forwarded.iter().map(|(name, _)| name.as_str()).collect();
        assert!(!names.contains(&frame::VIA_HEADER), "phone-supplied relay stamp must be stripped: {names:?}");
        assert!(!names.iter().any(|n| n.starts_with("x-forwarded-")), "forwarding headers must be stripped");
        assert!(names.contains(&"cookie"), "ordinary headers must pass through: {names:?}");
    }
}
