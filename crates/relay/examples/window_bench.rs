//! Relay per-stream window benchmark (PR-2b).
//!
//! Measures how the per-stream flow-control window (`frame::WINDOW_SIZE`, the
//! initial send budget in `client.rs`) bounds relay throughput on a high-latency
//! link. The relay credits the host one byte for every byte the phone consumes,
//! so a host may keep at most `window` bytes in flight; steady-state throughput
//! is therefore `window / RTT` once the pipe is full. This harness makes that
//! relationship measurable without any real network.
//!
//! Topology (all on loopback):
//!
//!   phone (reqwest) --HTTP--> relay server --WS tunnel--> [latency pipe]
//!        --WS--> host client --HTTP--> mock engine (serves N bytes)
//!
//! The latency pipe adds a fixed one-way delay to the host<->relay tunnel in
//! both directions **without throttling bandwidth** (reads keep draining the
//! socket while earlier bytes wait), so it models a fat, high-RTT link where our
//! window — not the link — is the bottleneck. The phone<->relay and
//! engine<->host legs are instant loopback, so the number isolates our window's
//! contribution; a real deployment adds the phone's own leg on top.
//!
//! Run (one process per data point, so there is no cross-run warmup):
//!
//!   WINDOW_MIB=1 RTT_MS=100 SIZE_MIB=16 cargo run --release -p video-relay --example window_bench
//!   WINDOW_MIB=4 RTT_MS=100 SIZE_MIB=16 cargo run --release -p video-relay --example window_bench
//!
//! Prints one CSV-ish line: window, rtt, size, ttfb_ms, total_ms, mbps.

use std::net::SocketAddr;
use std::time::{Duration, Instant};

use axum::body::Body;
use axum::routing::get;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

fn env_usize(key: &str, default: usize) -> usize {
    std::env::var(key).ok().and_then(|v| v.parse().ok()).unwrap_or(default)
}

#[tokio::main(flavor = "multi_thread", worker_threads = 4)]
async fn main() {
    let window_mib = env_usize("WINDOW_MIB", 1);
    let rtt_ms = env_usize("RTT_MS", 100) as u64;
    let size_mib = env_usize("SIZE_MIB", 16);
    // STREAMS>1 switches to the budget-cap demo: that many concurrent streams on
    // the real (unpinned) window path, reporting the peak reserved full-window
    // budget. STREAMS=1 is the single-stream throughput sweep (window pinned by
    // WINDOW_MIB).
    let streams_n = env_usize("STREAMS", 1);
    let window = window_mib * 1024 * 1024;
    let size = size_mib * 1024 * 1024;
    // One-way delay each direction; credit round-trip is therefore ~RTT.
    let one_way = Duration::from_millis(rtt_ms / 2);

    // 1) Mock engine: answers any path with `size` zero bytes, streamed in 64 KiB
    //    pieces so the host client pulls it like a real file.
    let engine = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let engine_port = engine.local_addr().unwrap().port();
    tokio::spawn(async move {
        let app = axum::Router::new().fallback(get(move || async move {
            let piece = vec![0u8; 64 * 1024];
            let count = size.div_ceil(piece.len());
            let stream = futures_util::stream::iter(
                (0..count).map(move |_| Ok::<_, std::io::Error>(axum::body::Bytes::from(piece.clone()))),
            );
            Body::from_stream(stream)
        }));
        axum::serve(engine, app).await.unwrap();
    });

    // 2) Relay server on its own domain.
    let secret = "a".repeat(64);
    let id = video_relay::frame::host_id(&secret);
    // The host client dials the pipe at `127.0.0.1:<port>`, so its Host header is
    // `127.0.0.1` once the router strips the port; the relay's domain must match
    // that for the tunnel to route. Phones then live at `<id>.127.0.0.1`.
    let domain = "127.0.0.1".to_string();
    let relay = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let relay_port = relay.local_addr().unwrap().port();
    let relay_app = video_relay::server::router(video_relay::server::Config {
        domain: domain.clone(),
        scheme: "http".into(),
        ..Default::default()
    });
    tokio::spawn(async move {
        axum::serve(relay, relay_app.into_make_service_with_connect_info::<SocketAddr>()).await.unwrap();
    });

    // 3) Latency pipe in front of the relay: the host client dials this, it
    //    forwards to the relay with a fixed one-way delay each direction.
    let pipe = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let pipe_port = pipe.local_addr().unwrap().port();
    tokio::spawn(async move {
        loop {
            let Ok((inbound, _)) = pipe.accept().await else { break };
            let Ok(outbound) = tokio::net::TcpStream::connect(("127.0.0.1", relay_port)).await else { continue };
            let (ri, wi) = inbound.into_split();
            let (ro, wo) = outbound.into_split();
            tokio::spawn(delay_pipe(ri, wo, one_way));
            tokio::spawn(delay_pipe(ro, wi, one_way));
        }
    });

    // 4) Host client, pointed at the pipe. The cap demo uses the real window path
    //    (window: None); the throughput sweep pins the window.
    let handle = video_relay::client::spawn(video_relay::client::Config {
        server: format!("http://127.0.0.1:{pipe_port}"),
        secret: secret.clone(),
        access: None,
        license: None,
        local_port: engine_port,
        window: if streams_n > 1 { None } else { Some(window) },
    });
    // Wait until the tunnel registers (its handshake crosses the latency pipe).
    let online = Instant::now();
    loop {
        if matches!(handle.status(), video_relay::client::Status::Online(_)) {
            break;
        }
        if online.elapsed() > Duration::from_secs(15) {
            eprintln!("host never came online");
            std::process::exit(1);
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    let get = |path: String| {
        let url = format!("http://127.0.0.1:{relay_port}/stream/{path}");
        let host = format!("{id}.{domain}");
        async move {
            // Phone GETs the relay on loopback, carrying the host subdomain as the
            // Host header (hyper keeps a user-set Host), which routes to our tunnel.
            let client = reqwest::Client::builder().build().unwrap();
            let start = Instant::now();
            let mut response = client.get(url).header(reqwest::header::HOST, host).send().await.unwrap();
            assert!(response.status().is_success(), "relay returned {}", response.status());
            let mut ttfb = None;
            let mut got = 0usize;
            while let Some(chunk) = response.chunk().await.unwrap() {
                if ttfb.is_none() {
                    ttfb = Some(start.elapsed());
                }
                got += chunk.len();
            }
            (ttfb.unwrap_or(start.elapsed()), start.elapsed(), got)
        }
    };

    if streams_n > 1 {
        // Cap demo: open STREAMS concurrent streams and sample the reserved window
        // budget (every stream's floor plus its upgrade) while they are in flight.
        // No stream is ever refused — each gets at least its floor — so every one
        // completes; each returns its own throughput, and we also report the
        // per-stream window distribution the allocator produces at this concurrency.
        let relay_port_c = relay_port;
        let id_c = id.clone();
        let domain_c = domain.clone();
        let tasks: Vec<_> = (0..streams_n).map(|i| {
            let (id, domain) = (id_c.clone(), domain_c.clone());
            tokio::spawn(async move {
                let client = reqwest::Client::builder().build().unwrap();
                let start = Instant::now();
                let resp = client.get(format!("http://127.0.0.1:{relay_port_c}/stream/x/{i}"))
                    .header(reqwest::header::HOST, format!("{id}.{domain}")).send().await;
                let Ok(mut resp) = resp else { return None };
                if !resp.status().is_success() { return None }
                let mut got = 0usize;
                while let Ok(Some(chunk)) = resp.chunk().await { got += chunk.len(); }
                let secs = start.elapsed().as_secs_f64();
                Some((got as f64 * 8.0 / (secs * 1_000_000.0), got))
            })
        }).collect();
        let mut peak = 0usize;
        let deadline = Instant::now() + Duration::from_secs(120);
        while !tasks.iter().all(|t| t.is_finished()) && Instant::now() < deadline {
            peak = peak.max(handle.reserved_window());
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
        let mut mbps: Vec<f64> = Vec::new();
        for task in tasks {
            if let Some((rate, _)) = task.await.unwrap_or(None) { mbps.push(rate); }
        }
        let ok = mbps.len();
        mbps.sort_by(|a, b| a.total_cmp(b));
        let median = if mbps.is_empty() { 0.0 } else { mbps[mbps.len() / 2] };
        let (min_mbps, max_mbps) = (mbps.first().copied().unwrap_or(0.0), mbps.last().copied().unwrap_or(0.0));
        let agg: f64 = mbps.iter().sum();
        let mib = 1024 * 1024;
        let budget = video_relay::frame::WINDOW_BUDGET;
        let full = video_relay::frame::WINDOW_SIZE as usize;
        let min_w = video_relay::frame::MIN_WINDOW as usize;
        // Worst-case per-stream window distribution: all STREAMS streams open at
        // once (none finished), each granted greedily by frame::window_for. This is
        // what the allocator hands out at peak concurrency; live grants are never
        // smaller (finished streams free budget for later ones).
        let mut reserved_upgrade = 0usize;
        let (mut n_full, mut n_mid, mut n_floor, mut dist_total) = (0usize, 0usize, 0usize, 0usize);
        for _ in 0..streams_n {
            let w = video_relay::frame::window_for(reserved_upgrade);
            reserved_upgrade += w - min_w;
            dist_total += w;
            if w == full { n_full += 1; } else if w == min_w { n_floor += 1; } else { n_mid += 1; }
        }
        println!("streams={streams_n} ok={ok} rtt_ms={rtt_ms} size_mib={size_mib} \
            peak_reserved_mib={} budget_mib={} cap_ok={}",
            peak / mib, budget / mib, peak <= budget);
        println!("window_dist (worst case, all concurrent): full_4mib={n_full} mid={n_mid} \
            floor_64kib={n_floor} dist_total_mib={} <= budget_mib={}",
            dist_total / mib, budget / mib);
        println!("throughput: agg_mbps={agg:.1} per_stream_min={min_mbps:.2} \
            median={median:.2} max={max_mbps:.2} (mbps ~= window/RTT)");
        // The whole point of the cap: the reserved total never exceeds the budget,
        // no matter how many streams are open at once.
        assert!(peak <= budget, "reserved window {peak} exceeded the budget {budget}");
        assert!(dist_total <= budget, "worst-case window distribution {dist_total} exceeded the budget {budget}");
        drop(handle);
        return;
    }

    let (ttfb, total, got) = get("x/0".into()).await;
    drop(handle);
    let mbps = (got as f64 * 8.0) / (total.as_secs_f64() * 1_000_000.0);
    println!("window_mib={window_mib} rtt_ms={rtt_ms} size_mib={size_mib} bytes={got} \
        ttfb_ms={:.0} total_ms={:.0} mbps={mbps:.1}",
        ttfb.as_secs_f64() * 1000.0, total.as_secs_f64() * 1000.0);
    assert_eq!(got, size, "short read");
}

/// Copies `from` -> `to`, releasing each buffer `delay` after it was read.
/// Reads continue while earlier buffers wait, so bandwidth is preserved and only
/// latency is added.
async fn delay_pipe(
    mut from: tokio::net::tcp::OwnedReadHalf,
    mut to: tokio::net::tcp::OwnedWriteHalf,
    delay: Duration,
) {
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<(Instant, Vec<u8>)>();
    let reader = tokio::spawn(async move {
        let mut buf = vec![0u8; 64 * 1024];
        loop {
            match from.read(&mut buf).await {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    if tx.send((Instant::now() + delay, buf[..n].to_vec())).is_err() {
                        break;
                    }
                }
            }
        }
    });
    let writer = tokio::spawn(async move {
        while let Some((release, bytes)) = rx.recv().await {
            tokio::time::sleep_until(tokio::time::Instant::from_std(release)).await;
            if to.write_all(&bytes).await.is_err() {
                break;
            }
        }
        let _ = to.shutdown().await;
    });
    let _ = reader.await;
    let _ = writer.await;
}
