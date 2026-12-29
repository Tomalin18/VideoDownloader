//! Standalone engine service and command-line downloader.
//!
//!   video-engine                      serve (settings from VIDEO_* variables)
//!   video-engine download [-o DIR] URL...
//!   video-engine owner-link           private link pairing this computer's browser as owner

use std::path::PathBuf;
use std::process::ExitCode;
use video_engine::download::{self, Control, Tools};

fn detector() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let beside = exe.parent()?.join("detect-video.py");
    let repository = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../detect-video.py");
    // Debug builds can share a target directory with an older host bundle.
    let paths = if cfg!(debug_assertions) { [repository, beside] } else { [beside, repository] };
    paths.into_iter().find(|p| p.is_file())
}

fn serve() -> ExitCode {
    let mut settings = match video_engine::Settings::from_env() {
        Ok(settings) => settings,
        Err(name) => {
            eprintln!("invalid {name}");
            return ExitCode::from(2);
        }
    };
    settings.detector = settings.detector.or_else(detector);
    let instance = match video_engine::launch(settings) {
        Ok(instance) => instance,
        Err(code) => {
            eprintln!("cannot start: {code}");
            return ExitCode::FAILURE;
        }
    };
    let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().expect("runtime");
    runtime.block_on(async {
        #[cfg(unix)]
        {
            use tokio::signal::unix::{signal, SignalKind};
            let mut term = signal(SignalKind::terminate()).expect("signal");
            tokio::select! { _ = term.recv() => {}, _ = tokio::signal::ctrl_c() => {} }
        }
        #[cfg(not(unix))]
        let _ = tokio::signal::ctrl_c().await;
    });
    instance.stop();
    ExitCode::SUCCESS
}

fn download_cli(args: &[String]) -> ExitCode {
    let mut directory = PathBuf::from(std::env::var("VIDEO_VOLUME").unwrap_or_else(|_| "/Volumes/TomaSSD".into())).join("Videos");
    let mut urls = Vec::new();
    let mut audio = false;
    let mut iter = args.iter();
    while let Some(arg) = iter.next() {
        match arg.as_str() {
            "-o" => match iter.next() {
                Some(dir) => directory = PathBuf::from(dir),
                None => return usage(),
            },
            "-x" | "--audio" => audio = true,
            "-h" | "--help" => return usage(),
            url => urls.push(url.to_string()),
        }
    }
    if urls.is_empty() {
        return usage();
    }
    let tools = Tools::detect(detector(), Some(&video_core::config::state_dir()));
    let control = Control::default();
    let mut ok = true;
    for url in urls {
        if !(url.starts_with("http://") || url.starts_with("https://")) {
            eprintln!("請提供有效的 HTTP 或 HTTPS 網址。");
            return ExitCode::from(2);
        }
        let mut diag = video_engine::diagnostics::Diagnostics::new();
        // The standalone CLI never marks segments (that is an engine-side,
        // owner-controlled option); always pass `false`.
        let proxy_policy = std::sync::Arc::new(video_engine::proxy::Policy::production());
        ok &= download::download(&tools, &url, None, &directory, audio, false, proxy_policy, &control, &mut diag, &mut |line| println!("{line}"));
    }
    if ok { ExitCode::SUCCESS } else { ExitCode::FAILURE }
}

fn owner_link() -> ExitCode {
    let origin = std::env::var("VIDEO_PUBLIC_URL").unwrap_or_default();
    let state = video_core::config::state_dir();
    let result = video_core::devices::DeviceStore::open(&state)
        .and_then(|mut store| store.invite(&origin, None, video_core::devices::Role::Owner));
    let invitation = match result {
        Ok(invitation) => invitation,
        Err(error) => {
            eprintln!("{error}");
            return ExitCode::FAILURE;
        }
    };
    // The secret goes to a private file, never to the terminal or logs.
    let target = state.join("owner-pairing.html");
    let html = format!(
        "<!doctype html><html lang=\"zh-Hant\"><meta charset=\"utf-8\"><meta name=\"referrer\" content=\"no-referrer\"><a href=\"{}\">Pair</a></html>",
        invitation.url
    );
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    match options.open(&target).and_then(|mut file| std::io::Write::write_all(&mut file, html.as_bytes())) {
        Ok(()) => {
            println!("{}", target.display());
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}

fn usage() -> ExitCode {
    eprintln!("用法：video-engine [download [-o 儲存資料夾] [-x|--audio 只下載音訊] 網址… | owner-link]");
    ExitCode::from(2)
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        None | Some("serve") => serve(),
        Some("download") => download_cli(&args[1..]),
        Some("owner-link") => owner_link(),
        _ => usage(),
    }
}
