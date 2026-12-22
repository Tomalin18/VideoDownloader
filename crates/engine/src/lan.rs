//! LAN-first direct HTTPS (PR-2c #49), host side.
//!
//! Terminates TLS with the host-local self-signed identity (`video_core::lan`)
//! on private interfaces only, and reverse-proxies each request to the engine's
//! own loopback HTTP listener — exactly like Tailscale Serve or the relay do.
//! This reuses the engine's hardened `admit` path **unchanged**: the proxied
//! request reaches the engine from loopback (the trusted local proxy) carrying
//! `x-forwarded-proto: https`, so device-token auth, Origin/Host CSRF checks and
//! the pairing rate limit all still apply (design point a). The listener binds
//! only private addresses, so enabling LAN access never opens a public port
//! (design point e).
//!
//! The private key is generated on the host and persisted with owner-only
//! permissions; it is never logged and never committed.

use std::io;
use std::net::{IpAddr, SocketAddr};
use std::path::Path;
use std::sync::Arc;

use hyper::body::Incoming;
use hyper::header::{HeaderName, HeaderValue};
use hyper::{Request, Response, Uri};
use hyper_util::rt::TokioIo;
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
use tokio::net::{TcpListener, TcpStream};
use tokio_rustls::TlsAcceptor;

use video_core::lan::Identity;

/// Service type advertised over Bonjour and reported to paired devices.
pub const SERVICE_TYPE: &str = "_reelden._tcp";

/// Hop-by-hop headers that must not be forwarded to the upstream, plus the
/// client-supplied forwarding headers we overwrite ourselves (anti-spoof).
const STRIP: &[&str] = &[
    "connection",
    "keep-alive",
    "proxy-authenticate",
    "proxy-authorization",
    "te",
    "trailer",
    "transfer-encoding",
    "upgrade",
    "x-forwarded-proto",
    "x-forwarded-for",
    "x-forwarded-host",
    "forwarded",
    // Client-IP and proxy-chain headers the client could forge to spoof its
    // origin or the proxy path; `HeaderMap::remove` is case-insensitive and
    // clears every value, so mixed-case and duplicate copies go too.
    "x-real-ip",
    "via",
];

/// Loads the persisted LAN identity from `dir`, or generates and persists a new
/// one covering `addresses` and `local_name`. Reloading returns the same
/// fingerprint, so a phone's pin stays valid across restarts; a fresh identity
/// (new install or a deleted key) yields a new fingerprint the phone detects as
/// a mismatch and refreshes over the remote channel (design point c).
pub fn load_or_generate(dir: &Path, addresses: &[IpAddr], local_name: &str) -> Result<Identity, String> {
    let cert_path = dir.join("cert.pem");
    let key_path = dir.join("key.pem");
    if let (Ok(cert_pem), Ok(key_pem)) = (std::fs::read_to_string(&cert_path), std::fs::read_to_string(&key_path)) {
        if let Ok(cert_der) = pem_der(&cert_pem, "CERTIFICATE") {
            let fingerprint = video_core::lan::fingerprint(&cert_der);
            return Ok(Identity { cert_pem, key_pem, fingerprint });
        }
    }
    let identity = video_core::lan::generate(addresses, local_name)?;
    std::fs::create_dir_all(dir).map_err(|e| format!("lan state: {e}"))?;
    write_private(&key_path, identity.key_pem.as_bytes())?;
    std::fs::write(&cert_path, identity.cert_pem.as_bytes()).map_err(|e| format!("lan cert: {e}"))?;
    Ok(identity)
}

/// Writes a file containing the private key with owner-only permissions.
fn write_private(path: &Path, bytes: &[u8]) -> Result<(), String> {
    std::fs::write(path, bytes).map_err(|e| format!("lan key: {e}"))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))
            .map_err(|e| format!("lan key perms: {e}"))?;
    }
    Ok(())
}

/// Decodes the DER of the first `tag` block of a single-block PEM, using only
/// the base64 already in the dependency set (no extra PEM-parsing crate).
fn pem_der(pem: &str, tag: &str) -> Result<Vec<u8>, String> {
    use base64::Engine as _;
    let begin = format!("-----BEGIN {tag}-----");
    let end = format!("-----END {tag}-----");
    let start = pem.find(&begin).ok_or("pem: missing header")? + begin.len();
    let stop = pem[start..].find(&end).ok_or("pem: missing footer")? + start;
    let body: String = pem[start..stop].chars().filter(|c| !c.is_whitespace()).collect();
    base64::engine::general_purpose::STANDARD.decode(body).map_err(|e| format!("pem base64: {e}"))
}

/// Builds a TLS server config (HTTP/1.1) from a PEM identity. Uses the ring
/// provider, matching the relay; the deprecation steers new code to aws-lc-rs
/// for post-quantum support, which this workspace deliberately does not pull in.
#[allow(deprecated)]
pub fn tls_config(identity: &Identity) -> Result<Arc<rustls::ServerConfig>, String> {
    let cert = pem_der(&identity.cert_pem, "CERTIFICATE")?;
    let key = pem_der(&identity.key_pem, "PRIVATE KEY")?;
    let certs = vec![CertificateDer::from(cert)];
    let key = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(key));
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let mut config = rustls::ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(|e| e.to_string())?
        .with_no_client_auth()
        .with_single_cert(certs, key)
        .map_err(|e| e.to_string())?;
    config.alpn_protocols = vec![b"http/1.1".to_vec()];
    Ok(Arc::new(config))
}

/// Serves the TLS listener forever, reverse-proxying every connection to the
/// loopback `upstream` with `x-forwarded-proto: https`. The client's `Host` is
/// preserved so the engine's `admit` path validates it against its allowlist
/// (and matches it against the request's `Origin` for CSRF) exactly as it does
/// for a request arriving through Tailscale Serve or the relay.
pub async fn serve(tls: Arc<rustls::ServerConfig>, listener: TcpListener, upstream: SocketAddr) {
    let acceptor = TlsAcceptor::from(tls);
    loop {
        let stream = match listener.accept().await {
            Ok((stream, _)) => stream,
            Err(_) => continue,
        };
        let acceptor = acceptor.clone();
        tokio::spawn(async move {
            let Ok(tls_stream) = acceptor.accept(stream).await else { return };
            let service = hyper::service::service_fn(move |req| proxy(req, upstream));
            let _ = hyper::server::conn::http1::Builder::new()
                .serve_connection(TokioIo::new(tls_stream), service)
                .await;
        });
    }
}

/// Forwards one request to the loopback upstream over plain HTTP/1.1, streaming
/// both bodies. Strips hop-by-hop and any client-supplied forwarding headers
/// (so the client cannot spoof the scheme or forwarded-for), then stamps
/// `x-forwarded-proto: https`, which the engine trusts only from this loopback
/// proxy.
async fn proxy(req: Request<Incoming>, upstream: SocketAddr) -> Result<Response<Incoming>, io::Error> {
    let (mut parts, body) = req.into_parts();
    for name in STRIP {
        parts.headers.remove(*name);
    }
    parts.headers.insert(
        HeaderName::from_static("x-forwarded-proto"),
        HeaderValue::from_static("https"),
    );
    // Origin-form target (path and query only) for an HTTP/1.1 upstream request.
    let path = parts.uri.path_and_query().map(|p| p.as_str()).unwrap_or("/");
    parts.uri = Uri::builder().path_and_query(path).build().map_err(bad_gateway)?;

    let tcp = TcpStream::connect(upstream).await?;
    let (mut sender, conn) = hyper::client::conn::http1::handshake(TokioIo::new(tcp))
        .await
        .map_err(bad_gateway)?;
    tokio::spawn(conn);
    let request = Request::from_parts(parts, body);
    sender.send_request(request).await.map_err(bad_gateway)
}

fn bad_gateway<E: std::fmt::Display>(error: E) -> io::Error {
    io::Error::other(error.to_string())
}

/// Builds the `GET /api/lan` payload a paired device reads over the authenticated
/// (remote) channel to learn the pin, the Bonjour service type, the port and the
/// current connect candidates — the host's `.local` name and private addresses
/// (design points b, c). The phone pins `fingerprint` and races these LAN
/// candidates against its remote route, refreshing this descriptor over the
/// remote channel whenever the pin stops matching. Pure, so it is unit-testable
/// without a live listener.
pub fn descriptor(fingerprint: &str, name: &str, port: u16, addresses: &[IpAddr]) -> serde_json::Value {
    let hosts: Vec<String> = addresses.iter().map(|ip| ip.to_string()).collect();
    serde_json::json!({
        "fingerprint": fingerprint,
        "service": SERVICE_TYPE,
        "name": name,
        "port": port,
        "addresses": hosts,
    })
}

/// Authority (`host[:port]`) for an address, bracketing IPv6 — the form a phone
/// uses in a URL and the engine's `admit` path expects in the `Host`/`Origin`.
pub fn authority(ip: IpAddr, port: u16) -> String {
    match ip {
        IpAddr::V6(v6) => format!("[{v6}]:{port}"),
        IpAddr::V4(v4) => format!("{v4}:{port}"),
    }
}

#[cfg(test)]
#[allow(deprecated)]
mod tests {
    use super::*;
    use http_body_util::{BodyExt, Full};
    use hyper::body::Bytes;
    use hyper::header::HOST;
    use std::sync::Mutex;
    use tokio_rustls::rustls as client_rustls;

    #[test]
    fn descriptor_reports_pin_service_port_and_candidates() {
        let addresses = ["192.168.1.9".parse().unwrap(), "fd00::1".parse().unwrap()];
        let value = descriptor("abcd", "reelden-x.local", 8443, &addresses);
        assert_eq!(value["fingerprint"], "abcd");
        assert_eq!(value["service"], SERVICE_TYPE);
        assert_eq!(value["name"], "reelden-x.local");
        assert_eq!(value["port"], 8443);
        assert_eq!(value["addresses"], serde_json::json!(["192.168.1.9", "fd00::1"]));
    }

    #[test]
    fn authority_brackets_ipv6() {
        assert_eq!(authority("192.168.1.9".parse().unwrap(), 8443), "192.168.1.9:8443");
        assert_eq!(authority("fd00::1".parse().unwrap(), 8443), "[fd00::1]:8443");
    }

    #[test]
    fn reload_keeps_the_same_fingerprint_fresh_differs() {
        let dir = std::env::temp_dir().join(format!("reelden-lan-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let first = load_or_generate(&dir, &["127.0.0.1".parse().unwrap()], "reelden.local").unwrap();
        let again = load_or_generate(&dir, &["127.0.0.1".parse().unwrap()], "reelden.local").unwrap();
        assert_eq!(first.fingerprint, again.fingerprint, "reload must reuse the identity");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(dir.join("key.pem")).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600, "private key must be owner-only");
        }
        std::fs::remove_dir_all(&dir).unwrap();
        let fresh = load_or_generate(&dir, &["127.0.0.1".parse().unwrap()], "reelden.local").unwrap();
        assert_ne!(first.fingerprint, fresh.fingerprint, "a new identity must be detectable");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    // Captures what the upstream engine actually received through the proxy.
    #[derive(Clone, Default)]
    struct Seen {
        proto: Arc<Mutex<Option<String>>>,
        host: Arc<Mutex<Option<String>>>,
        target: Arc<Mutex<Option<String>>>,
        /// Client-supplied forwarding headers that leaked through (must be empty).
        leaked: Arc<Mutex<Vec<String>>>,
    }

    #[tokio::test]
    async fn proxy_terminates_tls_and_stamps_trusted_proxy_headers() {
        // Mock loopback "engine": records the forwarded headers and target.
        let seen = Seen::default();
        let upstream = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let upstream_addr = upstream.local_addr().unwrap();
        let recorder = seen.clone();
        tokio::spawn(async move {
            loop {
                let Ok((stream, _)) = upstream.accept().await else { return };
                let recorder = recorder.clone();
                tokio::spawn(async move {
                    let service = hyper::service::service_fn(move |req: Request<Incoming>| {
                        let recorder = recorder.clone();
                        async move {
                            *recorder.proto.lock().unwrap() =
                                req.headers().get("x-forwarded-proto").map(|v| v.to_str().unwrap().to_string());
                            *recorder.host.lock().unwrap() =
                                req.headers().get(HOST).map(|v| v.to_str().unwrap().to_string());
                            *recorder.target.lock().unwrap() = Some(req.uri().to_string());
                            // A trusted loopback proxy must not let the client forge
                            // who/where the request came from: these must be stripped.
                            // `contains_key` is case-insensitive, so a mixed-case
                            // client header (e.g. `X-Real-IP`, `Via`) is caught too.
                            let leaked: Vec<String> =
                                ["x-forwarded-for", "x-forwarded-host", "forwarded", "x-real-ip", "via"]
                                    .into_iter().filter(|h| req.headers().contains_key(*h)).map(str::to_string).collect();
                            *recorder.leaked.lock().unwrap() = leaked;
                            Ok::<_, io::Error>(Response::new(Full::new(Bytes::from_static(b"ok"))))
                        }
                    });
                    let _ = hyper::server::conn::http1::Builder::new()
                        .serve_connection(TokioIo::new(stream), service)
                        .await;
                });
            }
        });

        // LAN TLS listener in front of it.
        let identity = video_core::lan::generate(&["127.0.0.1".parse().unwrap()], "reelden.local").unwrap();
        let pinned = video_core::lan::fingerprint(&pem_der(&identity.cert_pem, "CERTIFICATE").unwrap());
        let tls = tls_config(&identity).unwrap();
        let lan = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let lan_addr = lan.local_addr().unwrap();
        tokio::spawn(serve(tls, lan, upstream_addr));

        // Pinning TLS client (trusts exactly the fingerprint it was told).
        let verifier = Arc::new(Pinned { fingerprint: pinned });
        let client_config = client_rustls::ClientConfig::builder()
            .dangerous()
            .with_custom_certificate_verifier(verifier)
            .with_no_client_auth();
        let connector = tokio_rustls::TlsConnector::from(Arc::new(client_config));
        let tcp = TcpStream::connect(lan_addr).await.unwrap();
        let domain = client_rustls::pki_types::ServerName::try_from("reelden.local").unwrap();
        let tls_stream = connector.connect(domain, tcp).await.unwrap();
        let (mut sender, conn) = hyper::client::conn::http1::handshake(TokioIo::new(tls_stream)).await.unwrap();
        tokio::spawn(conn);
        // The client tries to spoof the scheme and to forge forwarding headers; the
        // proxy must overwrite the scheme and strip the forged forwarding headers.
        let request = Request::builder()
            .uri("/api/jobs?x=1")
            .header(HOST, "reelden.local")
            .header("x-forwarded-proto", "http")
            .header("x-forwarded-for", "9.9.9.9")
            .header("x-forwarded-host", "evil.example")
            .header("forwarded", "for=9.9.9.9;host=evil.example;proto=http")
            // Also forge client-IP and proxy-chain headers, with mixed case and a
            // duplicate, to prove STRIP is case-insensitive and clears every value.
            .header("x-real-ip", "9.9.9.9")
            .header("X-Real-IP", "8.8.8.8")
            .header("Via", "1.1 evil.example")
            .header("via", "1.0 also.evil")
            .body(Full::<Bytes>::new(Bytes::new()))
            .unwrap();
        let response = sender.send_request(request).await.unwrap();
        assert_eq!(response.status(), 200);
        let body = response.into_body().collect().await.unwrap().to_bytes();
        assert_eq!(&body[..], b"ok");

        assert_eq!(seen.proto.lock().unwrap().as_deref(), Some("https"), "proxy must stamp https, overwriting the client value");
        assert_eq!(seen.host.lock().unwrap().as_deref(), Some("reelden.local"));
        assert_eq!(seen.target.lock().unwrap().as_deref(), Some("/api/jobs?x=1"));
        assert!(seen.leaked.lock().unwrap().is_empty(),
            "client-supplied forwarding headers must be stripped, but these leaked: {:?}", seen.leaked.lock().unwrap());
    }

    // A verifier that accepts exactly one pinned leaf fingerprint — the same rule
    // the phone applies, exercised here to prove the handshake really pins.
    #[derive(Debug)]
    struct Pinned {
        fingerprint: String,
    }

    impl client_rustls::client::danger::ServerCertVerifier for Pinned {
        fn verify_server_cert(
            &self,
            end_entity: &CertificateDer<'_>,
            _intermediates: &[CertificateDer<'_>],
            _server_name: &client_rustls::pki_types::ServerName<'_>,
            _ocsp: &[u8],
            _now: client_rustls::pki_types::UnixTime,
        ) -> Result<client_rustls::client::danger::ServerCertVerified, client_rustls::Error> {
            if video_core::lan::fingerprint(end_entity) == self.fingerprint {
                Ok(client_rustls::client::danger::ServerCertVerified::assertion())
            } else {
                Err(client_rustls::Error::General("pin mismatch".into()))
            }
        }
        fn verify_tls12_signature(
            &self,
            _m: &[u8],
            _c: &CertificateDer<'_>,
            _d: &client_rustls::DigitallySignedStruct,
        ) -> Result<client_rustls::client::danger::HandshakeSignatureValid, client_rustls::Error> {
            Ok(client_rustls::client::danger::HandshakeSignatureValid::assertion())
        }
        fn verify_tls13_signature(
            &self,
            _m: &[u8],
            _c: &CertificateDer<'_>,
            _d: &client_rustls::DigitallySignedStruct,
        ) -> Result<client_rustls::client::danger::HandshakeSignatureValid, client_rustls::Error> {
            Ok(client_rustls::client::danger::HandshakeSignatureValid::assertion())
        }
        fn supported_verify_schemes(&self) -> Vec<client_rustls::SignatureScheme> {
            client_rustls::crypto::ring::default_provider().signature_verification_algorithms.supported_schemes()
        }
    }
}
