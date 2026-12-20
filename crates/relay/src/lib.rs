//! Connection service (PRD M3).
//!
//! A host keeps one outbound WebSocket to the relay, so it works behind any
//! home router without port forwarding or a VPN. Each host gets its own HTTPS
//! subdomain (`https://<id>.<relay domain>`), which keeps `__Host-` device
//! cookies isolated per host. Phone requests are multiplexed over the tunnel as
//! numbered streams; response bodies use per-stream credit so one slow phone
//! never stalls another's video.
//!
//! The relay never stores media or credentials: device pairing and cookies are
//! still checked by the engine on the host.

pub mod client;
pub mod frame;
pub mod license;
pub mod server;
pub mod store;
pub mod billing;
