//! `video-relay` — connection service binary.
//!
//! ```text
//! RELAY_DOMAIN=relay.example.com RELAY_LISTEN=127.0.0.1:7000 [RELAY_ACCESS=key] video-relay
//! ```
//! Put it behind a TLS terminator with a wildcard certificate for the domain.
//!
//! `video-relay connect` runs the host side without the desktop app (servers, NAS):
//! ```text
//! RELAY_SERVER=https://relay.example.com RELAY_SECRET=<64 hex> RELAY_LOCAL_PORT=8765 video-relay connect
//! ```

use std::net::SocketAddr;
use video_relay::server::{router, Config};

fn var(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|v| !v.trim().is_empty())
}

fn main() {
    if std::env::args().nth(1).as_deref() == Some("connect") {
        connect();
    } else {
        tokio::runtime::Runtime::new().expect("runtime").block_on(serve());
    }
}

fn connect() {
    let (Some(server), Some(secret)) = (var("RELAY_SERVER"), var("RELAY_SECRET")) else {
        eprintln!("RELAY_SERVER and RELAY_SECRET are required");
        std::process::exit(2);
    };
    if !video_relay::frame::valid_secret(&secret) {
        eprintln!("RELAY_SECRET must be 64 lowercase hex characters");
        std::process::exit(2);
    }
    let Some(local_port) = var("RELAY_LOCAL_PORT").unwrap_or_else(|| "8765".into()).parse().ok() else {
        eprintln!("RELAY_LOCAL_PORT must be a port number");
        std::process::exit(2);
    };
    let origin = video_relay::frame::public_origin(&server, &secret).unwrap_or_default();
    eprintln!("public address: {origin}");
    let handle = video_relay::client::spawn(video_relay::client::Config { server, secret, access: var("RELAY_ACCESS"), local_port });
    let mut last = None;
    loop {
        let status = handle.status();
        if last.as_ref() != Some(&status) {
            eprintln!("{status:?}");
            last = Some(status);
        }
        std::thread::sleep(std::time::Duration::from_millis(500));
    }
}

async fn serve() {
    let Some(domain) = var("RELAY_DOMAIN").map(|d| d.trim().to_ascii_lowercase()) else {
        eprintln!("RELAY_DOMAIN is required, e.g. relay.example.com");
        std::process::exit(2);
    };
    let listen: SocketAddr = match var("RELAY_LISTEN").unwrap_or_else(|| "127.0.0.1:7000".into()).parse() {
        Ok(listen) => listen,
        Err(_) => {
            eprintln!("RELAY_LISTEN must be ADDRESS:PORT");
            std::process::exit(2);
        }
    };
    let scheme = if var("RELAY_INSECURE").as_deref() == Some("1") { "http" } else { "https" };
    let config = Config { domain, access: var("RELAY_ACCESS"), scheme: scheme.into() };
    let listener = match tokio::net::TcpListener::bind(listen).await {
        Ok(listener) => listener,
        Err(e) => {
            eprintln!("cannot listen on {listen}: {e}");
            std::process::exit(1);
        }
    };
    eprintln!("relay for *.{} on {listen}", config.domain);
    let shutdown = async {
        #[cfg(unix)]
        {
            let mut term = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()).expect("signal");
            tokio::select! { _ = tokio::signal::ctrl_c() => {}, _ = term.recv() => {} }
        }
        #[cfg(not(unix))]
        let _ = tokio::signal::ctrl_c().await;
    };
    if let Err(e) = axum::serve(listener, router(config)).with_graceful_shutdown(shutdown).await {
        eprintln!("relay stopped: {e}");
        std::process::exit(1);
    }
}
