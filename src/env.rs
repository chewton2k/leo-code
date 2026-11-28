use std::io::{Read, Seek, SeekFrom};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

/// PATH from the user's login shell. Apps opened from Finder get only /usr/bin:/bin,
/// which would hide `claude`, `codex`, `git` and `gh` installed via Homebrew, npm or ~/.local.
pub fn login_path() -> &'static str {
    static PATH: OnceLock<String> = OnceLock::new();
    PATH.get_or_init(|| {
        let shell = std::env::var("SHELL").unwrap_or_else(|_| "/bin/zsh".into());
        let from_shell = (|| {
            let path = std::env::temp_dir().join(format!("leo-path-{}", std::process::id()));
            let mut output = std::fs::OpenOptions::new().read(true).write(true).create_new(true).open(&path).ok()?;
            std::fs::remove_file(&path).ok()?;
            let mut child = std::process::Command::new(shell)
                .args(["-lic", "printf '\\n__LEO__%s' \"$PATH\""])
                .stdin(std::process::Stdio::null())
                .stdout(output.try_clone().ok()?)
                .stderr(std::process::Stdio::null())
                .process_group(0)
                .spawn()
                .ok()?;
            let deadline = Instant::now() + Duration::from_secs(3);
            let status = loop {
                match child.try_wait() {
                    Ok(Some(status)) => break status,
                    Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(10)),
                    _ => {
                        crate::core::kill_group(child.id());
                        let _ = child.wait();
                        return None;
                    }
                }
            };
            if !status.success() {
                return None;
            }
            output.seek(SeekFrom::Start(0)).ok()?;
            let mut bytes = Vec::new();
            output.read_to_end(&mut bytes).ok()?;
            let s = String::from_utf8_lossy(&bytes);
            s.rsplit_once("__LEO__").map(|(_, p)| p.trim().to_string()).filter(|p| !p.is_empty())
        })();
        from_shell.unwrap_or_else(|| {
            let mut paths: Vec<PathBuf> = std::env::var_os("PATH").map(|p| std::env::split_paths(&p).collect()).unwrap_or_default();
            for dir in [
                "/opt/homebrew/bin",
                "/usr/local/bin",
                "~/.local/bin",
                "~/.cargo/bin",
                "~/.bun/bin",
                "~/.npm-global/bin",
                "/usr/bin",
                "/bin",
            ] {
                let path = expand_home(dir);
                if path.is_dir() && !paths.contains(&path) {
                    paths.push(path);
                }
            }
            std::env::join_paths(paths).unwrap_or_default().to_string_lossy().into_owned()
        })
    })
}

fn expand_home(path: &str) -> PathBuf {
    if path == "~" || path.starts_with("~/") {
        if let Some(home) = std::env::var_os("HOME") {
            return PathBuf::from(home).join(path.strip_prefix("~/").unwrap_or(""));
        }
    }
    PathBuf::from(path)
}

fn executable(path: &Path) -> bool {
    path.metadata().is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
}

pub fn resolve(program: &str, override_path: &str) -> Option<PathBuf> {
    if !override_path.is_empty() {
        let path = expand_home(override_path);
        if executable(&path) {
            return Some(path);
        }
    }
    std::env::split_paths(login_path()).map(|dir| dir.join(program)).find(|path| executable(path))
}

pub fn which(program: &str) -> bool {
    login_path().split(':').any(|d| std::path::Path::new(d).join(program).is_file())
}

#[cfg(test)]
mod tests {
    use super::*;

    struct TestFile(PathBuf);
    impl Drop for TestFile {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.0);
        }
    }

    #[test]
    fn resolve_override_and_fallback() {
        let path = std::env::temp_dir().join(format!("leo-env-test-{}", std::process::id()));
        std::fs::OpenOptions::new().write(true).create_new(true).open(&path).unwrap();
        let file = TestFile(path);
        std::fs::set_permissions(&file.0, std::fs::Permissions::from_mode(0o700)).unwrap();
        assert_eq!(resolve("sh", file.0.to_str().unwrap()), Some(file.0.clone()));
        assert_eq!(resolve("sh", "/nonexistent/leo-override"), resolve("sh", ""));
        assert!(resolve("sh", "").is_some());
    }

    #[test]
    fn expands_home_override() {
        let home = PathBuf::from(std::env::var_os("HOME").unwrap());
        let name = format!(".leo-env-test-{}", std::process::id());
        let path = home.join(&name);
        std::fs::OpenOptions::new().write(true).create_new(true).open(&path).unwrap();
        let file = TestFile(path);
        std::fs::set_permissions(&file.0, std::fs::Permissions::from_mode(0o700)).unwrap();
        assert_eq!(resolve("missing-leo-program", &format!("~/{name}")), Some(file.0.clone()));
    }
}
