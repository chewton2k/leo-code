use std::ffi::OsStr;
use std::io::Read;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

fn drain(mut pipe: impl Read + Send + 'static, max: usize, tail: bool) -> (Arc<Mutex<Vec<u8>>>, std::thread::JoinHandle<()>) {
    let buf = Arc::new(Mutex::new(Vec::new()));
    let sink = buf.clone();
    let reader = std::thread::spawn(move || {
        let mut chunk = [0u8; 8192];
        loop {
            match pipe.read(&mut chunk) {
                Ok(n) if n > 0 => {
                    let mut b = sink.lock().unwrap();
                    if tail {
                        b.extend_from_slice(&chunk[..n]);
                        if b.len() > max.saturating_mul(2) {
                            let extra = b.len() - max;
                            b.drain(..extra);
                        }
                        continue;
                    }
                    let room = max.saturating_sub(b.len());
                    b.extend_from_slice(&chunk[..n.min(room)]);
                }
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                _ => break,
            }
        }
    });
    (buf, reader)
}

/// Lines of a provider's stdout as lossy UTF-8, so one invalid line cannot end the reader. Ends at EOF or a read error.
pub fn lines_lossy(mut reader: impl std::io::BufRead) -> impl Iterator<Item = String> {
    let mut buf = Vec::new();
    std::iter::from_fn(move || {
        buf.clear();
        reader.read_until(b'\n', &mut buf).ok().filter(|&n| n > 0).map(|_| String::from_utf8_lossy(&buf).into_owned())
    })
}

/// Run `cmd` in its own process group with stdin closed. Returns its exit status, stdout (first `max_bytes`) and stderr
/// (first 64 KB); the rest is read and dropped so the child never blocks on a full pipe. Past `limit` the whole group
/// is killed and the error kind is `TimedOut`.
pub fn run_capped(cmd: &mut Command, limit: Duration, max_bytes: usize) -> std::io::Result<(ExitStatus, Vec<u8>, Vec<u8>)> {
    run_with(cmd.stdin(Stdio::null()), None, limit, max_bytes, false)
}

/// `run_capped` that keeps the last `max_bytes` of stdout.
pub fn run_tail(cmd: &mut Command, limit: Duration, max_bytes: usize) -> std::io::Result<(ExitStatus, Vec<u8>, Vec<u8>)> {
    let (status, mut out, err) = run_with(cmd.stdin(Stdio::null()), None, limit, max_bytes, true)?;
    out.drain(..out.len().saturating_sub(max_bytes));
    Ok((status, out, err))
}

/// `run_capped` with `input` on stdin.
pub fn run_fed(cmd: &mut Command, input: &[u8], limit: Duration, max_bytes: usize) -> std::io::Result<(ExitStatus, Vec<u8>, Vec<u8>)> {
    run_with(cmd.stdin(Stdio::piped()), Some(input.to_vec()), limit, max_bytes, false)
}

pub fn run_until(cmd: &mut Command, limit: Duration, max_bytes: usize, stop: &AtomicBool) -> std::io::Result<(Option<ExitStatus>, Vec<u8>)> {
    let mut child = cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).process_group(0).spawn()?;
    let (out, reader) = drain(child.stdout.take().expect("stdout is piped"), max_bytes, false);
    let end = Instant::now() + limit;
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break Some(status);
        }
        if stop.load(Ordering::Relaxed) || Instant::now() >= end || out.lock().unwrap().len() >= max_bytes {
            unsafe { libc::kill(-(child.id() as i32), libc::SIGKILL) };
            let _ = child.wait();
            break None;
        }
        std::thread::sleep(Duration::from_millis(2));
    };
    let grace = Instant::now() + Duration::from_millis(100);
    while !reader.is_finished() && Instant::now() < grace {
        std::thread::sleep(Duration::from_millis(2));
    }
    let bytes = std::mem::take(&mut *out.lock().unwrap());
    Ok((status, bytes))
}

fn run_with(cmd: &mut Command, input: Option<Vec<u8>>, limit: Duration, max_bytes: usize, tail: bool) -> std::io::Result<(ExitStatus, Vec<u8>, Vec<u8>)> {
    let mut child = cmd.stdout(Stdio::piped()).stderr(Stdio::piped()).process_group(0).spawn()?;
    if let (Some(input), Some(mut pipe)) = (input, child.stdin.take()) {
        std::thread::spawn(move || {
            let _ = std::io::Write::write_all(&mut pipe, &input);
        });
    }
    let (out, out_reader) = drain(child.stdout.take().expect("stdout is piped"), max_bytes, tail);
    let (err, err_reader) = drain(child.stderr.take().expect("stderr is piped"), max_bytes.min(1 << 16), false);
    let end = Instant::now() + limit;
    let status = loop {
        match child.try_wait()? {
            Some(status) => break status,
            None if Instant::now() < end => std::thread::sleep(Duration::from_millis(2)),
            None => {
                unsafe { libc::kill(-(child.id() as i32), libc::SIGKILL) };
                let _ = child.wait();
                return Err(std::io::ErrorKind::TimedOut.into());
            }
        }
    };
    // A daemon that inherited the pipes must not hold the result hostage: keep what was read after a short grace.
    let grace = (Instant::now() + Duration::from_millis(100)).min(end);
    while !(out_reader.is_finished() && err_reader.is_finished()) && Instant::now() < grace {
        std::thread::sleep(Duration::from_millis(2));
    }
    let take = |buf: &Mutex<Vec<u8>>| std::mem::take(&mut *buf.lock().unwrap());
    Ok((status, take(&out), take(&err)))
}

/// PATH from the user's login shell. Apps opened from Finder get only /usr/bin:/bin,
/// which would hide `claude`, `codex`, `git` and `gh` installed via Homebrew, npm or ~/.local.
pub fn login_path() -> &'static str {
    static PATH: OnceLock<String> = OnceLock::new();
    PATH.get_or_init(|| {
        let shell = std::env::var("SHELL").unwrap_or_else(|_| "/bin/zsh".into());
        let from_shell = (|| {
            let mut command = Command::new(shell);
            command.args(["-lic", "printf '\\n__LEO__%s' \"$PATH\""]);
            let (status, bytes, _) = run_capped(&mut command, Duration::from_secs(3), 1 << 20).ok()?;
            if !status.success() {
                return None;
            }
            let s = String::from_utf8_lossy(&bytes);
            s.rsplit_once("__LEO__").map(|(_, p)| p.trim().to_string()).filter(|p| !p.is_empty())
        })();
        from_shell.unwrap_or_else(|| {
            let mut paths: Vec<PathBuf> = std::env::var_os("PATH").map(|p| std::env::split_paths(&p).collect()).unwrap_or_default();
            let home = std::env::var_os("HOME");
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
                let path = expand_home(dir, home.as_deref());
                if path.is_dir() && !paths.contains(&path) {
                    paths.push(path);
                }
            }
            std::env::join_paths(paths).unwrap_or_default().to_string_lossy().into_owned()
        })
    })
}

fn expand_home(path: &str, home: Option<&OsStr>) -> PathBuf {
    if (path == "~" || path.starts_with("~/")) && let Some(home) = home {
        return PathBuf::from(home).join(path.strip_prefix("~/").unwrap_or(""));
    }
    PathBuf::from(path)
}

fn executable(path: &Path) -> bool {
    path.metadata().is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
}

pub fn resolve(program: &str, override_path: &str) -> Option<PathBuf> {
    if !override_path.is_empty() {
        let path = expand_home(override_path, std::env::var_os("HOME").as_deref());
        if executable(&path) {
            return Some(path);
        }
    }
    #[cfg(test)]
    if real_agent(program) {
        return None;
    }
    std::env::split_paths(login_path()).map(|dir| dir.join(program)).find(|path| executable(path))
}

pub fn program(name: &str, override_path: &str) -> PathBuf {
    resolve(name, override_path).unwrap_or_else(|| {
        #[cfg(test)]
        if real_agent(name) {
            return PathBuf::from("/nonexistent").join(name);
        }
        name.into()
    })
}

#[cfg(test)]
fn real_agent(name: &str) -> bool {
    matches!(name, "claude" | "codex" | "agy" | "copilot") && !std::env::args().any(|arg| arg.ends_with("ignored"))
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
    fn lines_lossy_survives_invalid_utf8() {
        let lines: Vec<String> = lines_lossy(&b"{\"a\":1}\n\xff\xfe\n{\"b\":2}"[..]).collect();
        assert_eq!(lines, ["{\"a\":1}\n", "\u{fffd}\u{fffd}\n", "{\"b\":2}"]);
    }

    #[test]
    fn run_capped_caps_stdout_and_keeps_stderr() {
        let mut command = Command::new("sh");
        command.args(["-c", "head -c 100000 /dev/zero; echo oops >&2"]);
        let (status, out, err) = run_capped(&mut command, Duration::from_secs(10), 10).unwrap();
        assert!(status.success());
        assert_eq!((out.len(), err), (10, b"oops\n".to_vec()));
    }

    #[test]
    fn run_capped_timeout_kills_the_group() {
        let file = TestFile(std::env::temp_dir().join(format!("leo-env-pid-{}", std::process::id())));
        let mut command = Command::new("sh");
        command.arg("-c").arg(format!("sleep 30 & echo $! > {}; wait", file.0.display()));
        let started = Instant::now();
        let err = run_capped(&mut command, Duration::from_millis(500), 1 << 10).unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::TimedOut);
        assert!(started.elapsed() < Duration::from_secs(5));
        let pid: i32 = std::fs::read_to_string(&file.0).unwrap().trim().parse().unwrap();
        let gone = (0..100).any(|_| {
            std::thread::sleep(Duration::from_millis(20));
            unsafe { libc::kill(pid, 0) != 0 }
        });
        assert!(gone, "the background child of a timed-out command is still alive");
    }

    #[test]
    fn run_until_ends_on_a_stop_or_a_full_buffer_and_keeps_what_was_read() {
        let run = |script: &str, max, stop: &AtomicBool| {
            let started = Instant::now();
            let (status, out) = run_until(Command::new("sh").args(["-c", script]), Duration::from_secs(20), max, stop).unwrap();
            assert!(started.elapsed() < Duration::from_secs(10), "{script} was left running");
            (status.and_then(|status| status.code()), out)
        };
        assert_eq!(run("echo hi; exit 3", 100, &AtomicBool::new(false)), (Some(3), b"hi\n".to_vec()));
        assert_eq!(run("exec yes", 10, &AtomicBool::new(false)), (None, b"y\ny\ny\ny\ny\n".to_vec()));
        assert_eq!(run("exec sleep 30", 10, &AtomicBool::new(true)).0, None);
    }

    #[test]
    fn expands_home_override() {
        let home = Some(OsStr::new("/test/home"));
        assert_eq!(expand_home("~/bin/sh", home), Path::new("/test/home/bin/sh"));
        assert_eq!(expand_home("~", home), Path::new("/test/home"));
        assert_eq!(expand_home("~/bin/sh", None), Path::new("~/bin/sh"));
    }
}
