use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

pub(crate) const PROGRAM: &str = "/usr/bin/sandbox-exec";

#[derive(Debug, Default)]
pub(crate) struct Confine {
    pub hidden: Vec<PathBuf>,
    pub readable: Vec<PathBuf>,
    pub state: Vec<PathBuf>,
    pub locked: Option<Locked>,
}

#[derive(Debug, Default)]
pub(crate) struct Locked {
    pub writable: Vec<PathBuf>,
    pub guarded: Vec<PathBuf>,
    pub runs: Vec<PathBuf>,
}

fn real(path: &Path) -> PathBuf {
    path.canonicalize().unwrap_or_else(|_| crate::gate::resolve(path))
}

impl Confine {
    pub fn wrap(&self, program: &Path, args: Vec<String>) -> Vec<String> {
        let mut defines = Vec::new();
        let mut params = |paths: &[PathBuf], kind: &str| -> String {
            paths
                .iter()
                .map(|path| {
                    let key = format!("P{}", defines.len() / 2);
                    defines.extend(["-D".to_string(), format!("{key}={}", real(path).display())]);
                    format!(" ({kind} (param \"{key}\"))")
                })
                .collect()
        };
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
        let mut rule = |head: &str, filters: String| {
            if !filters.is_empty() {
                rules.push(format!("({head}{filters})"));
            }
        };
        let mut fixed: Vec<&PathBuf> = self.hidden.iter().collect();
        match &self.locked {
            Some(locked) => {
                rule("deny process-exec*", " (regex #\"^/\")".into());
                rule("allow process-exec*", params(&locked.runs, "literal"));
                rule("deny file-write*", " (subpath \"/\")".into());
                rule("allow file-write*", params(&locked.writable, "subpath") + " (subpath \"/dev\")");
                rule("deny file-write*", params(&locked.guarded, "subpath"));
                fixed.extend(&locked.guarded);
            }
            None => {
                let agent: Vec<PathBuf> = std::env::var_os("SSH_AUTH_SOCK").map(PathBuf::from).into_iter().collect();
                rule("allow network-outbound", params(&agent, "literal"));
            }
        }
        rule("deny file-read* file-write*", params(&self.hidden, "subpath"));
        rule("allow file-read*", params(&self.readable, "subpath"));
        rule("allow file-read* file-write*", params(&self.state, "subpath"));
        let above: Vec<PathBuf> = fixed
            .into_iter()
            .flat_map(|path| real(path).ancestors().skip(1).filter(|a| a.parent().is_some()).map(Path::to_path_buf).collect::<Vec<_>>())
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        rule("deny file-write-unlink", params(&above, "literal"));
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
        let confine = Confine { hidden: vec![other.clone()], readable: vec![other.join("shared")], ..Default::default() };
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
    fn a_locked_process_runs_nothing_else_and_writes_only_its_folder() {
        let dir = crate::core::tests::TestDir::new();
        std::fs::create_dir_all(&dir.0).unwrap();
        let root = dir.0.canonicalize().unwrap();
        let (own, outside) = (root.join("own"), root.join("outside"));
        for folder in [&own.join(".git"), &outside] {
            std::fs::create_dir_all(folder).unwrap();
        }
        let locked = Locked { writable: vec![own.clone()], guarded: vec![own.join(".git")], runs: vec!["/bin/sh".into(), "/bin/bash".into()] };
        let confine = Confine { locked: Some(locked), ..Default::default() };
        let into = |path: PathBuf| format!("echo x > '{}'", path.display());
        assert!(run(&confine, &into(own.join("edit"))));
        assert!(!run(&confine, &into(own.join(".git/config"))));
        assert!(!run(&confine, &into(outside.join("leak"))));
        assert!(!run(&confine, "/usr/bin/true && /bin/echo ran"));
    }
}
