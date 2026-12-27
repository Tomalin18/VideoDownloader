//! Keeps the engine running inside the host app: starts it once setup is
//! complete, restarts it after settings change or an unexpected stop, and
//! stops it cleanly (downloads are requeued) when the app quits.

use serde::Serialize;
use std::net::{IpAddr, Ipv4Addr};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};
use video_core::config::HostConfig;

use crate::{launch, Settings};

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "state", content = "detail", rename_all = "snake_case")]
pub enum Status {
    /// Waiting for setup (no library or HTTPS address yet).
    NeedsSetup,
    Starting,
    Running,
    /// Stopped unexpectedly; restarting after a short delay.
    Restarting,
    /// Cannot start (library missing, port in use…); retried periodically.
    Failed(String),
    Stopped,
}

struct Shared {
    config: Mutex<HostConfig>,
    status: Mutex<Status>,
    generation: AtomicU64,
    running: AtomicBool,
}

pub struct Supervisor {
    shared: Arc<Shared>,
    worker: Mutex<Option<JoinHandle<()>>>,
}

/// Engine settings for the host app: loopback only, reached through the HTTPS proxy.
pub fn host_settings(state: &std::path::Path, config: &HostConfig, detector: Option<PathBuf>) -> Option<Settings> {
    let loopback = IpAddr::V4(Ipv4Addr::LOCALHOST);
    Some(Settings {
        library: Some(config.library.clone()?),
        volume: PathBuf::new(),
        state: state.to_path_buf(),
        bind: loopback,
        port: config.port?,
        peers: vec!["127.0.0.1".into()],
        hosts: None,
        public_url: Some(config.primary_origin()?),
        extra_origins: config.origins().into_iter().skip(1).collect(),
        trusted_proxy: Some(loopback),
        detector,
        lan: config.lan,
        lan_port: 8443,
    })
}

impl Supervisor {
    pub fn start(state: PathBuf, config: HostConfig, detector: Option<PathBuf>) -> Self {
        let shared = Arc::new(Shared {
            config: Mutex::new(config),
            status: Mutex::new(Status::Starting),
            generation: AtomicU64::new(0),
            running: AtomicBool::new(true),
        });
        let worker_shared = shared.clone();
        let worker = thread::Builder::new().name("video-supervisor".into())
            .spawn(move || supervise(worker_shared, state, detector)).expect("supervisor thread");
        Self { shared, worker: Mutex::new(Some(worker)) }
    }

    pub fn status(&self) -> Status {
        self.shared.status.lock().unwrap().clone()
    }

    /// Applies new settings by restarting the engine.
    pub fn reconfigure(&self, config: HostConfig) {
        *self.shared.config.lock().unwrap() = config;
        self.restart();
    }

    pub fn restart(&self) {
        self.shared.generation.fetch_add(1, Ordering::SeqCst);
    }

    /// Stops the engine and waits until downloads are requeued.
    pub fn shutdown(&self) {
        self.shared.running.store(false, Ordering::SeqCst);
        if let Some(worker) = self.worker.lock().unwrap().take() {
            let _ = worker.join();
        }
    }
}

fn set(shared: &Shared, status: Status) {
    *shared.status.lock().unwrap() = status;
}

fn wait(shared: &Shared, generation: u64, limit: Duration) {
    let deadline = Instant::now() + limit;
    while shared.running.load(Ordering::SeqCst) && shared.generation.load(Ordering::SeqCst) == generation && Instant::now() < deadline {
        thread::sleep(Duration::from_millis(200));
    }
}

fn supervise(shared: Arc<Shared>, state: PathBuf, detector: Option<PathBuf>) {
    let mut backoff = Duration::from_secs(1);
    while shared.running.load(Ordering::SeqCst) {
        let generation = shared.generation.load(Ordering::SeqCst);
        let config = shared.config.lock().unwrap().clone();
        let Some(settings) = host_settings(&state, &config, detector.clone()) else {
            set(&shared, Status::NeedsSetup);
            wait(&shared, generation, Duration::from_secs(5));
            continue;
        };
        if !settings.library.as_ref().is_some_and(|l| l.is_dir()) {
            set(&shared, Status::Failed("library_missing".into()));
            wait(&shared, generation, Duration::from_secs(5));
            continue;
        }
        set(&shared, Status::Starting);
        let instance = match launch(settings) {
            Ok(instance) => instance,
            Err(code) => {
                set(&shared, Status::Failed(code));
                wait(&shared, generation, Duration::from_secs(5));
                continue;
            }
        };
        set(&shared, Status::Running);
        let started = Instant::now();
        while shared.running.load(Ordering::SeqCst) && shared.generation.load(Ordering::SeqCst) == generation && !instance.is_finished() {
            thread::sleep(Duration::from_millis(200));
        }
        let crashed = instance.is_finished();
        instance.stop();
        if crashed && shared.running.load(Ordering::SeqCst) {
            set(&shared, Status::Restarting);
            if started.elapsed() > Duration::from_secs(60) {
                backoff = Duration::from_secs(1);
            }
            wait(&shared, generation, backoff);
            backoff = (backoff * 2).min(Duration::from_secs(30));
        }
    }
    set(&shared, Status::Stopped);
}
