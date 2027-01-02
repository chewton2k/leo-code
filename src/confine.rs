use std::collections::{BTreeSet, HashSet};
use std::ffi::{CStr, CString, c_char, c_int};
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

pub(crate) const PROGRAM: &str = "/usr/bin/sandbox-exec";

#[derive(Debug, Default, Clone)]
pub(crate) struct Confine {
    pub hidden: Vec<PathBuf>,
    pub readable: Vec<PathBuf>,
    pub state: Vec<PathBuf>,
    pub scratch: Vec<PathBuf>,
    pub writable: Vec<PathBuf>,
    pub guarded: Vec<PathBuf>,
    pub runs: Vec<PathBuf>,
    pub unloadable: Vec<PathBuf>,
    pub commands: bool,
    pub serves: bool,
    pub marks: Vec<String>,
}

unsafe extern "C" {
    fn sandbox_check(pid: libc::pid_t, operation: *const c_char, kind: c_int, ...) -> c_int;
}

const BY_NAME_QUIETLY: c_int = 2 | 0x4000_0000;
const REAP_QUIET: Duration = Duration::from_millis(100);
const REAP_LIMIT: Duration = Duration::from_secs(3);

pub(crate) fn install_mark(data: &Path) -> String {
    let mut hash = std::collections::hash_map::DefaultHasher::new();
    data.hash(&mut hash);
    format!("{:016x}", hash.finish())
}

fn marker(side: &str, mark: &str) -> String {
    format!("leo.{side}.{mark}")
}

fn allowed(pid: libc::pid_t, name: &CStr) -> Option<bool> {
    let answer = unsafe { sandbox_check(pid, c"mach-lookup".as_ptr(), BY_NAME_QUIETLY, name.as_ptr()) };
    (answer >= 0).then_some(answer == 0)
}

fn pids() -> Vec<libc::pid_t> {
    let count = unsafe { libc::proc_listallpids(std::ptr::null_mut(), 0) };
    let mut found = vec![0; count.max(0) as usize + 256];
    let size = std::mem::size_of_val(found.as_slice()) as c_int;
    let filled = unsafe { libc::proc_listallpids(found.as_mut_ptr().cast(), size) };
    found.truncate(filled.max(0) as usize);
    found
}

pub(crate) fn reap(mark: &str) -> bool {
    let (Ok(inside), Ok(outside)) = (CString::new(marker("in", mark)), CString::new(marker("out", mark))) else { return false };
    let started = Instant::now();
    let (mut found_at, mut cleared_at) = (started, started);
    let mut others = HashSet::new();
    while found_at.elapsed() < REAP_QUIET {
        if started.elapsed() > REAP_LIMIT {
            return false;
        }
        if cleared_at.elapsed() > REAP_QUIET {
            others.clear();
            cleared_at = Instant::now();
        }
        for pid in pids() {
            if pid <= 1 || others.contains(&pid) {
                continue;
            }
            if allowed(pid, &outside) == Some(false) && allowed(pid, &inside) == Some(true) {
                unsafe { libc::kill(pid, libc::SIGKILL) };
                found_at = Instant::now();
            } else {
                others.insert(pid);
            }
        }
    }
    true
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

const SERVE_RULES: [&str; 4] = [
    "(allow network-bind (local ip \"localhost:*\"))",
    "(allow network-inbound (local ip \"localhost:*\"))",
    "(allow network-outbound (remote ip \"localhost:*\"))",
    "(deny network-outbound (remote ip \"localhost:22\"))",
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
    path.display()
        .to_string()
        .chars()
        .map(|c| match c {
            '"' => ".".into(),
            c if "\\.^$*+?()[]{}|".contains(c) => format!("\\{c}"),
            c => c.to_string(),
        })
        .collect()
}

fn any_case_names<'a>(names: impl Iterator<Item = &'a str>) -> String {
    let any_case = |c: char| match c {
        '.' => "\\.".into(),
        c if c.is_ascii_alphabetic() => format!("[{}{}]", c.to_ascii_lowercase(), c.to_ascii_uppercase()),
        c => c.to_string(),
    };
    names.map(|name| name.chars().map(any_case).collect::<String>()).collect::<BTreeSet<_>>().into_iter().collect::<Vec<_>>().join("|")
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
        let names = any_case_names(crate::git::LOADED.into_iter());
        let parents = any_case_names(crate::git::LOADED.iter().filter_map(|name| Some(name.split_once('/')?.0)));
        let within = |folders: &[PathBuf], ending: String| folders.iter().map(|folder| format!(" (regex #\"^{}(/.*)?/{ending}\")", pattern(folder))).collect::<String>();
        let loading = resolved(&self.unloadable);
        rule("deny file-write*", within(&loading, format!("({names})($|/)")));
        rule("deny file-write-create", within(&loading, format!("({parents})$")));
        rule("deny file-read* file-write*", params(resolved(&self.hidden), "subpath"));
        rule("allow file-read*", params(resolved(&self.readable), "subpath"));
        let kept = |paths: &[PathBuf]| paths.iter().map(|path| unfollowed(path)).collect::<Vec<_>>();
        let (state, scratch) = (kept(&self.state), kept(&self.scratch));
        let reached: BTreeSet<PathBuf> = state.iter().chain(&scratch).flat_map(|path| path.ancestors().skip(1).map(Path::to_path_buf).collect::<Vec<_>>()).collect();
        rule("allow file-read-metadata", params(reached.into_iter().collect(), "literal"));
        rule("allow file-read* file-write*", state.iter().map(|path| format!(" (regex #\"^{}($|[-./])\")", pattern(path))).collect());
        rule("allow file-read* file-write*", params(scratch.clone(), "subpath"));
        rule("deny file-write-unlink", params(scratch.clone(), "literal"));
        if self.commands && !self.unloadable.is_empty() {
            rule("deny file-write*", within(&scratch, format!("({names})($|/)")));
            rule("deny file-write-create", within(&scratch, format!("({parents})$")));
        }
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
        if self.serves {
            rules.extend(SERVE_RULES.map(String::from));
        }
        for mark in &self.marks {
            rules.push(format!("(deny mach-lookup (global-name \"{}\"))", marker("out", mark)));
            rules.push(format!("(allow mach-lookup (global-name \"{}\"))", marker("in", mark)));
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
        let serves = Confine { serves: true, ..confine.clone() };
        let listens = "/usr/bin/nc -l 127.0.0.1 0 & sleep 0.3; kill $!";
        assert!(run(&serves, listens) && !run(&confine, listens));
        assert!(run(&serves, &format!("/usr/bin/nc -z 127.0.0.1 {port}")));
        assert!(!run(&serves, "/usr/bin/nc -z -w 2 1.1.1.1 443") && !run(&serves, "/bin/launchctl list") && !run(&serves, "/usr/bin/nc -z 127.0.0.1 22"));
        let free = Confine { commands: true, writable: vec!["/".into()], ..Default::default() };
        assert!(run(&free, &format!("/bin/cat '{}'", hidden.join("key").display())), "the control must be able to read it");
        assert!(std::process::Command::new("/usr/bin/nc").args(["-z", "127.0.0.1", &port.to_string()]).status().unwrap().success());
        other.kill().unwrap();
        other.wait().unwrap();
    }

    #[test]
    fn a_command_cannot_swap_its_scratch_folder_or_the_github_folder_for_a_later_one() {
        let dir = crate::core::tests::TestDir::new();
        std::fs::create_dir_all(&dir.0).unwrap();
        let root = dir.0.canonicalize().unwrap();
        let (own, hidden, scratch) = (root.join("own"), root.join("hidden"), root.join("hidden/scratch"));
        for folder in [&own.join(".github/workflows"), &own.join("web"), &scratch] {
            std::fs::create_dir_all(folder).unwrap();
        }
        std::fs::write(hidden.join("key"), "k").unwrap();
        let confine = Confine { hidden: vec![hidden.clone()], scratch: vec![scratch.clone()], writable: vec![own.clone()], unloadable: vec![own.clone()], commands: true, ..Default::default() };
        let (scratch_at, hidden_at, own_at, key) = (scratch.display(), hidden.display(), own.display(), hidden.join("key").display().to_string());
        assert!(run(&confine, &format!("echo x > '{scratch_at}/made' && /bin/cat '{scratch_at}/made'")));
        for built in [
            format!("/bin/mkdir -p '{scratch_at}/d' && echo x > '{scratch_at}/d/CLAUDE.md'"),
            format!("/bin/mkdir -p '{scratch_at}/d/.claude'"),
            format!("/bin/mkdir -p '{scratch_at}/d/.github/skills'"),
        ] {
            assert!(!run(&confine, &built), "{built}");
        }
        for escape in [
            format!("/bin/rm -rf '{scratch_at}' && /bin/ln -s '{hidden_at}' '{scratch_at}'"),
            format!("/bin/mv '{scratch_at}' '{own_at}/moved'"),
            format!("echo x > '{scratch_at}-beside'"),
        ] {
            assert!(!run(&confine, &escape), "{escape}");
        }
        assert!(scratch.is_dir() && !std::fs::symlink_metadata(&scratch).unwrap().is_symlink());
        std::fs::remove_dir_all(&scratch).unwrap();
        std::os::unix::fs::symlink(&hidden, &scratch).unwrap();
        assert!(!run(&confine, &format!("/bin/cat '{key}'")) && !run(&confine, &format!("/bin/cat '{scratch_at}/key'")));
        assert!(run(&confine, &format!("echo x > '{own_at}/.github/workflows/ci.yml'")));
        for planted in [
            format!("/bin/mkdir -p '{own_at}/web/g/skills' && /bin/mv '{own_at}/web/g' '{own_at}/web/.github'"),
            format!("/bin/mkdir '{own_at}/web/.GitHub'"),
            format!("/bin/mkdir -p '{own_at}/web/s' && /bin/mv '{own_at}/web/s' '{own_at}/.github/skills'"),
        ] {
            assert!(!run(&confine, &planted), "{planted}");
        }
    }

    #[test]
    fn reaping_a_mark_ends_what_left_its_process_group_and_nothing_else() {
        let dir = crate::core::tests::TestDir::new();
        std::fs::create_dir_all(&dir.0).unwrap();
        let root = dir.0.canonicalize().unwrap();
        let fresh = || vec![uuid::Uuid::new_v4().simple().to_string()];
        let confine = Confine { writable: vec![root.clone()], commands: true, marks: fresh(), ..Default::default() };
        let other = Confine { marks: fresh(), ..confine.clone() };
        let pid_file = |name: &str| root.join(name);
        let detach = |file: PathBuf| format!("/usr/bin/perl -MPOSIX -e 'if (!fork) {{ POSIX::setsid(); if (!fork) {{ open F, \">\", $ARGV[0]; print F $$; close F; close STDOUT; close STDERR; sleep 60 }} }}' '{}'", file.display());
        assert!(run(&confine, &detach(pid_file("mine"))) && run(&other, &detach(pid_file("theirs"))));
        let pid = |name: &str| {
            for _ in 0..200 {
                if let Some(pid) = std::fs::read_to_string(pid_file(name)).ok().and_then(|text| text.parse::<i32>().ok()) {
                    return pid;
                }
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            panic!("{name} never started");
        };
        let (mine, theirs) = (pid("mine"), pid("theirs"));
        let alive = |pid: i32| unsafe { libc::kill(pid, 0) } == 0;
        assert!(alive(mine) && alive(theirs));
        assert!(reap(&confine.marks[0]));
        std::thread::sleep(std::time::Duration::from_millis(200));
        assert!(!alive(mine) && alive(theirs), "{mine} {theirs}");
        assert!(reap(&other.marks[0]));
        let grown = pid_file("grown");
        let chain = format!("/usr/bin/perl -MPOSIX -e 'if (!fork) {{ POSIX::setsid(); close STDOUT; close STDERR; my $from = time; while (time - $from < 20) {{ exit if fork; open F, \">>\", $ARGV[0]; print F \"x\"; close F }} }}' '{}'", grown.display());
        assert!(run(&confine, &chain));
        let size = || std::fs::metadata(&grown).map_or(0, |found| found.len());
        for _ in 0..200 {
            if size() > 0 {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(size() > 0);
        assert!(reap(&confine.marks[0]));
        let after = size();
        std::thread::sleep(Duration::from_millis(300));
        assert_eq!(size(), after);
    }
}
