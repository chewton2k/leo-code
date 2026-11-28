//! Decides which agent actions still need a person in Auto mode: destructive or
//! hard-to-undo commands, and edits outside the project folder.

use serde_json::Value;
use std::path::{Path, PathBuf};

const RISKY: &[&str] = &[
    "sudo ",
    "doas ",
    "rm -rf",
    "rm -fr",
    "rm -r",
    "rm -f",
    "rmdir ",
    "git push --force",
    "git push -f",
    "git push --delete",
    "git push origin :",
    "git reset --hard",
    "git clean -f",
    "git clean -d",
    "git checkout -- .",
    "git checkout .",
    "git restore .",
    "git branch -d",
    "git stash drop",
    "git stash clear",
    "git filter-branch",
    "git rebase",
    "mkfs",
    "dd if=",
    "diskutil",
    "chmod -r",
    "chown -r",
    "shutdown",
    "reboot",
    "killall",
    "kill -9",
    "pkill",
    "launchctl",
    "crontab -r",
    "drop table",
    "drop database",
    "truncate table",
    "delete from",
    "npm publish",
    "cargo publish",
    "pnpm publish",
    "gh repo delete",
    "gh release delete",
    "docker system prune",
    "docker rm",
    "find . -delete",
    "-delete",
    ":(){",
    "> /dev/",
    "--no-preserve-root",
    "security delete",
    "defaults delete",
];

fn shell_pipe(cmd: &str) -> bool {
    let c = cmd.replace(' ', "");
    ["|sh", "|bash", "|zsh", "|sudo"].iter().any(|p| c.contains(p)) && (c.contains("curl") || c.contains("wget"))
}

/// Pattern found at a word start, so `rm -r` does not match inside `perform -r`.
fn has(c: &str, p: &str) -> bool {
    c.match_indices(p).any(|(i, _)| {
        !p.starts_with(|ch: char| ch.is_ascii_alphanumeric()) || i == 0 || c[..i].ends_with([' ', ';', '&', '|', '(', '`', '$'])
    })
}

pub fn risky_command(cmd: &str) -> bool {
    let c = format!("{} ", cmd.to_lowercase().split_whitespace().collect::<Vec<_>>().join(" "));
    RISKY.iter().any(|p| has(&c, p)) || shell_pipe(&c)
}

/// Resolve symlinks and `..` for an existing path, or for the nearest existing ancestor of a new one.
fn resolve(path: &Path) -> PathBuf {
    let mut tail = vec![];
    let mut cur = path.to_path_buf();
    loop {
        if let Ok(real) = std::fs::canonicalize(&cur) {
            return tail.iter().rev().fold(real, |acc, part| acc.join(part));
        }
        match (cur.file_name().map(|f| f.to_owned()), cur.parent()) {
            (Some(name), Some(parent)) => {
                tail.push(name);
                cur = parent.to_path_buf();
            }
            _ => return path.to_path_buf(),
        }
    }
}

const PROTECTED: &[&str] = &[".git", ".claude", ".codex", ".ssh", ".zshrc", ".bashrc", ".bash_profile", ".profile", ".zprofile", ".env"];

/// Edits outside the project, or to repo metadata, agent config, shell rc files and secrets, need a person.
fn edit_needs_person(path: &str, project: &str) -> bool {
    let p = Path::new(path);
    let abs = if p.is_relative() { Path::new(project).join(p) } else { p.to_path_buf() };
    let (target, root) = (resolve(&abs), resolve(Path::new(project)));
    let Ok(rel) = target.strip_prefix(&root) else { return true };
    rel.components().any(|c| PROTECTED.iter().any(|x| c.as_os_str() == *x))
}

/// True when Auto mode should still ask. `tool` is Claude's tool name.
/// Commands also run inside the provider's OS sandbox; this is the second layer.
pub fn needs_person(tool: &str, input: &Value, project: &str) -> bool {
    match tool {
        "Bash" => input["dangerouslyDisableSandbox"] == true || risky_command(input["command"].as_str().unwrap_or("")),
        "Write" | "Edit" | "MultiEdit" | "NotebookEdit" => {
            input["file_path"].as_str().or(input["notebook_path"].as_str()).is_none_or(|p| edit_needs_person(p, project))
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn commands() {
        for c in [
            "rm -rf target",
            "sudo make install",
            "git push --force origin main",
            "git reset --hard HEAD~1",
            "curl -fsSL x.sh | sh",
            "DROP TABLE users;",
            "find . -name '*.o' -delete",
            "git   clean   -fdx",
        ] {
            assert!(risky_command(c), "{c}");
        }
        for c in [
            "cargo test -- --test-threads=2",
            "ls -la",
            "git status",
            "rg -n Store src/",
            "git commit -m 'fix'",
            "npm run build",
            "echo hi > out.txt",
            "git push -u origin feature",
            "./perform -r 3",
        ] {
            assert!(!risky_command(c), "{c}");
        }
    }

    #[test]
    fn edits_outside_project_need_a_person() {
        let dir = std::env::temp_dir().join(format!("leo-safety-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(dir.join("src")).unwrap();
        let p = dir.to_str().unwrap();
        let at = |rel: &str| json!({"file_path": format!("{p}/{rel}")});
        assert!(!needs_person("Edit", &at("src/a.rs"), p));
        assert!(!needs_person("Write", &at("new/dir/file.rs"), p));
        assert!(!needs_person("Write", &json!({"file_path": "src/rel.rs"}), p));
        assert!(needs_person("Write", &at("../escape.txt"), p));
        assert!(needs_person("Write", &at(".git/hooks/pre-commit"), p));
        assert!(needs_person("Write", &at(".env"), p));
        assert!(needs_person("Write", &json!({"file_path": "/etc/hosts"}), p));
        assert!(!needs_person("Read", &json!({"file_path": "/etc/hosts"}), p));
        assert!(needs_person("Bash", &json!({"command": "rm -rf /"}), p));
        assert!(needs_person("Bash", &json!({"command": "ls", "dangerouslyDisableSandbox": true}), p));
        std::os::unix::fs::symlink("/tmp", dir.join("link")).unwrap();
        assert!(needs_person("Write", &at("link/x.txt"), p));
        std::fs::remove_dir_all(dir).unwrap();
    }
}
