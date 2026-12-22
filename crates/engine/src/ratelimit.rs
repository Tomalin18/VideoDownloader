//! Per-client token-bucket rate limiting for the public pairing endpoints.
//!
//! `/api/pairing/claim` and `/api/pairing/status` are the only unauthenticated
//! write/poll endpoints, so an unpaired caller can reach them. The pairing secret
//! has 256 bits of entropy and a 600 s lifetime, so online guessing is already
//! infeasible; this limiter is defence-in-depth against request floods (DB-lock
//! pressure, log noise) and caps the online-guessing surface at almost no cost.
//!
//! A bucket holds up to `capacity` tokens and refills at `refill_per_sec`. Each
//! allowed request spends one token; when the bucket is empty the request is
//! refused. The normal pairing flow polls `/status` roughly every 1.5 s (≈0.67/s)
//! while waiting for approval, well under the refill rate, so a legitimate device
//! is never throttled; the capacity gives a comfortable burst (and headroom for a
//! few devices pairing at once behind a shared relay address).
//!
//! The clock is passed in by the caller so the behaviour is deterministic in tests.

use std::collections::HashMap;
use std::net::IpAddr;
use std::time::{Duration, Instant};

/// Burst capacity: the most requests one client may make back-to-back.
pub const PAIRING_CAPACITY: f64 = 120.0;
/// Sustained refill rate (tokens per second) once the burst is spent.
pub const PAIRING_REFILL_PER_SEC: f64 = 2.0;

/// A full, idle bucket older than this is dropped so memory stays bounded.
const IDLE_EVICTION: Duration = Duration::from_secs(900);

#[derive(Clone, Copy)]
struct Bucket {
    tokens: f64,
    updated: Instant,
}

/// A token-bucket limiter keyed by client address.
pub struct Limiter {
    capacity: f64,
    refill_per_sec: f64,
    buckets: HashMap<IpAddr, Bucket>,
}

impl Limiter {
    pub fn new(capacity: f64, refill_per_sec: f64) -> Self {
        Self { capacity, refill_per_sec, buckets: HashMap::new() }
    }

    /// The limiter used for the public pairing endpoints.
    pub fn pairing() -> Self {
        Self::new(PAIRING_CAPACITY, PAIRING_REFILL_PER_SEC)
    }

    /// Records a request from `key` at `now`, returning whether it is allowed.
    /// A refused request spends nothing, so a client that keeps hammering an empty
    /// bucket still recovers exactly one request per `1/refill_per_sec` seconds.
    pub fn allow(&mut self, key: IpAddr, now: Instant) -> bool {
        self.evict_idle(now);
        let capacity = self.capacity;
        let refill = self.refill_per_sec;
        let bucket = self.buckets.entry(key).or_insert(Bucket { tokens: capacity, updated: now });
        // Refill for the elapsed time, capped at capacity. `saturating_duration_since`
        // keeps a non-monotonic or out-of-order `now` from adding spurious tokens.
        let elapsed = now.saturating_duration_since(bucket.updated).as_secs_f64();
        bucket.tokens = (bucket.tokens + elapsed * refill).min(capacity);
        bucket.updated = now;
        if bucket.tokens >= 1.0 {
            bucket.tokens -= 1.0;
            true
        } else {
            false
        }
    }

    /// Drops buckets that have been full (so they constrain nothing) for a while,
    /// bounding memory for a host that is reached by many distinct addresses.
    fn evict_idle(&mut self, now: Instant) {
        let capacity = self.capacity;
        self.buckets.retain(|_, b| {
            let elapsed = now.saturating_duration_since(b.updated).as_secs_f64();
            let refilled = (b.tokens + elapsed * capacity).min(capacity);
            !(refilled >= capacity && now.saturating_duration_since(b.updated) >= IDLE_EVICTION)
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::Ipv4Addr;

    fn ip(n: u8) -> IpAddr {
        IpAddr::V4(Ipv4Addr::new(10, 0, 0, n))
    }

    #[test]
    fn allows_a_burst_up_to_capacity_then_refuses() {
        let mut limiter = Limiter::new(5.0, 1.0);
        let start = Instant::now();
        // Five back-to-back requests at the same instant are allowed, the sixth is not.
        for i in 0..5 {
            assert!(limiter.allow(ip(1), start), "request {i} within capacity must pass");
        }
        assert!(!limiter.allow(ip(1), start), "the request past capacity must be refused");
    }

    #[test]
    fn refills_over_time_at_the_configured_rate() {
        let mut limiter = Limiter::new(5.0, 1.0);
        let start = Instant::now();
        for _ in 0..5 {
            assert!(limiter.allow(ip(1), start));
        }
        assert!(!limiter.allow(ip(1), start));
        // After two seconds, two tokens are back: exactly two more requests pass.
        let later = start + Duration::from_secs(2);
        assert!(limiter.allow(ip(1), later));
        assert!(limiter.allow(ip(1), later));
        assert!(!limiter.allow(ip(1), later), "only the refilled tokens are available");
    }

    #[test]
    fn keys_are_independent() {
        let mut limiter = Limiter::new(1.0, 1.0);
        let now = Instant::now();
        assert!(limiter.allow(ip(1), now));
        assert!(!limiter.allow(ip(1), now), "first client is now empty");
        assert!(limiter.allow(ip(2), now), "a different client has its own bucket");
    }

    #[test]
    fn normal_status_polling_is_never_throttled() {
        // The waiting phone polls /status about every 1.5 s. Over a full ten-minute
        // pairing window that cadence must never be refused by the pairing limiter.
        let mut limiter = Limiter::pairing();
        let start = Instant::now();
        let mut now = start;
        for i in 0..400 {
            assert!(limiter.allow(ip(7), now), "poll {i} at 1.5 s cadence must pass");
            now += Duration::from_millis(1500);
        }
    }

    #[test]
    fn a_flood_from_one_client_is_capped() {
        // A client firing as fast as it can at a single instant is cut off once the
        // burst capacity is spent; it cannot exceed the configured ceiling.
        let mut limiter = Limiter::pairing();
        let now = Instant::now();
        let allowed = (0..10_000).filter(|_| limiter.allow(ip(9), now)).count();
        assert_eq!(allowed as f64, PAIRING_CAPACITY, "a same-instant flood is capped at the burst capacity");
    }
}
