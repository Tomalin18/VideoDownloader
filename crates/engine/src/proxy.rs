//! A local filtering egress proxy that yt-dlp is pointed at (`--proxy`), so that
//! every request yt-dlp makes — including each redirect hop — is address-checked
//! by the engine, which yt-dlp's own in-process redirect following would
//! otherwise hide (see `net::safe_media_url` for the browser-detector path this
//! complements).
//!
//! It binds `127.0.0.1` on a random port and only serves local clients. For each
//! hop:
//!
//! * the destination host is **resolved once**, every resolved address must pass
//!   the public-address policy ([`net::is_global`]), and the connection is made to
//!   one of those **already-validated** addresses — never re-resolved — so a DNS
//!   rebinding answer (public at check time, internal at connect time) cannot slip
//!   through;
//! * only ports 80 and 443 are allowed;
//! * plain HTTP (absolute-form request) and HTTPS (`CONNECT` tunnel) are both
//!   handled; a `CONNECT` tunnel is byte-transparent, so TLS stays end-to-end and
//!   the proxy never sees the encrypted payload — it only authorises the host/port
//!   and connects to the validated IP.
//!
//! If the proxy cannot start, the download fails rather than falling back to a
//! direct connection (the caller treats a `None` from [`Proxy::start`] as fatal,
//! and yt-dlp is always launched with `--proxy`, so it has no un-filtered path).
//!
//! The policy (address check + resolver) is injected so every scenario —
//! loopback/link-local/metadata/private/CGNAT rejection, redirect hops, DNS
//! rebinding — is testable without real network or DNS.

use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{IpAddr, Shutdown, SocketAddr, TcpListener, TcpStream, ToSocketAddrs};
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::Duration;

/// Proxy-related environment variables that must not reach a spawned child. Both
/// cases are listed because the lower- and upper-case forms are distinct keys.
pub(crate) const PROXY_ENV_VARS: [&str; 8] = [
    "http_proxy", "HTTP_PROXY",
    "https_proxy", "HTTPS_PROXY",
    "no_proxy", "NO_PROXY",
    "all_proxy", "ALL_PROXY",
];

/// Removes every inherited proxy variable from `command`'s environment before it is
/// spawned. The download pipeline points yt-dlp at this filtering proxy with
/// `--proxy`, but an inherited `no_proxy`/`NO_PROXY` would make it ignore `--proxy`
/// and connect directly (defeating the SSRF filter), and an inherited
/// `http(s)_proxy`/`all_proxy` could steer a child at some other proxy. Media tools
/// (ffmpeg/ffprobe) take only local file paths, so they never need a proxy either;
/// scrubbing them is harmless and keeps a crafted input from being routed anywhere.
/// Every network-capable child the engine spawns for its own work goes through this.
pub(crate) fn scrub_proxy_env(command: &mut Command) {
    for key in PROXY_ENV_VARS {
        command.env_remove(key);
    }
}

/// Largest request head (request line + headers) the proxy will read, so a client
/// cannot make it buffer without bound.
const MAX_HEAD: usize = 32 * 1024;
/// Upper bound on simultaneously-served connections. yt-dlp opens only a handful at
/// once; the cap stops a buggy or hostile local client from exhausting threads/sockets
/// (the listener is loopback-only, so this is purely a local-DoS guard). Excess
/// connections are closed immediately. Combined with the read/write idle timeout
/// ([`IO_TIMEOUT`]), a slow-header (slowloris) client cannot tie the proxy up.
const MAX_CONNECTIONS: usize = 64;
const CONNECT_TIMEOUT: Duration = Duration::from_secs(20);
const IO_TIMEOUT: Duration = Duration::from_secs(120);

/// Address policy: which resolved IPs may be dialled, and how a host is resolved.
/// Injected so tests can allow loopback (to run real tunnels) or simulate a
/// rebinding resolver, while production uses the real public-address rules.
pub struct Policy {
    allow: Box<dyn Fn(IpAddr) -> bool + Send + Sync>,
    resolve: Box<dyn Fn(&str, u16) -> io::Result<Vec<SocketAddr>> + Send + Sync>,
    port_allowed: Box<dyn Fn(u16) -> bool + Send + Sync>,
}

impl Policy {
    /// The production policy: only globally-routable addresses on port 80/443,
    /// resolved through the system resolver.
    pub fn production() -> Self {
        Self {
            allow: Box::new(crate::net::is_global),
            resolve: Box::new(|host, port| Ok((host, port).to_socket_addrs()?.collect())),
            port_allowed: Box::new(|port| port == 80 || port == 443),
        }
    }

    /// Test-only: the production resolver, but loopback and any port are allowed so
    /// an in-process loopback origin (on an ephemeral port) can be reached through
    /// the proxy (used by the offline download end-to-end test). Not reachable from
    /// production code.
    #[cfg(test)]
    pub(crate) fn allowing_loopback() -> Self {
        Self {
            allow: Box::new(|ip| crate::net::is_global(ip) || ip.is_loopback()),
            resolve: Box::new(|host, port| Ok((host, port).to_socket_addrs()?.collect())),
            port_allowed: Box::new(|_| true),
        }
    }

    /// Resolves `host:port` once and returns a single already-validated address to
    /// dial, or `None` if the port is not allowed, resolution fails/empty, or *any*
    /// resolved address is not permitted (matching `net::public_host`). Connecting
    /// to the returned address — never re-resolving — is what defeats DNS
    /// rebinding.
    fn target(&self, host: &str, port: u16) -> Option<SocketAddr> {
        if !(self.port_allowed)(port) {
            return None;
        }
        let addresses = (self.resolve)(host, port).ok()?;
        if addresses.is_empty() || !addresses.iter().all(|a| (self.allow)(a.ip())) {
            return None;
        }
        addresses.into_iter().next()
    }
}

/// A running local proxy. Dropping it stops accepting and joins the listener.
pub struct Proxy {
    port: u16,
    shutdown: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
}

impl Proxy {
    /// Starts the production proxy, or `None` if it cannot bind (download then
    /// fails rather than bypassing the filter).
    pub fn start() -> Option<Self> {
        Self::start_with(Arc::new(Policy::production()))
    }

    /// Starts a proxy with an injected policy (for tests).
    pub fn start_with(policy: Arc<Policy>) -> Option<Self> {
        let listener = TcpListener::bind(("127.0.0.1", 0)).ok()?;
        let port = listener.local_addr().ok()?.port();
        let shutdown = Arc::new(AtomicBool::new(false));
        let stop = shutdown.clone();
        let active = Arc::new(AtomicUsize::new(0));
        let handle = thread::spawn(move || {
            for incoming in listener.incoming() {
                if stop.load(Ordering::Acquire) {
                    break;
                }
                match incoming {
                    Ok(client) => {
                        // Refuse (close) once at the cap; the connection count is purely
                        // a local-DoS guard (loopback-only listener).
                        if active.fetch_add(1, Ordering::AcqRel) >= MAX_CONNECTIONS {
                            active.fetch_sub(1, Ordering::AcqRel);
                            drop(client);
                            continue;
                        }
                        let policy = policy.clone();
                        let active = active.clone();
                        thread::spawn(move || {
                            let _ = serve(client, &policy);
                            active.fetch_sub(1, Ordering::AcqRel);
                        });
                    }
                    Err(_) => continue,
                }
            }
        });
        Some(Self { port, shutdown, handle: Some(handle) })
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    /// The `http://127.0.0.1:<port>` value to pass to yt-dlp's `--proxy`.
    pub fn url(&self) -> String {
        format!("http://127.0.0.1:{}", self.port)
    }
}

impl Drop for Proxy {
    fn drop(&mut self) {
        self.shutdown.store(true, Ordering::Release);
        // Wake the blocking accept() so the listener thread sees the flag and exits.
        let _ = TcpStream::connect(("127.0.0.1", self.port));
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

/// Reads the request head (up to the blank line) and any bytes already read past
/// it. Caps the head size.
fn read_head(stream: &mut TcpStream) -> io::Result<(String, Vec<u8>)> {
    let mut reader = BufReader::new(stream);
    let mut head = Vec::new();
    loop {
        let mut line = Vec::new();
        let n = reader.by_ref().take((MAX_HEAD - head.len() + 1) as u64).read_until(b'\n', &mut line)?;
        if n == 0 {
            break;
        }
        let blank = line == b"\r\n" || line == b"\n";
        head.extend_from_slice(&line);
        if blank {
            break;
        }
        if head.len() >= MAX_HEAD {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "request head too large"));
        }
    }
    let leftover = reader.buffer().to_vec();
    let text = String::from_utf8_lossy(&head).into_owned();
    Ok((text, leftover))
}

fn deny(client: &mut TcpStream, status: &str) {
    // A fixed response; never echoes the request target, so no URL/token is logged
    // or reflected.
    let _ = client.write_all(format!("HTTP/1.1 {status}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").as_bytes());
    let _ = client.flush();
}

fn serve(mut client: TcpStream, policy: &Policy) -> io::Result<()> {
    client.set_read_timeout(Some(IO_TIMEOUT))?;
    client.set_write_timeout(Some(IO_TIMEOUT))?;
    let (head, leftover) = read_head(&mut client)?;
    let Some(request_line) = head.lines().next() else {
        deny(&mut client, "400 Bad Request");
        return Ok(());
    };
    let mut parts = request_line.split_whitespace();
    let (Some(method), Some(target)) = (parts.next(), parts.next()) else {
        deny(&mut client, "400 Bad Request");
        return Ok(());
    };
    if method.eq_ignore_ascii_case("CONNECT") {
        serve_connect(client, target, &leftover, policy)
    } else {
        serve_http(client, method, target, &head, &leftover, policy)
    }
}

/// Splits an authority (`host:port`, with optional `[ipv6]`) into host and port.
fn split_authority(authority: &str, default_port: u16) -> Option<(String, u16)> {
    if let Some(rest) = authority.strip_prefix('[') {
        let (host, after) = rest.split_once(']')?;
        let port = after.strip_prefix(':').map(str::parse).transpose().ok()?.unwrap_or(default_port);
        return Some((host.to_string(), port));
    }
    match authority.rsplit_once(':') {
        Some((host, port)) => Some((host.to_string(), port.parse().ok()?)),
        None => Some((authority.to_string(), default_port)),
    }
}

fn serve_connect(mut client: TcpStream, target: &str, leftover: &[u8], policy: &Policy) -> io::Result<()> {
    let Some((host, port)) = split_authority(target, 443) else {
        deny(&mut client, "400 Bad Request");
        return Ok(());
    };
    let Some(address) = policy.target(&host, port) else {
        deny(&mut client, "403 Forbidden");
        return Ok(());
    };
    let Ok(mut upstream) = TcpStream::connect_timeout(&address, CONNECT_TIMEOUT) else {
        deny(&mut client, "502 Bad Gateway");
        return Ok(());
    };
    upstream.set_read_timeout(Some(IO_TIMEOUT))?;
    upstream.set_write_timeout(Some(IO_TIMEOUT))?;
    client.write_all(b"HTTP/1.1 200 Connection established\r\n\r\n")?;
    client.flush()?;
    if !leftover.is_empty() {
        upstream.write_all(leftover)?;
    }
    pipe(client, upstream);
    Ok(())
}

/// Copies bytes both ways between the client and upstream until either side ends.
fn pipe(client: TcpStream, upstream: TcpStream) {
    let (mut c_read, mut c_write) = (client.try_clone().ok(), client);
    let (mut u_read, mut u_write) = (upstream.try_clone().ok(), upstream);
    let up = thread::spawn(move || {
        if let Some(c_read) = c_read.as_mut() {
            let _ = io::copy(c_read, &mut u_write);
        }
        let _ = u_write.shutdown(Shutdown::Write);
    });
    if let Some(u_read) = u_read.as_mut() {
        let _ = io::copy(u_read, &mut c_write);
    }
    let _ = c_write.shutdown(Shutdown::Write);
    let _ = up.join();
}

fn serve_http(mut client: TcpStream, method: &str, target: &str, head: &str, leftover: &[u8], policy: &Policy) -> io::Result<()> {
    // Absolute-form request target, e.g. GET http://host/path HTTP/1.1.
    let Ok(url) = url::Url::parse(target) else {
        deny(&mut client, "400 Bad Request");
        return Ok(());
    };
    if url.scheme() != "http" {
        deny(&mut client, "400 Bad Request");
        return Ok(());
    }
    let (Some(host), port) = (url.host_str().map(str::to_string), url.port_or_known_default().unwrap_or(80)) else {
        deny(&mut client, "400 Bad Request");
        return Ok(());
    };
    let Some(address) = policy.target(&host, port) else {
        deny(&mut client, "403 Forbidden");
        return Ok(());
    };
    let Ok(mut upstream) = TcpStream::connect_timeout(&address, CONNECT_TIMEOUT) else {
        deny(&mut client, "502 Bad Gateway");
        return Ok(());
    };
    upstream.set_read_timeout(Some(IO_TIMEOUT))?;
    upstream.set_write_timeout(Some(IO_TIMEOUT))?;

    // Rebuild the request in origin form, dropping hop-by-hop/proxy headers and
    // forcing a single request per connection.
    let path = match url.query() {
        Some(query) => format!("{}?{}", url.path(), query),
        None => url.path().to_string(),
    };
    let mut request = format!("{method} {path} HTTP/1.1\r\n");
    let mut saw_host = false;
    for line in head.lines().skip(1) {
        if line.is_empty() {
            break;
        }
        let name = line.split(':').next().unwrap_or("").trim().to_ascii_lowercase();
        match name.as_str() {
            "proxy-connection" | "connection" | "keep-alive" | "proxy-authorization" => continue,
            "host" => saw_host = true,
            _ => {}
        }
        request.push_str(line);
        request.push_str("\r\n");
    }
    if !saw_host {
        request.push_str(&format!("Host: {host}\r\n"));
    }
    request.push_str("Connection: close\r\n\r\n");
    upstream.write_all(request.as_bytes())?;
    if !leftover.is_empty() {
        upstream.write_all(leftover)?;
    }
    upstream.flush()?;
    pipe(client, upstream);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::Ipv4Addr;

    /// A permissive policy that treats everything as allowed and resolves to a
    /// fixed loopback address, so a real tunnel/forward can be exercised against a
    /// loopback origin in-process.
    fn to_loopback(port: u16) -> Arc<Policy> {
        Arc::new(Policy {
            allow: Box::new(|_| true),
            resolve: Box::new(move |_, _| Ok(vec![SocketAddr::from(([127, 0, 0, 1], port))])),
            port_allowed: Box::new(|_| true),
        })
    }

    /// A tiny loopback TCP server; `handler` gets each accepted stream. Returns its
    /// port and a flag the test sets to stop it.
    fn serve_tcp(handler: impl Fn(TcpStream) + Send + Sync + 'static) -> (u16, Arc<AtomicBool>) {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let stop = Arc::new(AtomicBool::new(false));
        let flag = stop.clone();
        thread::spawn(move || {
            for stream in listener.incoming() {
                if flag.load(Ordering::Acquire) {
                    break;
                }
                if let Ok(stream) = stream {
                    handler(stream);
                }
            }
        });
        (port, stop)
    }

    fn send(proxy: &Proxy, request: &[u8]) -> (String, Vec<u8>) {
        let mut stream = TcpStream::connect(("127.0.0.1", proxy.port())).unwrap();
        stream.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        stream.write_all(request).unwrap();
        let mut response = Vec::new();
        let _ = stream.read_to_end(&mut response);
        let text = String::from_utf8_lossy(&response).into_owned();
        (text, response)
    }

    #[test]
    fn target_enforces_port_and_address_rules() {
        let policy = Policy::production();
        // Public IP literal on an allowed port is accepted; its address is returned.
        assert!(policy.target("93.184.216.34", 443).is_some());
        assert!(policy.target("93.184.216.34", 80).is_some());
        // Disallowed ports are refused even for a public host.
        assert!(policy.target("93.184.216.34", 8080).is_none());
        assert!(policy.target("93.184.216.34", 22).is_none());
        // Internal destinations are refused: loopback, the cloud metadata address,
        // link-local, private and CGNAT (IP literals, so no DNS is needed).
        for host in ["127.0.0.1", "169.254.169.254", "169.254.1.1", "10.0.0.1", "192.168.1.1", "172.16.0.1", "100.64.0.1", "0.0.0.0"] {
            assert!(policy.target(host, 443).is_none(), "internal host must be refused: {host}");
        }
    }

    #[test]
    fn rebinding_answer_is_refused_and_a_public_answer_dials_the_validated_ip() {
        // A resolver that returns an internal address (the "second", rebinding
        // answer) must be refused outright.
        let rebind = Policy {
            allow: Box::new(crate::net::is_global),
            resolve: Box::new(|_, port| Ok(vec![SocketAddr::from(([169, 254, 169, 254], port))])),
            port_allowed: Box::new(|_| true),
        };
        assert!(rebind.target("victim.example", 443).is_none(), "an internal resolver answer must be refused");

        // A mixed answer (one public, one private) is refused as a whole, matching
        // public_host — the private address can never be dialled.
        let mixed = Policy {
            allow: Box::new(crate::net::is_global),
            resolve: Box::new(|_, port| Ok(vec![
                SocketAddr::from((Ipv4Addr::new(93, 184, 216, 34), port)),
                SocketAddr::from((Ipv4Addr::new(10, 0, 0, 1), port)),
            ])),
            port_allowed: Box::new(|_| true),
        };
        assert!(mixed.target("victim.example", 443).is_none(), "any internal address in the set refuses the host");

        // An all-public answer returns exactly one of those validated addresses to dial.
        let public = Policy {
            allow: Box::new(crate::net::is_global),
            resolve: Box::new(|_, port| Ok(vec![SocketAddr::from((Ipv4Addr::new(93, 184, 216, 34), port))])),
            port_allowed: Box::new(|_| true),
        };
        assert_eq!(public.target("cdn.example", 443), Some(SocketAddr::from((Ipv4Addr::new(93, 184, 216, 34), 443))));
    }

    #[test]
    fn connect_tunnel_passes_bytes_for_an_allowed_destination() {
        // A loopback echo origin, reached through a CONNECT tunnel (policy allows
        // loopback and resolves to it). Exercises the HTTPS/CONNECT plumbing and
        // the "allowed destination passes" path end to end, without TLS.
        let (origin, _stop) = serve_tcp(|mut stream| {
            let mut buf = [0u8; 16];
            if let Ok(n) = stream.read(&mut buf) {
                let _ = stream.write_all(&buf[..n]);
            }
        });
        let proxy = Proxy::start_with(to_loopback(origin)).unwrap();
        let mut stream = TcpStream::connect(("127.0.0.1", proxy.port())).unwrap();
        stream.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        stream.write_all(b"CONNECT cdn.example:443 HTTP/1.1\r\n\r\n").unwrap();
        // Read the "200 Connection established" status line.
        let mut status = [0u8; 39];
        stream.read_exact(&mut status).unwrap();
        assert!(String::from_utf8_lossy(&status).starts_with("HTTP/1.1 200"), "tunnel must be established");
        // Now the tunnel is transparent: bytes echo back.
        stream.write_all(b"ping").unwrap();
        let mut echo = [0u8; 4];
        stream.read_exact(&mut echo).unwrap();
        assert_eq!(&echo, b"ping");
    }

    #[test]
    fn connect_to_internal_is_refused() {
        // Real production policy: a CONNECT to loopback/metadata/private is refused
        // with 403 and no tunnel is opened.
        let proxy = Proxy::start_with(Arc::new(Policy::production())).unwrap();
        for target in ["127.0.0.1:443", "169.254.169.254:443", "10.0.0.1:443", "[::1]:443"] {
            let (text, _) = send(&proxy, format!("CONNECT {target} HTTP/1.1\r\n\r\n").as_bytes());
            assert!(text.starts_with("HTTP/1.1 403"), "CONNECT to internal {target} must be refused, got: {text:?}");
        }
    }

    #[test]
    fn connect_to_a_disallowed_port_is_refused() {
        let proxy = Proxy::start_with(Arc::new(Policy::production())).unwrap();
        let (text, _) = send(&proxy, b"CONNECT 93.184.216.34:8080 HTTP/1.1\r\n\r\n");
        assert!(text.starts_with("HTTP/1.1 403"), "a non-80/443 port must be refused, got: {text:?}");
    }

    #[test]
    fn http_request_to_internal_is_refused() {
        // The shape yt-dlp sends through the proxy when following a 302 to an
        // internal address: an absolute-form GET. It must be refused.
        let proxy = Proxy::start_with(Arc::new(Policy::production())).unwrap();
        for url in ["http://169.254.169.254/latest/meta-data/", "http://127.0.0.1/", "http://10.0.0.1/x"] {
            let (text, _) = send(&proxy, format!("GET {url} HTTP/1.1\r\nHost: h\r\n\r\n").as_bytes());
            assert!(text.starts_with("HTTP/1.1 403"), "HTTP to internal {url} must be refused, got: {text:?}");
        }
    }

    #[test]
    fn http_forward_relays_an_allowed_request_and_a_redirect_hop_is_re_checked() {
        // Allowed loopback origin that answers a 302 pointing at the metadata
        // address — exactly a redirect to internal space.
        let (origin, _stop) = serve_tcp(|mut stream| {
            let mut buf = [0u8; 1024];
            let _ = stream.read(&mut buf);
            let _ = stream.write_all(
                b"HTTP/1.1 302 Found\r\nLocation: http://169.254.169.254/\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
            );
        });
        let proxy = Proxy::start_with(to_loopback(origin)).unwrap();
        // The first hop to the allowed origin is forwarded, 302 and all.
        let (text, _) = send(&proxy, b"GET http://cdn.example/video HTTP/1.1\r\nHost: cdn.example\r\n\r\n");
        assert!(text.starts_with("HTTP/1.1 302"), "an allowed request must be forwarded, got: {text:?}");
        assert!(text.contains("169.254.169.254"), "the redirect Location is relayed to the client unchanged");

        // The client (yt-dlp) then re-requests the redirect target *through the
        // proxy*, where the real policy refuses it. Prove that hop is re-checked.
        let strict = Proxy::start_with(Arc::new(Policy::production())).unwrap();
        let (followed, _) = send(&strict, b"GET http://169.254.169.254/ HTTP/1.1\r\nHost: 169.254.169.254\r\n\r\n");
        assert!(followed.starts_with("HTTP/1.1 403"), "the redirect hop to internal must be refused, got: {followed:?}");
    }

    #[test]
    fn normal_public_site_shape_is_not_falsely_blocked() {
        // The validation for a normal public host passes (a real public IP literal
        // on 443/80), so an ordinary site is not falsely blocked by the filter.
        let policy = Policy::production();
        for host in ["93.184.216.34", "1.1.1.1", "8.8.8.8"] {
            assert!(policy.target(host, 443).is_some(), "public host {host} must pass the filter");
            assert!(policy.target(host, 80).is_some());
        }
    }

    /// Connections beyond the cap are closed immediately (a local-DoS guard). The
    /// cap's worth of CONNECT tunnels are opened and held against a blocking origin;
    /// one more connection must be dropped with a clean EOF and no response.
    #[test]
    fn connections_beyond_the_cap_are_closed() {
        use std::sync::mpsc;
        // An origin that accepts and holds every connection open (never replies), each
        // kept alive via a channel, so the proxy's upstreams don't close and release a
        // slot. (serve_tcp handles inline, so it cannot hold many at once.)
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let origin = listener.local_addr().unwrap().port();
        let (keep_tx, keep_rx) = mpsc::channel::<TcpStream>();
        thread::spawn(move || {
            for s in listener.incoming() {
                if let Ok(s) = s {
                    let _ = keep_tx.send(s);
                }
            }
        });

        let proxy = Proxy::start_with(to_loopback(origin)).unwrap();
        let mut held = Vec::new();
        for _ in 0..MAX_CONNECTIONS {
            let mut c = TcpStream::connect(("127.0.0.1", proxy.port())).unwrap();
            c.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
            c.write_all(b"CONNECT 127.0.0.1:1 HTTP/1.1\r\n\r\n").unwrap();
            c.flush().unwrap();
            // Reading the "200 Connection established" line is the sync point: the
            // connection is now served and counted against the cap.
            let mut b = [0u8; 8];
            let n = c.read(&mut b).unwrap();
            assert!(n > 0 && b.starts_with(b"HTTP/1.1"), "tunnel should be established");
            held.push(c);
        }

        // One more connection: the proxy must drop it at once, before reading any
        // request — a clean EOF with no response bytes. (We send nothing, so if it
        // were not capped the proxy would instead block reading the request head and
        // this read would time out, failing the assertion.)
        let mut over = TcpStream::connect(("127.0.0.1", proxy.port())).unwrap();
        over.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        let mut buf = Vec::new();
        let r = over.read_to_end(&mut buf);
        assert!(
            r.is_ok() && buf.is_empty(),
            "a connection beyond the cap must be closed promptly with no response, got {r:?} / {} bytes",
            buf.len()
        );
        drop(held);
        drop(keep_rx);
    }

    /// Measurement, not a correctness gate (hence `#[ignore]`). Run with:
    ///   cargo test -p video-engine --release proxy_overhead -- --ignored --nocapture
    /// Reports the proxy's per-download startup latency and its CONNECT-tunnel
    /// throughput against a loopback origin versus a direct connection, so the
    /// overhead the filter adds is measurable rather than assumed.
    #[test]
    #[ignore]
    fn proxy_overhead_measurement() {
        use std::time::Instant;

        // Startup latency: bind + spawn the accept loop and hand back the --proxy URL.
        const STARTS: u32 = 200;
        let t = Instant::now();
        for _ in 0..STARTS {
            let p = Proxy::start_with(Arc::new(Policy::production())).unwrap();
            let _ = p.url();
            drop(p);
        }
        eprintln!("proxy startup latency: {:?} average over {STARTS} starts", t.elapsed() / STARTS);

        // Throughput: a loopback origin that writes PAYLOAD then closes.
        const PAYLOAD: usize = 64 * 1024 * 1024;
        let blob = Arc::new(vec![0u8; PAYLOAD]);
        let origin_blob = blob.clone();
        let (origin, _stop) = serve_tcp(move |mut stream| {
            let _ = stream.write_all(&origin_blob);
            let _ = stream.shutdown(Shutdown::Write);
        });

        // Direct baseline.
        let mut direct = TcpStream::connect(("127.0.0.1", origin)).unwrap();
        direct.set_read_timeout(Some(Duration::from_secs(60))).unwrap();
        let t = Instant::now();
        let mut buf = Vec::new();
        direct.read_to_end(&mut buf).unwrap();
        let direct_elapsed = t.elapsed();
        assert_eq!(buf.len(), PAYLOAD);
        let direct_mibps = PAYLOAD as f64 / direct_elapsed.as_secs_f64() / (1024.0 * 1024.0);

        // Through the CONNECT tunnel.
        let proxy = Proxy::start_with(to_loopback(origin)).unwrap();
        let mut client = TcpStream::connect(("127.0.0.1", proxy.port())).unwrap();
        client.set_read_timeout(Some(Duration::from_secs(60))).unwrap();
        client.write_all(format!("CONNECT 127.0.0.1:{origin} HTTP/1.1\r\nHost: x\r\n\r\n").as_bytes()).unwrap();
        client.flush().unwrap();
        let t = Instant::now();
        let mut tunneled = Vec::new();
        client.read_to_end(&mut tunneled).unwrap();
        let proxy_elapsed = t.elapsed();
        assert!(tunneled.len() >= PAYLOAD, "expected at least PAYLOAD bytes, got {}", tunneled.len());
        let proxy_mibps = PAYLOAD as f64 / proxy_elapsed.as_secs_f64() / (1024.0 * 1024.0);

        let overhead = (proxy_elapsed.as_secs_f64() / direct_elapsed.as_secs_f64() - 1.0) * 100.0;
        eprintln!("throughput over loopback ({} MiB payload):", PAYLOAD / (1024 * 1024));
        eprintln!("  direct:                     {direct_mibps:.0} MiB/s ({direct_elapsed:?})");
        eprintln!("  via proxy (CONNECT tunnel): {proxy_mibps:.0} MiB/s ({proxy_elapsed:?})");
        eprintln!("  added wall-clock overhead:  {overhead:+.1}%");
    }
}
