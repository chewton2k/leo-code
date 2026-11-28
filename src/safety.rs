//! Decides which agent actions still need a person in Auto mode: destructive or
//! hard-to-undo commands, and edits outside the project folder.

use serde_json::Value;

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

fn outside(path: &str, project: &str) -> bool {
    let p = std::path::Path::new(path);
    if p.is_relative() {
        return path.split('/').any(|s| s == "..");
    }
    !p.starts_with(project) || path.contains("/../")
}

/// True when Auto mode should still ask. `tool` is Claude's tool name or "Bash" for Codex commands.
pub fn needs_person(tool: &str, input: &Value, project: &str) -> bool {
    match tool {
        "Bash" => risky_command(input["command"].as_str().unwrap_or("")),
        "Write" | "Edit" | "MultiEdit" | "NotebookEdit" => {
            input["file_path"].as_str().or(input["notebook_path"].as_str()).is_none_or(|p| outside(p, project))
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
        let p = "/Users/dev/code/app";
        assert!(!needs_person("Edit", &json!({"file_path": "/Users/dev/code/app/src/a.rs"}), p));
        assert!(needs_person("Write", &json!({"file_path": "/Users/dev/.zshrc"}), p));
        assert!(needs_person("Write", &json!({"file_path": "/Users/dev/code/app/../other/x"}), p));
        assert!(!needs_person("Read", &json!({"file_path": "/etc/hosts"}), p));
        assert!(needs_person("Bash", &json!({"command": "rm -rf /"}), p));
    }
}
