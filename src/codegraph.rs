//! Opt-in colbymchenry/codegraph: leo only detects the CLI, never installs it.

use serde_json::json;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

pub const INSTALL: &str = "npm i -g @colbymchenry/codegraph";

fn binary() -> Option<PathBuf> {
    crate::env::resolve("codegraph", "")
}

pub fn installed() -> bool {
    binary().is_some()
}

/// The server serves the agent's working directory, so it needs no project argument.
pub fn mcp_server(settings: &crate::state::Settings, _project_dir: &str, worker: bool) -> Option<serde_json::Value> {
    decide(&settings.code_graph, worker, binary())
}

fn decide(mode: &str, worker: bool, bin: Option<PathBuf>) -> Option<serde_json::Value> {
    if mode == "off" || (mode == "leads" && worker) || !matches!(mode, "leads" | "all") {
        return None;
    }
    Some(json!({
        "command": bin?.to_string_lossy(),
        "args": ["serve", "--mcp", "--no-telemetry"],
        "env": { "CODEGRAPH_TELEMETRY": "0", "DO_NOT_TRACK": "1" },
    }))
}

pub fn indexed(project_dir: &str) -> bool {
    Path::new(project_dir).join(".codegraph").is_dir()
}

/// The server does not index on its own, so build the graph once per project per run.
pub fn ensure_index(project_dir: &str) {
    static DONE: OnceLock<Mutex<HashSet<String>>> = OnceLock::new();
    let Some(bin) = binary() else { return };
    if indexed(project_dir) || !DONE.get_or_init(Default::default).lock().unwrap().insert(project_dir.to_string()) {
        return;
    }
    let dir = project_dir.to_string();
    std::thread::spawn(move || {
        use std::os::unix::process::CommandExt;
        let Ok(mut child) = std::process::Command::new(bin)
            .args(["init", &dir])
            .env("PATH", crate::env::login_path())
            .env("CODEGRAPH_TELEMETRY", "0")
            .env("DO_NOT_TRACK", "1")
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .process_group(0)
            .spawn()
        else {
            return;
        };
        let deadline = Instant::now() + Duration::from_secs(300);
        loop {
            match child.try_wait() {
                Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(200)),
                Ok(None) | Err(_) => {
                    crate::core::kill_group(child.id());
                    let _ = child.wait();
                    return;
                }
                Ok(Some(_)) => return,
            }
        }
    });
}

/// The CLI version once read; the first call starts the read off the caller's thread and returns None until it lands.
pub fn status() -> Option<String> {
    static VERSION: Mutex<Option<String>> = Mutex::new(None);
    static STARTED: std::sync::Once = std::sync::Once::new();
    STARTED.call_once(|| {
        if let Some(bin) = binary() {
            std::thread::spawn(move || {
                let out = std::process::Command::new(bin).arg("--version").output().ok()?;
                let text = String::from_utf8_lossy(&out.stdout).trim().to_string();
                *VERSION.lock().ok()? = Some(text).filter(|t| !t.is_empty());
                Some(())
            });
        }
    });
    VERSION.lock().ok()?.clone()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bin() -> Option<PathBuf> {
        Some(PathBuf::from("/fake/codegraph"))
    }

    #[test]
    fn off_never_runs() {
        assert!(decide("off", false, bin()).is_none());
        assert!(decide("", false, bin()).is_none());
    }

    #[test]
    fn leads_skips_workers() {
        assert!(decide("leads", true, bin()).is_none());
        let v = decide("leads", false, bin()).unwrap();
        assert_eq!(v["command"], "/fake/codegraph");
        assert_eq!(v["args"][0], "serve");
        assert_eq!(v["env"]["CODEGRAPH_TELEMETRY"], "0");
    }

    #[test]
    fn all_includes_workers() {
        assert!(decide("all", true, bin()).is_some());
    }

    #[test]
    fn missing_binary_gives_none() {
        assert!(decide("all", false, None).is_none());
    }
}
