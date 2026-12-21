//! Transitional remote access (M1): detect Tailscale and publish the engine over
//! Tailscale Serve HTTPS. M3 replaces this with our own direct + relay service.

use serde::Serialize;
use serde_json::Value;
use std::collections::HashSet;
use std::path::PathBuf;
use std::process::Command;
use std::time::Duration;

use crate::{run_with_timeout, Error, Result};

/// Ports tried in order; 443 is last because other services often hold it.
const HTTPS_PORTS: [u16; 4] = [8443, 10443, 9443, 443];

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum State {
    Missing,
    Stopped,
    Ready { dns: String },
}

pub fn binary() -> Option<PathBuf> {
    let candidates: &[&str] = if cfg!(windows) {
        &[r"C:\Program Files\Tailscale\tailscale.exe"]
    } else {
        &[
            "/usr/local/bin/tailscale",
            "/opt/homebrew/bin/tailscale",
            "/Applications/Tailscale.app/Contents/MacOS/Tailscale",
        ]
    };
    candidates.iter().map(PathBuf::from).find(|path| path.is_file())
}

/// The command-line tool. On macOS the app's own binary doubles as the CLI, but started
/// from another app it may open (and restart) the Tailscale app instead; the variable
/// keeps it a command.
fn command(binary: PathBuf) -> Command {
    let mut command = Command::new(binary);
    command.env("TAILSCALE_BE_CLI", "1");
    command
}

fn json(args: &[&str]) -> Result<Value> {
    let binary = binary().ok_or_else(|| Error::new("tailscale_missing"))?;
    let output = run_with_timeout(command(binary).args(args), Duration::from_secs(10))
        .map_err(|e| Error::with("tailscale_failed", e))?;
    serde_json::from_slice(&output.stdout).map_err(|_| Error::with("tailscale_failed", String::from_utf8_lossy(&output.stderr)))
}

pub fn state() -> State {
    if binary().is_none() {
        return State::Missing;
    }
    match json(&["status", "--json"]) {
        Ok(status) if status["BackendState"] == "Running" => match status["Self"]["DNSName"].as_str() {
            Some(dns) if !dns.is_empty() => State::Ready { dns: dns.trim_end_matches('.').to_string() },
            _ => State::Stopped,
        },
        _ => State::Stopped,
    }
}

fn origin(dns: &str, port: u16) -> String {
    if port == 443 { format!("https://{dns}") } else { format!("https://{dns}:{port}") }
}

/// Ports already served (background config and foreground sessions) and, per port,
/// the proxy target when it is a simple root proxy.
fn served(config: &Value, dns: &str) -> (HashSet<u16>, Vec<(u16, String)>) {
    let mut used = HashSet::new();
    let mut targets = Vec::new();
    let mut scopes = vec![config];
    if let Some(foreground) = config["Foreground"].as_object() {
        scopes.extend(foreground.values());
    }
    for scope in scopes {
        if let Some(tcp) = scope["TCP"].as_object() {
            used.extend(tcp.keys().filter_map(|port| port.parse::<u16>().ok()));
        }
        for port in HTTPS_PORTS {
            if let Some(proxy) = scope["Web"][format!("{dns}:{port}")]["Handlers"]["/"]["Proxy"].as_str() {
                targets.push((port, proxy.to_string()));
            }
        }
    }
    (used, targets)
}

/// Publishes `http://127.0.0.1:<local_port>` over HTTPS inside the tailnet and
/// returns the origin phones should use. Reuses an existing matching entry.
pub fn enable(local_port: u16) -> Result<String> {
    let State::Ready { dns } = state() else {
        return Err(Error::new(if binary().is_none() { "tailscale_missing" } else { "tailscale_stopped" }));
    };
    let target = format!("http://127.0.0.1:{local_port}");
    let config = json(&["serve", "status", "--json"]).unwrap_or(Value::Null);
    let (used, targets) = served(&config, &dns);
    if let Some((port, _)) = targets.iter().find(|(_, proxy)| proxy.trim_end_matches('/') == target) {
        return Ok(origin(&dns, *port));
    }
    let port = HTTPS_PORTS.into_iter().find(|port| !used.contains(port)).ok_or_else(|| Error::new("https_ports_busy"))?;
    let binary = binary().ok_or_else(|| Error::new("tailscale_missing"))?;
    let output = run_with_timeout(
        command(binary).args(["serve", "--bg", &format!("--https={port}"), &target]),
        Duration::from_secs(30),
    )
    .map_err(|e| Error::with("tailscale_failed", e))?;
    if output.status.success() {
        return Ok(origin(&dns, port));
    }
    let message = format!("{}{}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr));
    // Serve or HTTPS certificates may need a one-time approval in the tailnet admin page.
    if let Some(link) = message.split_whitespace().find(|word| word.starts_with("https://login.tailscale.com/")) {
        return Err(Error::with("tailscale_needs_approval", link));
    }
    Err(Error::with("tailscale_failed", message.trim()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn skips_ports_held_by_foreground_sessions() {
        let config: Value = serde_json::json!({
            "Foreground": {"x": {"TCP": {"443": {"HTTPS": true}},
                "Web": {"h.ts.net:443": {"Handlers": {"/": {"Proxy": "http://127.0.0.1:1"}}}}}},
            "TCP": {"8443": {"HTTPS": true}},
            "Web": {"h.ts.net:8443": {"Handlers": {"/": {"Proxy": "http://127.0.0.1:8766"}}}}
        });
        let (used, targets) = served(&config, "h.ts.net");
        assert!(used.contains(&443) && used.contains(&8443));
        assert!(targets.contains(&(8443, "http://127.0.0.1:8766".into())));
    }
}
