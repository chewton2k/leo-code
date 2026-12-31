use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

pub(crate) const PROGRAM: &str = "/usr/bin/sandbox-exec";

#[derive(Debug, Default)]
pub(crate) struct Confine {
    pub hidden: Vec<PathBuf>,
    pub readable: Vec<PathBuf>,
    pub state: Vec<PathBuf>,
    pub writable: Vec<PathBuf>,
    pub guarded: Vec<PathBuf>,
    pub runs: Vec<PathBuf>,
    pub unloadable: Vec<PathBuf>,
    pub commands: bool,
}

const COMMAND_RULES: [&str; 11] = [
    "(deny network*)",
    "(deny mach-lookup)",
    "(allow mach-lookup (global-name \"com.apple.system.opendirectoryd.libinfo\") (global-name \"com.apple.system.logger\") (global-name \"com.apple.system.notification_center\"))",
    "(deny mach-register)",
    "(deny mach-priv*)",
    "(deny iokit-open*)",
    "(deny signal)",
    "(allow signal (target same-sandbox))",
    "(deny process-info*)",
    "(allow process-info* (target same-sandbox))",
    "(deny file-read* file-write* file-ioctl (regex #\"^/dev/(tty|pty|r?disk|bpf)\"))",
];

fn real(path: &Path) -> PathBuf {
    path.canonicalize().unwrap_or_else(|_| crate::gate::resolve(path))
}

fn unfollowed(path: &Path) -> PathBuf {
    match (path.parent(), path.file_name()) {
        (Some(parent), Some(name)) => real(parent).join(name),
        _ => real(path),
    }
}

fn pattern(path: &Path) -> String {
    real(path)
        .display()
        .to_string()
        .chars()
        .map(|c| match c {
            '"' => ".".into(),
            c if "\\.^$*+?()[]{}|".contains(c) => format!("\\{c}"),
            c => c.to_string(),
        })
        .collect()
}

fn loaded_names() -> String {
    let any_case = |c: char| match c {
        '.' => "\\.".into(),
        c if c.is_ascii_alphabetic() => format!("[{}{}]", c.to_ascii_lowercase(), c.to_ascii_uppercase()),
        c => c.to_string(),
    };
    crate::git::LOADED.map(|name| name.chars().map(any_case).collect::<String>()).join("|")
}

impl Confine {
    pub fn wrap(&self, program: &Path, args: Vec<String>) -> Vec<String> {
        let mut defines = Vec::new();
        let mut params = |paths: Vec<PathBuf>, kind: &str| -> String {
            paths
                .into_iter()
                .map(|path| {
                    let key = format!("P{}", defines.len() / 2);
                    defines.extend(["-D".to_string(), format!("{key}={}", path.display())]);
                    format!(" ({kind} (param \"{key}\"))")
                })
                .collect()
        };
        let resolved = |paths: &[PathBuf]| paths.iter().map(|path| real(path)).collect::<Vec<_>>();
        let guarded: Vec<PathBuf> = self.guarded.iter().flat_map(|path| [real(path), unfollowed(path)]).collect::<BTreeSet<_>>().into_iter().collect();
        let mut rules = vec![
            "(version 1)".to_string(),
            "(allow default)".into(),
            "(deny appleevent-send)".into(),
            "(deny lsopen)".into(),
            "(deny job-creation)".into(),
            "(deny network-outbound (remote unix-socket))".into(),
            "(allow network-outbound (literal \"/private/var/run/mDNSResponder\"))".into(),
            "(deny network-outbound (remote ip \"localhost:22\"))".into(),
        ];
        if !self.commands {
            rules.push("(deny process-exec* (regex #\"^/\"))".into());
        }
        let mut rule = |head: &str, filters: String| {
            if !filters.is_empty() {
                rules.push(format!("({head}{filters})"));
            }
        };
        rule("allow process-exec*", params(resolved(&self.runs), "literal"));
        rule("deny file-write*", " (subpath \"/\")".into());
        rule("allow file-write*", params(resolved(&self.writable), "subpath") + " (subpath \"/dev\")");
        rule("deny file-write*", params(guarded.clone(), "subpath"));
        let names = loaded_names();
        rule("deny file-write*", self.unloadable.iter().map(|folder| format!(" (regex #\"^{}(/.*)?/({names})($|/)\")", pattern(folder))).collect());
        rule("deny file-read* file-write*", params(resolved(&self.hidden), "subpath"));
        rule("allow file-read*", params(resolved(&self.readable), "subpath"));
        let reached: BTreeSet<PathBuf> = resolved(&self.state).iter().flat_map(|path| path.ancestors().skip(1).map(Path::to_path_buf).collect::<Vec<_>>()).collect();
        rule("allow file-read-metadata", params(reached.into_iter().collect(), "literal"));
        rule("allow file-read* file-write*", self.state.iter().map(|path| format!(" (regex #\"^{}($|[-./])\")", pattern(path))).collect());
        let above: Vec<PathBuf> = resolved(&self.hidden)
            .iter()
            .chain(&guarded)
            .flat_map(|path| path.ancestors().skip(1).filter(|a| a.parent().is_some()).map(Path::to_path_buf).collect::<Vec<_>>())
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        rule("deny file-write-unlink", params(above, "literal"));
        if self.commands {
            rules.extend(COMMAND_RULES.map(String::from));
        }
        let mut out = vec!["-p".to_string(), rules.join("\n")];
        out.extend(defines);
        out.push(program.display().to_string());
        out.extend(args);
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(confine: &Confine, script: &str) -> bool {
        let args = confine.wrap(Path::new("/bin/sh"), vec!["-c".into(), script.into()]);
        std::process::Command::new(PROGRAM).args(args).output().unwrap().status.success()
    }

    #[test]
    fn hidden_folders_cannot_be_read_written_linked_or_moved() {
        let dir = crate::core::tests::TestDir::new();
        std::fs::create_dir_all(&dir.0).unwrap();
        let root = dir.0.canonicalize().unwrap();
        let (own, other) = (root.join("own"), root.join("other (\"quoted\")"));
        for folder in [&own, &other, &other.join("shared")] {
            std::fs::create_dir_all(folder).unwrap();
            std::fs::write(folder.join("key"), "k").unwrap();
        }
        std::os::unix::fs::symlink(&other, own.join("link")).unwrap();
        let confine = Confine {
            hidden: vec![other.clone()],
            readable: vec![other.join("shared")],
            writable: vec![root.clone()],
            runs: ["/bin/sh", "/bin/bash", "/bin/cat", "/bin/ln", "/bin/mv"].map(PathBuf::from).into(),
            ..Default::default()
        };
        let at = |path: &Path| format!("'{}'", path.display());
        let (own_key, key) = (at(&own.join("key")), at(&other.join("key")));
        assert!(run(&confine, &format!("cat {own_key} && echo x > {}", at(&own.join("new")))));
        assert!(run(&confine, &format!("cat {}", at(&other.join("shared/key")))));
        for escape in [
            format!("cat {key}"),
            format!("cat {}", at(&own.join("link/key"))),
            format!("ln {key} {}", at(&own.join("hard"))),
            format!("echo x > {}", at(&other.join("new"))),
            format!("echo x > {}", at(&other.join("shared/key"))),
            format!("mv {} {}", at(&other), at(&own.join("moved"))),
            format!("mv {} {}", at(&root), at(&root.with_extension("moved"))),
        ] {
            assert!(!run(&confine, &escape), "{escape}");
        }
    }

    #[test]
    fn a_confined_process_runs_nothing_else_and_writes_only_where_it_may() {
        let dir = crate::core::tests::TestDir::new();
        std::fs::create_dir_all(&dir.0).unwrap();
        let root = dir.0.canonicalize().unwrap();
        let (own, outside, state) = (root.join("own"), root.join("outside"), root.join("state (1)"));
        for folder in [&own.join(".git"), &own.join("web"), &outside, &state.join("chats")] {
            std::fs::create_dir_all(folder).unwrap();
        }
        std::fs::write(own.join("notes.md"), "n").unwrap();
        std::os::unix::fs::symlink("notes.md", own.join("CLAUDE.md")).unwrap();
        let confine = Confine {
            readable: vec![state.clone()],
            state: vec![state.join("chats"), state.join("log.db")],
            writable: vec![own.clone()],
            guarded: vec![own.join(".git"), own.join("CLAUDE.md")],
            unloadable: vec![own.clone()],
            runs: ["/bin/sh", "/bin/bash"].map(PathBuf::from).into(),
            ..Default::default()
        };
        let into = |path: PathBuf| format!("echo x > '{}'", path.display());
        for allowed in [own.join("edit"), own.join("web/page.html"), state.join("chats/new"), state.join("log.db-wal")] {
            assert!(run(&confine, &into(allowed.clone())), "{allowed:?}");
        }
        for denied in [
            own.join(".git/config"),
            own.join("notes.md"),
            own.join("web/claude.local.md"),
            own.join("web/.claude/settings.json"),
            state.join("hooks.json"),
            outside.join("leak"),
        ] {
            assert!(!run(&confine, &into(denied.clone())), "{denied:?}");
        }
        assert!(!run(&confine, "/usr/bin/true && /bin/echo ran"));
    }

    #[test]
    fn a_confined_command_runs_programs_but_reaches_no_network_keychain_terminal_or_other_process() {
        let dir = crate::core::tests::TestDir::new();
        std::fs::create_dir_all(&dir.0).unwrap();
        let root = dir.0.canonicalize().unwrap();
        let (own, hidden) = (root.join("own"), root.join("hidden"));
        for folder in [&own.join(".git"), &hidden] {
            std::fs::create_dir_all(folder).unwrap();
            std::fs::write(folder.join("key"), "k").unwrap();
        }
        let confine = Confine {
            hidden: vec![hidden.clone()],
            writable: vec![own.clone()],
            guarded: vec![own.join(".git")],
            unloadable: vec![own.clone()],
            commands: true,
            ..Default::default()
        };
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let mut other = std::process::Command::new("sleep").arg("60").spawn().unwrap();
        let own_file = own.join("made");
        let kept = hidden.join("mine/state");
        std::fs::create_dir_all(&kept).unwrap();
        let state = Confine { state: vec![kept.clone()], ..confine };
        assert!(run(&state, &format!("/bin/realpath '{0}' && echo x > '{0}/new'", kept.display())), "SQLite looks at every folder above its file");
        assert!(!run(&state, &format!("/bin/ls '{}'", hidden.display())));
        let confine = Confine { state: vec![], ..state };
        assert!(run(&confine, &format!("/usr/bin/touch '{}' && /bin/ls / | /usr/bin/grep -q usr && sleep 5 & kill $!", own_file.display())));
        assert!(run(&confine, &format!("/usr/bin/touch '{}'", own_file.display())));
        for escape in [
            format!("/usr/bin/nc -z 127.0.0.1 {port}"),
            "/usr/bin/security authorizationdb read system.preferences".into(),
            "/bin/launchctl list".into(),
            format!("kill -0 {}", other.id()),
            format!("/bin/cat '{}'", hidden.join("key").display()),
            format!("echo x > '{}'", own.join(".git/key").display()),
            format!("echo x > '{}'", own.join("AGENTS.md").display()),
            format!("echo x > '{}'", root.join("outside").display()),
            "exec 3<>/dev/tty".into(),
            format!("/usr/bin/sandbox-exec -p '(version 1)(allow default)' /bin/cat '{}'", hidden.join("key").display()),
        ] {
            assert!(!run(&confine, &escape), "{escape}");
        }
        let free = Confine { commands: true, writable: vec!["/".into()], ..Default::default() };
        assert!(run(&free, &format!("/bin/cat '{}'", hidden.join("key").display())), "the control must be able to read it");
        assert!(std::process::Command::new("/usr/bin/nc").args(["-z", "127.0.0.1", &port.to_string()]).status().unwrap().success());
        other.kill().unwrap();
        other.wait().unwrap();
    }
}
