//! Tunnel framing: every binary WebSocket message is `[stream u32][kind u8][payload]`.

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// Request head (relay → host) or response head (host → relay), JSON payload.
pub const HEAD: u8 = 1;
/// Body bytes.
pub const DATA: u8 = 2;
/// Body finished.
pub const END: u8 = 3;
/// Stream aborted by either side.
pub const RESET: u8 = 4;
/// Relay → host: the phone consumed this many response bytes (u32 payload).
pub const WINDOW: u8 = 5;

/// Response bytes a host may send ahead of the phone per stream. The relay
/// credits one byte per byte the phone consumes, so steady-state throughput is
/// bounded by `WINDOW_SIZE / RTT`; a small window throttles playback on
/// high-latency relay links. This also bounds buffering: the relay holds up to
/// `WINDOW_SIZE` unconsumed bytes per stream, so the per-host worst case is
/// `WINDOW_SIZE * MAX_STREAMS`. 4 MiB quadruples throughput over the original
/// 1 MiB (measured: ~53→211 Mbps at 150 ms RTT; see examples/window_bench.rs)
/// while keeping that worst case at ~1 GiB.
pub const WINDOW_SIZE: u32 = 4 * 1024 * 1024;
/// Largest DATA payload.
pub const CHUNK: usize = 64 * 1024;
/// Largest request body forwarded to a host (the engine accepts 64 KB).
pub const MAX_REQUEST_BODY: usize = 1024 * 1024;
/// Path on the relay's own domain where hosts connect.
pub const TUNNEL_PATH: &str = "/_tunnel";
/// Header carrying the optional service access key.
pub const ACCESS_HEADER: &str = "x-relay-access";
/// Header carrying the host's Pro license.
pub const LICENSE_HEADER: &str = "x-relay-license";

#[derive(Debug, Serialize, Deserialize)]
pub struct RequestHead {
    pub method: String,
    pub uri: String,
    pub headers: Vec<(String, Vec<u8>)>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct ResponseHead {
    pub status: u16,
    pub headers: Vec<(String, Vec<u8>)>,
}

/// First text message from the relay after a host connects.
#[derive(Debug, Serialize, Deserialize)]
pub struct Welcome {
    pub origin: String,
}

pub fn encode(stream: u32, kind: u8, payload: &[u8]) -> Vec<u8> {
    let mut frame = Vec::with_capacity(5 + payload.len());
    frame.extend_from_slice(&stream.to_be_bytes());
    frame.push(kind);
    frame.extend_from_slice(payload);
    frame
}

pub fn decode(frame: &[u8]) -> Option<(u32, u8, &[u8])> {
    let (head, payload) = frame.split_at_checked(5)?;
    Some((u32::from_be_bytes(head[..4].try_into().ok()?), head[4], payload))
}

/// Stable public name for a host, derived from its secret.
pub fn host_id(secret: &str) -> String {
    hex::encode(&Sha256::digest(secret.as_bytes())[..8])
}

/// A host secret is 64 lowercase hex characters (32 random bytes).
pub fn valid_secret(secret: &str) -> bool {
    secret.len() == 64 && secret.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// Headers that belong to one connection and must not cross the tunnel.
pub fn hop_by_hop(name: &str) -> bool {
    matches!(name.to_ascii_lowercase().as_str(),
        "connection" | "keep-alive" | "proxy-connection" | "proxy-authenticate" | "proxy-authorization"
        | "te" | "trailer" | "transfer-encoding" | "upgrade")
}

/// Domain (and port) of a relay URL such as `https://relay.example.com`.
pub fn relay_domain(server: &str) -> Option<String> {
    let rest = server.strip_prefix("https://").or_else(|| server.strip_prefix("http://"))?;
    let domain = rest.trim_end_matches('/');
    (!domain.is_empty() && !domain.contains(['/', '?', '#', '@', ' '])).then(|| domain.to_ascii_lowercase())
}

/// Public origin phones use for a host on this relay.
pub fn public_origin(server: &str, secret: &str) -> Option<String> {
    let scheme = if server.starts_with("http://") { "http" } else { "https" };
    Some(format!("{scheme}://{}.{}", host_id(secret), relay_domain(server)?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames_and_names() {
        let frame = encode(7, DATA, b"abc");
        assert_eq!(decode(&frame), Some((7, DATA, &b"abc"[..])));
        assert_eq!(decode(&[0, 1]), None);
        let secret = "a".repeat(64);
        assert!(valid_secret(&secret) && !valid_secret("A".repeat(64).as_str()));
        assert_eq!(host_id(&secret).len(), 16);
        assert_eq!(public_origin("https://relay.example.com/", &secret).unwrap(),
            format!("https://{}.relay.example.com", host_id(&secret)));
        assert_eq!(relay_domain("https://a/b"), None);
    }
}
