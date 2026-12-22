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
use video_relay::server::{build, Config};

fn var(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|v| !v.trim().is_empty())
}

fn main() {
    if std::env::args().nth(1).as_deref() == Some("connect") {
        connect();
    } else if std::env::args().nth(1).as_deref() == Some("license") {
        license_command();
    } else {
        tokio::runtime::Runtime::new().expect("runtime").block_on(serve());
    }
}

/// `license keygen` prints a new signing key; `license issue <days> [account]`
/// signs a license with RELAY_LICENSE_KEY (beta testers, support).
fn license_command() {
    use video_relay::license::{now, License, Signer, PRO_QUOTA_GB};
    let args: Vec<String> = std::env::args().skip(2).collect();
    match args.first().map(String::as_str) {
        Some("keygen") => {
            let (key, _) = Signer::generate();
            println!("RELAY_LICENSE_KEY={key}");
        }
        Some("issue") => {
            let Some(signer) = var("RELAY_LICENSE_KEY").and_then(|k| Signer::from_base64(&k)) else {
                eprintln!("RELAY_LICENSE_KEY is required");
                std::process::exit(2);
            };
            let days: i64 = args.get(1).and_then(|d| d.parse().ok()).unwrap_or(30);
            let id = args.get(2).cloned().unwrap_or_else(|| format!("beta_{}", now()));
            println!("{}", signer.sign(&License { id, plan: "pro".into(), quota_gb: PRO_QUOTA_GB, expires: now() + days * 86_400 }));
        }
        _ => {
            eprintln!("usage: video-relay license keygen | license issue <days> [account]");
            std::process::exit(2);
        }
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
    let handle = video_relay::client::spawn(video_relay::client::Config {
        server, secret, access: var("RELAY_ACCESS"), license: var("RELAY_LICENSE"), local_port,
        window: None,
    });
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
    let license_key = var("RELAY_LICENSE_KEY");
    if license_key.as_deref().is_some_and(|key| video_relay::license::Signer::from_base64(key).is_none()) {
        eprintln!("RELAY_LICENSE_KEY is not a valid key (create one with: video-relay license keygen)");
        std::process::exit(2);
    }
    let config = Config {
        domain,
        access: var("RELAY_ACCESS"),
        scheme: scheme.into(),
        license_key,
        data: var("RELAY_DATA").map(std::path::PathBuf::from),
        stripe_secret: var("RELAY_STRIPE_WEBHOOK_SECRET"),
        payment_link: var("RELAY_PAYMENT_LINK"),
        portal_url: var("RELAY_PORTAL_URL"),
    };
    let listener = match tokio::net::TcpListener::bind(listen).await {
        Ok(listener) => listener,
        Err(e) => {
            eprintln!("cannot listen on {listen}: {e}");
            std::process::exit(1);
        }
    };
    eprintln!("relay for *.{} on {listen}", config.domain);
    // Host tunnels never close on their own, so shutdown waits at most 5 seconds.
    let signal = std::sync::Arc::new(tokio::sync::Notify::new());
    let notifier = signal.clone();
    tokio::spawn(async move {
        #[cfg(unix)]
        {
            let mut term = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()).expect("signal");
            tokio::select! { _ = tokio::signal::ctrl_c() => {}, _ = term.recv() => {} }
        }
        #[cfg(not(unix))]
        let _ = tokio::signal::ctrl_c().await;
        notifier.notify_waiters();
    });
    let shutdown = { let signal = signal.clone(); async move { signal.notified().await } };
    let (router, saver) = build(config);
    let deadline = async move {
        signal.notified().await;
        tokio::time::sleep(std::time::Duration::from_secs(5)).await;
    };
    let result = tokio::select! {
        result = axum::serve(listener, router).with_graceful_shutdown(shutdown) => result,
        _ = deadline => Ok(()),
    };
    saver.save();
    if let Err(e) = result {
        eprintln!("relay stopped: {e}");
        std::process::exit(1);
    }
}
