use std::process::Command;

const DIFF_CAP: usize = 1 << 20;

#[derive(Clone, Debug, PartialEq)]
pub struct FileChange {
    pub status: char,
    pub path: String,
    pub added: usize,
    pub removed: usize,
    pub lines: Vec<String>,
    /// Parallel to `lines`: (old, new) line numbers, 0 when the line has no such side.
    pub nums: Vec<(usize, usize)>,
}

fn git(cwd: &str, args: &[&str]) -> Result<String, String> {
    let out =
        Command::new("git").args(args).current_dir(cwd).env("PATH", crate::env::login_path()).output().map_err(|e| format!("git: {e}"))?;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    } else {
        Err(String::from_utf8_lossy(&out.stderr).trim().to_string())
    }
}

/// `git` with a deadline; a hung git is killed and reported as an error (callers fail closed).
/// False only when the repo cleanly has no `core.hooksPath`; hooks there may live in files an agent can write.
pub fn custom_hooks(cwd: &str) -> bool {
    !matches!(git_timed(cwd, &["config", "--get", "core.hooksPath"], std::time::Duration::from_secs(5)), Err(e) if e.is_empty())
}

fn git_timed(cwd: &str, args: &[&str], limit: std::time::Duration) -> Result<String, String> {
    let child = Command::new("git")
        .arg("--no-optional-locks")
        .args(args)
        .current_dir(cwd)
        .env("PATH", crate::env::login_path())
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .map_err(|e| format!("git: {e}"))?;
    let pid = child.id();
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(child.wait_with_output());
    });
    match rx.recv_timeout(limit) {
        Ok(Ok(out)) if out.status.success() => Ok(String::from_utf8_lossy(&out.stdout).into_owned()),
        Ok(Ok(out)) => Err(String::from_utf8_lossy(&out.stderr).trim().to_string()),
        Ok(Err(e)) => Err(format!("git: {e}")),
        Err(_) => {
            let _ = Command::new("kill").arg(pid.to_string()).status();
            Err(format!("git {} took longer than {} s", args.first().unwrap_or(&""), limit.as_secs()))
        }
    }
}

/// Working-tree changes against HEAD, untracked files included as additions.
pub fn changes(cwd: &str) -> Result<Vec<FileChange>, String> {
    let status = git(cwd, &["status", "--porcelain=v1", "--untracked-files=all"])?;
    let mut files = parse_porcelain(&status);
    let has_head = git(cwd, &["rev-parse", "--verify", "-q", "HEAD"]).is_ok();
    let diff = if has_head { git(cwd, &["diff", "HEAD", "--no-color", "--no-ext-diff"])? } else { String::new() };
    let diff = if diff.len() > DIFF_CAP { diff[..diff.floor_char_boundary(DIFF_CAP)].to_string() } else { diff };
    let parsed = parse_diff(&diff);
    for f in &mut files {
        if let Some(d) = parsed.iter().find(|d| d.path == f.path) {
            f.added = d.added;
            f.removed = d.removed;
            f.lines = d.lines.clone();
            f.nums = d.nums.clone();
        } else if f.status == 'A' || f.status == '?' {
            let text = std::fs::read_to_string(std::path::Path::new(cwd).join(&f.path)).unwrap_or_default();
            f.lines = text.lines().take(400).map(|l| format!("+{l}")).collect();
            f.nums = (1..=f.lines.len()).map(|n| (0, n)).collect();
            f.added = text.lines().count();
            f.status = 'A';
        }
    }
    Ok(files)
}

pub fn parse_porcelain(s: &str) -> Vec<FileChange> {
    s.lines()
        .filter(|l| l.len() > 3)
        .map(|l| {
            let (code, path) = l.split_at(3);
            let path = path.rsplit(" -> ").next().unwrap_or(path).trim_matches('"').to_string();
            let status = match code.trim() {
                "??" => '?',
                c if c.contains('D') => 'D',
                c if c.contains('A') => 'A',
                c if c.contains('R') => 'R',
                _ => 'M',
            };
            FileChange { status, path, added: 0, removed: 0, lines: vec![], nums: vec![] }
        })
        .collect()
}

pub fn parse_diff(s: &str) -> Vec<FileChange> {
    let mut out: Vec<FileChange> = vec![];
    let (mut old, mut new, mut in_hunk) = (0, 0, false);
    for line in s.lines() {
        if let Some(rest) = line.strip_prefix("diff --git ") {
            let path = rest.rsplit(" b/").next().unwrap_or(rest).to_string();
            out.push(FileChange { status: 'M', path, added: 0, removed: 0, lines: vec![], nums: vec![] });
            in_hunk = false;
            continue;
        }
        let Some(f) = out.last_mut() else { continue };
        // Inside a hunk "--- x" is a removed line, so only skip file headers before the first hunk.
        if !in_hunk
            && (line.starts_with("+++")
                || line.starts_with("---")
                || line.starts_with("index ")
                || line.starts_with("new file")
                || line.starts_with("deleted file"))
        {
            continue;
        }
        if line.starts_with("@@") {
            let n = |sign: char| -> Option<usize> {
                let at = line.find(sign)? + 1;
                line[at..].split(|c: char| !c.is_ascii_digit()).next()?.parse().ok()
            };
            (old, new, in_hunk) = (n('-').unwrap_or(0), n('+').unwrap_or(0), true);
            f.lines.push(line.to_string());
            f.nums.push((0, 0));
        } else if line.starts_with('+') {
            f.added += 1;
            f.lines.push(line.to_string());
            f.nums.push((0, new));
            new += 1;
        } else if line.starts_with('-') {
            f.removed += 1;
            f.lines.push(line.to_string());
            f.nums.push((old, 0));
            old += 1;
        } else if line.starts_with(' ') {
            f.lines.push(line.to_string());
            f.nums.push((old, new));
            old += 1;
            new += 1;
        }
    }
    out
}

pub fn commit(cwd: &str, message: &str, paths: &[String]) -> Result<String, String> {
    if message.trim().is_empty() {
        return Err("Write a commit message first".into());
    }
    let mut add = vec!["add", "-A", "--"];
    add.extend(paths.iter().map(String::as_str));
    git(cwd, &add)?;
    git(cwd, &["commit", "-m", message])?;
    git(cwd, &["log", "-1", "--format=%h %s"]).map(|s| s.trim().to_string())
}

/// A new worktree on branch `leo/<name>` under `<repo>/.leo/worktrees/`; returns (path, branch).
pub fn add_worktree(repo: &str, name: &str) -> Result<(String, String), String> {
    // Keep `.leo/` out of status without touching the tracked .gitignore.
    let exclude = git(repo, &["rev-parse", "--git-path", "info/exclude"]).map(|p| std::path::Path::new(repo).join(p.trim()))?;
    let old = std::fs::read_to_string(&exclude).unwrap_or_default();
    if !old.lines().any(|l| l == ".leo/") {
        if let Some(dir) = exclude.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let sep = if old.is_empty() || old.ends_with('\n') { "" } else { "\n" };
        std::fs::write(&exclude, format!("{old}{sep}.leo/\n")).map_err(|e| format!("could not update .git/info/exclude: {e}"))?;
    }
    let path = format!("{}/.leo/worktrees/{name}", repo.trim_end_matches('/'));
    let branch = format!("leo/{name}");
    git(repo, &["worktree", "add", &path, "-b", &branch])?;
    Ok((path, branch))
}

pub fn remove_worktree(repo: &str, path: &str) -> Result<(), String> {
    git(repo, &["worktree", "remove", "--force", path]).map(drop)
}

/// (uncommitted paths incl. untracked, commits not reachable from the repo's HEAD) in a worktree.
pub fn worktree_counts(repo: &str, path: &str) -> Result<(usize, usize), String> {
    let limit = std::time::Duration::from_secs(10);
    let dirty = git_timed(path, &["status", "--porcelain", "--untracked-files=all"], limit)?.lines().count();
    let base = git_timed(repo, &["rev-parse", "HEAD"], limit)?;
    let ahead = git_timed(path, &["rev-list", "--count", &format!("{}..HEAD", base.trim())], limit)?;
    Ok((dirty, ahead.trim().parse().map_err(|_| format!("unreadable commit count {ahead:?}"))?))
}

/// (dirty, ahead) of a worktree; callers treat an error as dirty so nothing unlanded is deleted.
pub fn worktree_state(repo: &str, path: &str) -> Result<(bool, usize), String> {
    worktree_counts(repo, path).map(|(dirty, ahead)| (dirty > 0, ahead))
}

pub fn create_pr(cwd: &str) -> Result<String, String> {
    git(cwd, &["push", "-u", "origin", "HEAD"])?;
    let out = Command::new("gh")
        .args(["pr", "create", "--fill"])
        .current_dir(cwd)
        .env("PATH", crate::env::login_path())
        .output()
        .map_err(|e| format!("gh: {e}"))?;
    let text = String::from_utf8_lossy(if out.status.success() { &out.stdout } else { &out.stderr }).trim().to_string();
    if out.status.success() { Ok(text) } else { Err(text) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn custom_hooks_only_when_hooks_path_is_set() {
        let d = std::env::temp_dir().join(format!("leo-hooks-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&d).unwrap();
        let dir = d.to_str().unwrap();
        let _ = git(dir, &["init", "-q"]);
        let unset = custom_hooks(dir);
        let _ = git(dir, &["config", "core.hooksPath", ".husky"]);
        let set = custom_hooks(dir);
        let _ = std::fs::remove_dir_all(&d);
        assert_eq!((unset, set), (false, true));
    }

    #[test]
    fn porcelain_kinds() {
        let f = parse_porcelain(" M src/a.rs\n?? new.txt\nA  added.rs\nR  old.rs -> new.rs\n D gone.rs\n");
        let got: Vec<(char, &str)> = f.iter().map(|x| (x.status, x.path.as_str())).collect();
        assert_eq!(got, vec![('M', "src/a.rs"), ('?', "new.txt"), ('A', "added.rs"), ('R', "new.rs"), ('D', "gone.rs")]);
    }

    #[test]
    fn diff_counts() {
        let d = "diff --git a/src/a.rs b/src/a.rs\nindex 1..2 100644\n--- a/src/a.rs\n+++ b/src/a.rs\n@@ -1,2 +1,2 @@\n-old\n+new\n+more\n same\n";
        let f = parse_diff(d);
        assert_eq!(f.len(), 1);
        assert_eq!((f[0].path.as_str(), f[0].added, f[0].removed), ("src/a.rs", 2, 1));
        assert_eq!(f[0].lines.first().map(String::as_str), Some("@@ -1,2 +1,2 @@"));
    }

    #[test]
    fn diff_line_numbers() {
        let d = "diff --git a/a.rs b/a.rs\n--- a/a.rs\n+++ b/a.rs\n@@ -10,3 +20,4 @@\n ctx\n-old\n--x\n+new\n+more\n tail\n";
        let f = parse_diff(d);
        assert_eq!(f[0].lines.len(), f[0].nums.len());
        assert_eq!(f[0].nums, vec![(0, 0), (10, 20), (11, 0), (12, 0), (0, 21), (0, 22), (13, 23)]);
        assert_eq!((f[0].added, f[0].removed), (2, 2));
    }

    #[test]
    fn changes_include_untracked_in_real_repo() {
        let dir = std::env::temp_dir().join(format!("leo-git-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let d = dir.to_str().unwrap();
        let run = |a: &[&str]| assert!(Command::new("git").args(a).current_dir(d).output().unwrap().status.success(), "{a:?}");
        run(&["init", "-q"]);
        run(&["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-q", "--allow-empty", "-m", "init"]);
        std::fs::write(dir.join("a.txt"), "one\ntwo\n").unwrap();
        let c = changes(d).unwrap();
        assert_eq!(c.len(), 1);
        assert_eq!((c[0].status, c[0].added), ('A', 2));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn worktree_add_and_remove() {
        let dir = std::env::temp_dir().join(format!("leo-wt-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let d = dir.to_str().unwrap();
        let run = |a: &[&str]| assert!(Command::new("git").args(a).current_dir(d).output().unwrap().status.success(), "{a:?}");
        run(&["init", "-q"]);
        run(&["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-q", "--allow-empty", "-m", "init"]);
        let (path, branch) = add_worktree(d, "fox-1").unwrap();
        assert_eq!(branch, "leo/fox-1");
        assert!(std::path::Path::new(&path).join(".git").exists());
        std::fs::write(std::path::Path::new(&path).join("w.txt"), "x").unwrap();
        assert!(changes(d).unwrap().is_empty(), ".leo/ must not show in status");
        add_worktree(d, "fox-2").unwrap();
        assert_eq!(std::fs::read_to_string(dir.join(".git/info/exclude")).unwrap().matches(".leo/").count(), 1);
        assert!(add_worktree(d, "fox-1").is_err(), "branch already exists");
        remove_worktree(d, &path).unwrap();
        assert!(!std::path::Path::new(&path).exists());
        assert!(add_worktree(std::env::temp_dir().join(format!("leo-nope-{}", uuid::Uuid::new_v4())).to_str().unwrap(), "x").is_err());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn worktree_state_counts_dirty_and_ahead_and_fails_closed() {
        let dir = std::env::temp_dir().join(format!("leo-ws-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let d = dir.to_str().unwrap();
        let run = |cwd: &str, a: &[&str]| assert!(Command::new("git").args(a).current_dir(cwd).output().unwrap().status.success(), "{a:?}");
        run(d, &["init", "-q"]);
        run(d, &["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-q", "--allow-empty", "-m", "init"]);
        let (path, _) = add_worktree(d, "fox-1").unwrap();
        assert_eq!(worktree_state(d, &path), Ok((false, 0)));
        std::fs::write(std::path::Path::new(&path).join("w.txt"), "x").unwrap();
        assert_eq!(worktree_counts(d, &path), Ok((1, 0)));
        run(&path, &["add", "-A"]);
        run(&path, &["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-q", "-m", "work"]);
        assert_eq!(worktree_state(d, &path), Ok((false, 1)));
        assert!(worktree_state(d, "/nonexistent-leo-path").is_err());
        remove_worktree(d, &path).unwrap();
        std::fs::remove_dir_all(dir).unwrap();
    }
}
