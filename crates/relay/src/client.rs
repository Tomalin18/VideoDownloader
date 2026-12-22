//! Host side of the tunnel: keeps a connection to the relay and forwards each
//! phone request to the local engine as its trusted HTTPS proxy.

use bytes::Bytes;
use futures_util::{SinkExt, StreamExt};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;
use tokio::sync::{mpsc, Notify, Semaphore};
use tokio::task::AbortHandle;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::http::HeaderValue;
use tokio_tungstenite::tungstenite::Message;

use crate::frame::{self, RequestHead, ResponseHead, Welcome};

#[derive(Debug, Clone)]
pub struct Config {
    /// Relay URL, e.g. `https://relay.example.com`.
    pub server: String,
    /// 64 hex characters; identifies this host. Keep private.
    pub secret: String,
    pub access: Option<String>,
    /// Pro license (`VDL1.…`).
    pub license: Option<String>,
    /// Engine port on 127.0.0.1.
    pub local_port: u16,
    /// Initial per-stream send budget in bytes; `None` uses [`frame::WINDOW_SIZE`].
    /// Only the benchmark harness sets this, to sweep window sizes.
    pub window: Option<usize>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(tag = "state", content = "detail", rename_all = "snake_case")]
pub enum Status {
    Connecting,
    Online(String),
    Offline(String),
}

/// Running tunnel; stops when dropped.
pub struct Handle {
    stop: Arc<(AtomicBool, Notify)>,
    status: Arc<Mutex<Status>>,
    /// Window bytes currently reserved across active streams — every window, full
    /// and minimum (shared with the session); exposed for the benchmark to confirm
    /// the budget cap holds.
    reserved: Arc<AtomicUsize>,
    thread: Option<JoinHandle<()>>,
}

impl Handle {
    pub fn status(&self) -> Status {
        self.status.lock().unwrap().clone()
    }

    /// Window budget (bytes) reserved by active streams right now, counting every
    /// window (full and minimum). Never exceeds [`frame::WINDOW_BUDGET`]; a stream
    /// that arrives once the budget is spent is reset rather than served.
    pub fn reserved_window(&self) -> usize {
        self.reserved.load(Ordering::Relaxed)
    }
}

impl Drop for Handle {
    fn drop(&mut self) {
        self.stop.0.store(true, Ordering::SeqCst);
        self.stop.1.notify_waiters();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

pub fn spawn(config: Config) -> Handle {
    let stop = Arc::new((AtomicBool::new(false), Notify::new()));
    let status = Arc::new(Mutex::new(Status::Connecting));
    let reserved = Arc::new(AtomicUsize::new(0));
    let (thread_stop, thread_status, thread_reserved) = (stop.clone(), status.clone(), reserved.clone());
    let thread = std::thread::Builder::new().name("video-relay".into()).spawn(move || {
        let runtime = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build();
        let Ok(runtime) = runtime else {
            *thread_status.lock().unwrap() = Status::Offline("runtime".into());
            return;
        };
        runtime.block_on(keep_connected(config, thread_stop, thread_status, thread_reserved));
    }).expect("relay thread");
    Handle { stop, status, reserved, thread: Some(thread) }
}

async fn keep_connected(config: Config, stop: Arc<(AtomicBool, Notify)>, status: Arc<Mutex<Status>>,
                        reserved: Arc<AtomicUsize>) {
    let mut delay = 1;
    while !stop.0.load(Ordering::SeqCst) {
        *status.lock().unwrap() = Status::Connecting;
        let stopped = stop.1.notified();
        let result = tokio::select! {
            result = session(&config, &status, &reserved) => result,
            _ = stopped => return,
        };
        if let Err(detail) = result {
            *status.lock().unwrap() = Status::Offline(detail);
        } else {
            delay = 1;
        }
        let stopped = stop.1.notified();
        tokio::select! {
            _ = tokio::time::sleep(Duration::from_secs(delay)) => {}
            _ = stopped => return,
        }
        delay = (delay * 2).min(30);
    }
}

enum Local {
    /// Collecting the (small) request body.
    Receiving(RequestHead, Vec<u8>),
    Running(Arc<Semaphore>, AbortHandle),
}

type Streams = Arc<Mutex<HashMap<u32, Local>>>;

async fn session(config: &Config, status: &Mutex<Status>, reserved: &Arc<AtomicUsize>) -> Result<(), String> {
    let url = config.server.trim_end_matches('/').replacen("https://", "wss://", 1).replacen("http://", "ws://", 1);
    let mut request = format!("{url}{}", frame::TUNNEL_PATH).into_client_request().map_err(|_| "relay_url_invalid")?;
    let auth = HeaderValue::from_str(&format!("Bearer {}", config.secret)).map_err(|_| "relay_secret_invalid")?;
    request.headers_mut().insert("authorization", auth);
    if let Some(license) = &config.license {
        request.headers_mut().insert(frame::LICENSE_HEADER, HeaderValue::from_str(license.trim()).map_err(|_| "license_invalid")?);
    }
    if let Some(access) = &config.access {
        request.headers_mut().insert(frame::ACCESS_HEADER, HeaderValue::from_str(access).map_err(|_| "relay_access_invalid")?);
    }
    let connect = tokio_tungstenite::connect_async(request);
    let (socket, _) = tokio::time::timeout(Duration::from_secs(15), connect).await
        .map_err(|_| "relay_timeout".to_string())?
        .map_err(|e| match e {
            // The relay answers the handshake with a code when it refuses the host.
            tokio_tungstenite::tungstenite::Error::Http(response) => match response.status().as_u16() {
                401 => "relay_secret_invalid".to_string(),
                402 => String::from_utf8_lossy(response.body().as_deref().unwrap_or(b"license_required")).trim().to_string(),
                403 => "license_invalid".to_string(),
                status => format!("relay_unreachable: HTTP {status}"),
            },
            e => format!("relay_unreachable: {e}"),
        })?;
    let (mut sink, mut incoming) = socket.split();
    let welcome = match incoming.next().await {
        Some(Ok(Message::Text(text))) => serde_json::from_str::<Welcome>(&text).map_err(|_| "relay_protocol")?,
        _ => return Err("relay_protocol".into()),
    };
    *status.lock().unwrap() = Status::Online(welcome.origin);

    let (out, mut queue) = mpsc::unbounded_channel::<Message>();
    let writer = tokio::spawn(async move {
        while let Some(message) = queue.recv().await {
            if sink.send(message).await.is_err() {
                break;
            }
        }
    });
    let client = reqwest::Client::builder().no_proxy().redirect(reqwest::redirect::Policy::none())
        .build().map_err(|_| "client")?;
    let streams: Streams = Arc::new(Mutex::new(HashMap::new()));

    let result = loop {
        let message = match tokio::time::timeout(Duration::from_secs(60), incoming.next()).await {
            Ok(Some(Ok(message))) => message,
            Ok(Some(Err(e))) => break Err(format!("relay_lost: {e}")),
            Ok(None) => break Err("relay_lost".into()),
            Err(_) => break Err("relay_timeout".into()),
        };
        let bytes = match message {
            Message::Binary(bytes) => bytes,
            Message::Close(_) => break Err("relay_closed".into()),
            _ => continue,
        };
        let Some((stream, kind, payload)) = frame::decode(&bytes) else { break Err("relay_protocol".into()) };
        let mut map = streams.lock().unwrap();
        match kind {
            frame::HEAD => {
                if let Ok(head) = serde_json::from_slice::<RequestHead>(payload) {
                    map.insert(stream, Local::Receiving(head, Vec::new()));
                }
            }
            frame::DATA => {
                if let Some(Local::Receiving(_, body)) = map.get_mut(&stream) {
                    body.extend_from_slice(payload);
                    if body.len() > frame::MAX_REQUEST_BODY {
                        map.remove(&stream);
                        let _ = out.send(Message::Binary(frame::encode(stream, frame::RESET, &[]).into()));
                    }
                }
            }
            frame::END => {
                if let Some(Local::Receiving(head, body)) = map.remove(&stream) {
                    // The benchmark pins the window and bypasses the budget; a real
                    // stream draws its window from the shared budget, which charges
                    // every window (full or minimum) so the reserved total never
                    // exceeds WINDOW_BUDGET. If the budget is already spent the
                    // stream is reset rather than pushing the per-host total over
                    // the cap.
                    let granted = match config.window {
                        Some(window) => Some((window, None)),
                        None => WindowReservation::acquire(reserved).map(|(window, guard)| (window, Some(guard))),
                    };
                    match granted {
                        Some((window, reservation)) => {
                            let credit = Arc::new(Semaphore::new(window));
                            let task = tokio::spawn(forward(client.clone(), config.local_port, stream, head, body,
                                credit.clone(), out.clone(), streams.clone(), reservation));
                            map.insert(stream, Local::Running(credit, task.abort_handle()));
                        }
                        None => {
                            let _ = out.send(Message::Binary(frame::encode(stream, frame::RESET, &[]).into()));
                        }
                    }
                }
            }
            frame::WINDOW => {
                if let (Some(Local::Running(credit, _)), Ok(raw)) = (map.get(&stream), <[u8; 4]>::try_from(payload)) {
                    credit.add_permits(u32::from_be_bytes(raw) as usize);
                }
            }
            frame::RESET => {
                if let Some(Local::Running(_, task)) = map.remove(&stream) {
                    task.abort();
                }
            }
            _ => {}
        }
    };
    for (_, local) in streams.lock().unwrap().drain() {
        if let Local::Running(_, task) = local {
            task.abort();
        }
    }
    drop(out);
    writer.abort();
    result
}

/// Releases a stream's window budget reservation when dropped — on normal
/// completion of `forward` or when its task is aborted (RESET or shutdown).
struct WindowReservation {
    reserved: Arc<AtomicUsize>,
    amount: usize,
}

impl WindowReservation {
    /// Atomically draws this stream's window from the shared budget: the full
    /// [`frame::WINDOW_SIZE`] when it still fits, else [`frame::MIN_WINDOW`] when
    /// that fits, else `None` — the budget is spent and the caller resets the
    /// stream. Every granted window is charged, so `reserved` never exceeds
    /// [`frame::WINDOW_BUDGET`] even when many streams open at once (the
    /// compare-exchange loop makes the check-and-charge one atomic step).
    fn acquire(reserved: &Arc<AtomicUsize>) -> Option<(usize, Self)> {
        let mut current = reserved.load(Ordering::Relaxed);
        loop {
            let amount = frame::window_for(current);
            if amount == 0 {
                return None;
            }
            match reserved.compare_exchange_weak(current, current + amount, Ordering::AcqRel, Ordering::Relaxed) {
                Ok(_) => return Some((amount, Self { reserved: reserved.clone(), amount })),
                Err(observed) => current = observed,
            }
        }
    }
}

impl Drop for WindowReservation {
    fn drop(&mut self) {
        self.reserved.fetch_sub(self.amount, Ordering::Relaxed);
    }
}

#[allow(clippy::too_many_arguments)]
async fn forward(client: reqwest::Client, port: u16, stream: u32, head: RequestHead, body: Vec<u8>,
                 credit: Arc<Semaphore>, out: mpsc::UnboundedSender<Message>, streams: Streams,
                 _reservation: Option<WindowReservation>) {
    let send = |kind: u8, payload: &[u8]| {
        let _ = out.send(Message::Binary(frame::encode(stream, kind, payload).into()));
    };
    let finished = relay_response(&client, port, &head, body, &credit, &send).await;
    send(if finished { frame::END } else { frame::RESET }, &[]);
    streams.lock().unwrap().remove(&stream);
}

async fn relay_response(client: &reqwest::Client, port: u16, head: &RequestHead, body: Vec<u8>,
                        credit: &Semaphore, send: &impl Fn(u8, &[u8])) -> bool {
    let Ok(method) = reqwest::Method::from_bytes(head.method.as_bytes()) else { return false };
    let mut request = client.request(method, format!("http://127.0.0.1:{port}{}", head.uri));
    for (name, value) in &head.headers {
        if !frame::hop_by_hop(name) && !name.eq_ignore_ascii_case("content-length") {
            request = request.header(name.as_str(), value.as_slice());
        }
    }
    // The engine trusts this header only from its loopback proxy, which is us.
    request = request.header("x-forwarded-proto", "https");
    if !body.is_empty() {
        request = request.body(body);
    }
    let Ok(mut response) = request.send().await else { return false };
    let headers = response.headers().iter()
        .filter(|(name, _)| !frame::hop_by_hop(name.as_str()))
        .map(|(name, value)| (name.as_str().to_string(), value.as_bytes().to_vec()))
        .collect();
    let head = ResponseHead { status: response.status().as_u16(), headers };
    send(frame::HEAD, &serde_json::to_vec(&head).unwrap_or_default());
    loop {
        let chunk: Bytes = match response.chunk().await {
            Ok(Some(chunk)) => chunk,
            Ok(None) => return true,
            Err(_) => return false,
        };
        for piece in chunk.chunks(frame::CHUNK) {
            let Ok(permit) = credit.acquire_many(piece.len() as u32).await else { return false };
            permit.forget();
            send(frame::DATA, piece);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Driving the reservation directly: it charges the budget on acquire and
    /// returns it on drop. Removing the `fetch_sub` in `Drop` leaves the budget
    /// charged and turns this red (the mutation check the review asked for).
    #[test]
    fn reservation_returns_its_budget_on_drop() {
        let reserved = Arc::new(AtomicUsize::new(0));
        let (amount, guard) = WindowReservation::acquire(&reserved).expect("budget available");
        assert_eq!(amount, frame::WINDOW_SIZE as usize);
        assert_eq!(reserved.load(Ordering::Relaxed), amount);
        drop(guard);
        assert_eq!(reserved.load(Ordering::Relaxed), 0, "dropping the reservation must return its budget");
    }

    /// Every window is charged to the one budget, so no sequence of grants pushes
    /// the reserved total past the cap; once it is spent, the next stream gets
    /// nothing (it would be reset). Dropping every reservation frees the budget.
    #[test]
    fn all_windows_share_one_capped_budget() {
        let reserved = Arc::new(AtomicUsize::new(0));
        let mut guards = Vec::new();
        while let Some((amount, guard)) = WindowReservation::acquire(&reserved) {
            assert!(amount >= frame::MIN_WINDOW as usize);
            assert!(reserved.load(Ordering::Relaxed) <= frame::WINDOW_BUDGET,
                "a grant pushed the reserved total over the budget");
            guards.push(guard);
        }
        assert_eq!(reserved.load(Ordering::Relaxed), frame::WINDOW_BUDGET,
            "the budget is fully reserved at the cap, never above it");
        assert!(WindowReservation::acquire(&reserved).is_none(), "a spent budget grants no window");
        guards.clear(); // drop every reservation
        assert_eq!(reserved.load(Ordering::Relaxed), 0, "releasing every stream frees the whole budget");
    }

    /// The reservation lives inside the spawned `forward` task; aborting that task
    /// (RESET or shutdown) drops the reservation and frees its budget.
    #[tokio::test]
    async fn aborting_a_stream_task_frees_its_budget() {
        let reserved = Arc::new(AtomicUsize::new(0));
        let (amount, guard) = WindowReservation::acquire(&reserved).expect("budget available");
        let task = tokio::spawn(async move {
            let _reservation = guard; // held for the task's lifetime, like forward()
            tokio::time::sleep(Duration::from_secs(3600)).await;
        });
        tokio::task::yield_now().await;
        assert_eq!(reserved.load(Ordering::Relaxed), amount);
        task.abort();
        let _ = task.await;
        assert_eq!(reserved.load(Ordering::Relaxed), 0, "aborting the task drops the reservation and frees budget");
    }
}

/// Asks the relay for the current license (renewal, or restore on a new computer).
pub async fn refresh_license(server: &str, license: &str) -> Result<String, String> {
    let client = reqwest::Client::builder().timeout(Duration::from_secs(20)).build().map_err(|_| "client")?;
    let response = client.post(format!("{}/billing/refresh", server.trim_end_matches('/')))
        .json(&serde_json::json!({ "license": license.trim() }))
        .send().await.map_err(|_| "relay_unreachable".to_string())?;
    let status = response.status().as_u16();
    let body: serde_json::Value = response.json().await.unwrap_or_default();
    match (status, body["license"].as_str()) {
        (200, Some(token)) => Ok(token.to_string()),
        _ => Err(body["error"].as_str().unwrap_or("relay_unreachable").to_string()),
    }
}
