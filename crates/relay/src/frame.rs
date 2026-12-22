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

/// Streams one host may have open at once; the relay refuses more (see
/// `server`). The window budget below is sized against this so that every one of
/// up to `MAX_STREAMS` concurrent streams always gets at least [`MIN_WINDOW`].
pub const MAX_STREAMS: usize = 256;
/// Largest response-bytes-ahead window a stream may hold. The relay credits one
/// byte per byte the phone consumes, so steady-state throughput is bounded by
/// `window / RTT`; a small window throttles playback on high-latency relay links.
/// 4 MiB quadruples throughput over the original 1 MiB (measured: ~53→211 Mbps at
/// 150 ms RTT; see examples/window_bench.rs).
pub const WINDOW_SIZE: u32 = 4 * 1024 * 1024;
/// Floor every stream is guaranteed, however many are open. Kept tiny so that
/// `MAX_STREAMS * MIN_WINDOW` is far below [`WINDOW_BUDGET`] — the reserve that
/// lets all `MAX_STREAMS` streams fit at once, none ever refused.
pub const MIN_WINDOW: u32 = 64 * 1024;
/// Hard ceiling on the window bytes a single host's streams may hold at once,
/// across *every* stream. This caps per-host buffering on the relay at 256 MiB
/// regardless of stream count (the controller's requirement). Every window is
/// charged against it; see [`window_for`].
pub const WINDOW_BUDGET: usize = 256 * 1024 * 1024;
/// Budget left for *upgrades* beyond the per-stream floor, shared across a host's
/// streams. The floor for all `MAX_STREAMS` streams is set aside up front
/// (`MAX_STREAMS * MIN_WINDOW`), so a stream always gets its floor; the rest funds
/// windows up to [`WINDOW_SIZE`]. Charging only upgrades keeps the arithmetic to
/// one counter while guaranteeing the floor.
pub const UPGRADE_BUDGET: usize = WINDOW_BUDGET - MAX_STREAMS * MIN_WINDOW as usize;
// The floor reserve must be far below the budget so upgrades remain worthwhile
// and every stream still fits; 256 * 64 KiB = 16 MiB is 1/16 of the 256 MiB cap.
const _: () = assert!(MAX_STREAMS * MIN_WINDOW as usize * 8 <= WINDOW_BUDGET);
const _: () = assert!(MIN_WINDOW < WINDOW_SIZE);

/// The window (bytes) a new stream gets, given the upgrade bytes already reserved
/// by the host's active streams. Every stream gets at least [`MIN_WINDOW`] — its
/// floor is always available, because the budget sets aside `MAX_STREAMS` floors —
/// plus a share of the shared [`UPGRADE_BUDGET`], up to a full [`WINDOW_SIZE`].
/// So a stream is *never refused*: when the upgrade budget is spent it still gets
/// the floor and keeps working, just slower. Because every window (floor plus its
/// upgrade) is charged to [`WINDOW_BUDGET`] and at most `MAX_STREAMS` streams run
/// at once, the reserved total — the relay's per-host buffering — never exceeds
/// the cap. Returns the whole window; the caller charges `window - MIN_WINDOW`
/// (the upgrade) to the shared counter.
pub fn window_for(reserved_upgrade: usize) -> usize {
    let room = UPGRADE_BUDGET.saturating_sub(reserved_upgrade);
    let upgrade = room.min(WINDOW_SIZE as usize - MIN_WINDOW as usize);
    MIN_WINDOW as usize + upgrade
}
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
/// Host-facing header the relay client stamps so the engine can tell a request
/// arrived over the relay. Stripped from phone-supplied headers on the way in so
/// a phone cannot forge it; trusted by the engine only from its loopback proxy.
pub const VIA_HEADER: &str = "x-reelden-via";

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

    #[test]
    fn window_shrinks_but_never_refuses() {
        let full = WINDOW_SIZE as usize;
        let min = MIN_WINDOW as usize;
        let upgrade = full - min; // the upgrade a full window costs
        // Full window while the upgrade budget has room for one.
        assert_eq!(window_for(0), full);
        assert_eq!(window_for(UPGRADE_BUDGET - upgrade), full); // exactly the last full slot
        // One byte less upgrade room shrinks the window by exactly that byte —
        // the stream still runs, just slightly smaller. (The mutation that caps
        // the window below the floor, or returns 0, must turn this red.)
        assert_eq!(window_for(UPGRADE_BUDGET - upgrade + 1), full - 1);
        // Upgrade budget spent: every further stream still gets its floor, never
        // 0, so a stream is never reset for lack of budget.
        assert_eq!(window_for(UPGRADE_BUDGET), min);
        assert_eq!(window_for(UPGRADE_BUDGET + 1), min);
        assert_eq!(window_for(UPGRADE_BUDGET * 2), min);
        // Never above a full window, never below the floor, whatever the input.
        for r in [0, min, upgrade, UPGRADE_BUDGET / 2, UPGRADE_BUDGET, usize::MAX] {
            let w = window_for(r);
            assert!((min..=full).contains(&w), "window {w} out of [{min}, {full}] at reserved_upgrade={r}");
        }

        // Worst case: MAX_STREAMS streams open greedily, each charging its upgrade
        // (window − floor) to the shared upgrade budget while its floor comes from
        // the reserve. The per-host reserved total — floors + upgrades — never
        // exceeds WINDOW_BUDGET, and no stream is ever refused.
        let mut reserved_upgrade = 0usize;
        let mut total = 0usize;
        for n in 1..=MAX_STREAMS {
            let w = window_for(reserved_upgrade);
            assert!(w >= min, "stream {n} was refused (window {w})");
            reserved_upgrade += w - min;
            total += w;
            assert!(total <= WINDOW_BUDGET, "stream {n} pushed the reserved total over the budget: {total}");
        }
        // Greedy arrivals saturate the whole budget across exactly MAX_STREAMS
        // streams: MAX_STREAMS floors plus the full upgrade budget.
        assert_eq!(total, WINDOW_BUDGET, "MAX_STREAMS greedy grants reserve exactly the budget");
        assert_eq!(reserved_upgrade, UPGRADE_BUDGET, "upgrade reserve is fully spent");
    }
}
