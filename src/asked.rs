use crate::state::{Item, Kind};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::Path;

const CAP: usize = 64 * 1024;
pub const UNKNOWN: &str = "The lines are not available";
const WHOLE: &str = "Replaces the whole file";
const EVERY: &str = "Changes every match in the file";

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Edit {
    pub files: Vec<File>,
    pub more: usize,
    pub reason: String,
    pub folder: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct File {
    pub path: String,
    pub added: usize,
    pub removed: usize,
    pub note: String,
    pub lines: Vec<String>,
}

pub fn plain(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        let unseen = c != '\t' && c.is_control()
            || matches!(c, '\u{ad}' | '\u{61c}' | '\u{180e}' | '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{feff}' | '\u{e0000}'..='\u{e007f}');
        if unseen {
            out.push_str(&format!("<U+{:04X}>", c as u32));
        } else {
            out.push(c);
        }
    }
    out
}

fn sided(sign: char, rows: &[&str]) -> Vec<String> {
    rows.iter().map(|row| format!("{sign}{row}")).collect()
}

fn rows(text: &str) -> Vec<&str> {
    if text.is_empty() { vec![] } else { text.split('\n').collect() }
}

fn whole_rows(text: &str) -> Vec<&str> {
    rows(text.strip_suffix('\n').unwrap_or(text))
}

fn replaced(old: &str, new: &str) -> Vec<String> {
    let (old, new) = match (old.strip_suffix('\n'), new.strip_suffix('\n')) {
        (Some(a), Some(b)) => (a, b),
        (Some(a), None) if new.is_empty() => (a, new),
        (None, Some(b)) if old.is_empty() => (old, b),
        _ => (old, new),
    };
    let (a, b) = (rows(old), rows(new));
    let head = a.iter().zip(&b).take_while(|(x, y)| x == y).count();
    let tail = a[head..].iter().rev().zip(b[head..].iter().rev()).take_while(|(x, y)| x == y).count();
    let (a_end, b_end) = (a.len() - tail, b.len() - tail);
    [sided(' ', &a[..head]), sided('-', &a[head..a_end]), sided('+', &b[head..b_end]), sided(' ', &a[a_end..])].concat()
}

fn patch(text: &str) -> Vec<String> {
    let hunks = text.lines().any(|line| line.starts_with("@@"));
    let mut left = (0, 0);
    let mut out = vec![];
    for line in whole_rows(text) {
        if line.starts_with("@@") {
            left = hunk_size(line);
            out.push(line.to_string());
            continue;
        }
        let inside = left != (0, 0);
        let header = ["diff --git ", "index ", "--- ", "+++ ", "Index: ", "==="].iter().any(|start| line.starts_with(start));
        if hunks && !inside && header {
            continue;
        }
        match line.as_bytes().first() {
            Some(b'-') => left.0 = left.0.saturating_sub(1),
            Some(b'+') => left.1 = left.1.saturating_sub(1),
            Some(b'\\') => {}
            _ => left = (left.0.saturating_sub(1), left.1.saturating_sub(1)),
        }
        out.push(if line.is_empty() { " ".into() } else { line.to_string() });
    }
    out
}

fn hunk_size(header: &str) -> (usize, usize) {
    let size = |sign: char| {
        let range = header.split(' ').find_map(|word| word.strip_prefix(sign))?;
        range.split_once(',').map_or(Some(1), |(_, n)| n.parse().ok())
    };
    size('-').zip(size('+')).unwrap_or((usize::MAX, usize::MAX))
}

fn shown_path(path: &str, cwd: &str) -> String {
    let own = Path::new(path).strip_prefix(cwd).ok().filter(|_| !cwd.is_empty()).and_then(Path::to_str).filter(|rel| !rel.is_empty());
    plain(&own.map_or_else(|| crate::ui::tilde(path, &std::env::var("HOME").unwrap_or_default()), String::from))
}

fn reason(paths: &[String], why: &str) -> String {
    let holds = |names: &[&str]| paths.iter().any(|path| path.split('/').any(|part| names.contains(&part)));
    let secret = paths.iter().any(|path| path.split('/').any(|part| part.starts_with(".env")))
        || holds(&[".ssh", ".aws", ".gnupg", ".kube", ".docker", ".netrc", ".npmrc"]);
    let many = paths.len() > 1;
    match why {
        "edits a file outside the project" => "Outside the project.".into(),
        "edits repo metadata, agent config or secrets" if holds(&[".git", ".claude", ".codex", ".copilot", ".agents", ".mcp.json"]) => {
            (if many { "These files change how Git and agents behave." } else { "This file changes how Git and agents behave." }).into()
        }
        "edits repo metadata, agent config or secrets" if secret => (if many { "These files can hold secrets." } else { "This file can hold secrets." }).into(),
        _ => format!("{}{why}.", crate::claude::NEEDS_APPROVAL),
    }
}

impl Edit {
    pub fn of_tool(name: &str, input: &Value, cwd: &str, why: &str) -> Option<Edit> {
        if !matches!(name, "Write" | "Edit" | "MultiEdit" | "NotebookEdit") {
            return None;
        }
        let path = input["file_path"].as_str().or(input["notebook_path"].as_str())?;
        let exists = Path::new(cwd).join(path).exists();
        let pair = |edit: &Value| Some(replaced(edit["old_string"].as_str()?, edit["new_string"].as_str()?));
        let (lines, note) = match name {
            "Write" if input["content"].is_string() => {
                let text = input["content"].as_str().unwrap_or_default();
                (Some(sided('+', &whole_rows(text))), if exists { WHOLE } else { "" })
            }
            "Write" => (input["diff"].as_str().map(patch).filter(|lines| !lines.is_empty()), ""),
            "Edit" => (pair(input), if input["replace_all"] == true { EVERY } else { "" }),
            "MultiEdit" => {
                let edits = input["edits"].as_array().filter(|edits| !edits.is_empty());
                let every = edits.into_iter().flatten().any(|edit| edit["replace_all"] == true);
                (edits.and_then(|edits| edits.iter().map(pair).collect::<Option<Vec<_>>>()).map(|all| all.concat()), if every { EVERY } else { "" })
            }
            _ => (None, ""),
        };
        let mut edit = Edit::default();
        edit.push(shown_path(path, cwd), note, lines);
        edit.reason = reason(&[edit.files.first().map_or_else(String::new, |f| f.path.clone())], why);
        Some(edit)
    }

    pub fn of_changes(changes: &Value, cwd: &str) -> Edit {
        let mut edit = Edit::default();
        for change in changes.as_array().into_iter().flatten() {
            let kind = &change["kind"];
            let lines = change["diff"].as_str().map(|text| match kind["type"].as_str() {
                Some("add") => sided('+', &whole_rows(text)),
                Some("delete") => sided('-', &whole_rows(text)),
                _ => patch(text),
            });
            let moved = kind["move_path"].as_str().map(|to| format!("Moves to {}", shown_path(to, cwd))).unwrap_or_default();
            edit.push(shown_path(change["path"].as_str().unwrap_or_default(), cwd), &moved, lines);
        }
        edit
    }

    pub fn because(mut self, why: &str, said: &str, folder: Option<&str>) -> Edit {
        let paths: Vec<String> = self.files.iter().map(|file| file.path.clone()).collect();
        self.reason = reason(&paths, why);
        if !said.trim().is_empty() {
            self.reason.push_str(&format!(" {}", plain(&crate::state::truncate(said.trim(), 1024).replace('\n', " "))));
        }
        self.folder = folder.map(|folder| shown_path(folder, "")).unwrap_or_default();
        self
    }

    fn push(&mut self, path: String, note: &str, lines: Option<Vec<String>>) {
        let note = match (&lines, note) {
            (None, "") => UNKNOWN.into(),
            (None, note) => format!("{note}. {UNKNOWN}"),
            (_, note) => note.into(),
        };
        let mut file = File { path, note, ..File::default() };
        let mut room = CAP.saturating_sub(self.files.iter().map(|f| f.path.len() + f.lines.iter().map(|l| l.len() + 1).sum::<usize>()).sum::<usize>() + file.path.len());
        for line in lines.into_iter().flatten() {
            file.added += usize::from(line.starts_with('+'));
            file.removed += usize::from(line.starts_with('-'));
            let line = if self.more == 0 { plain(&line) } else { String::new() };
            if self.more == 0 && line.len() < room {
                room -= line.len() + 1;
                file.lines.push(line);
            } else {
                self.more += 1;
            }
        }
        if room == 0 && file.lines.is_empty() {
            self.more += 1;
        } else {
            self.files.push(file);
        }
    }

    pub fn received(sent: &Value) -> Option<Edit> {
        let sent: Edit = serde_json::from_value(sent.clone()).ok()?;
        let clean = |text: &str| plain(&crate::state::truncate(text, 2048));
        let mut edit = Edit { reason: clean(&sent.reason), folder: clean(&sent.folder), ..Edit::default() };
        for file in sent.files {
            let (added, removed, before) = (file.added, file.removed, edit.files.len());
            edit.push(clean(&file.path), &clean(&file.note), Some(file.lines));
            if let Some(last) = edit.files.get_mut(before) {
                (last.added, last.removed) = (added, removed);
            }
        }
        edit.more = edit.more.saturating_add(sent.more);
        Some(edit)
    }

    pub fn masked(mut self) -> Edit {
        self.reason = crate::remote::masked(&[], &self.reason);
        for file in &mut self.files {
            if crate::remote::is_secret_path(&file.path) {
                file.lines.clear();
                file.note = crate::remote::HIDDEN.into();
            } else {
                let rows = crate::remote::redact_secret_lines(file.lines.iter().map(String::as_str).collect()).0;
                for (line, row) in file.lines.iter_mut().zip(rows).filter(|(line, row)| *line != row) {
                    *line = format!("{}{row}", line.chars().next().unwrap_or(' '));
                }
            }
        }
        self
    }

    pub fn title(&self) -> String {
        match &self.files[..] {
            [] => "Edit files".into(),
            [file] => format!("Edit {}", file.path.rsplit('/').find(|part| !part.is_empty()).unwrap_or(&file.path)),
            files => format!("Edit {} files", files.len()),
        }
    }

    pub fn saved(&self) -> String {
        serde_json::to_string(self).unwrap_or_default()
    }

    pub fn on(item: &Item) -> Option<Edit> {
        matches!(item.kind, Kind::Approval { .. }).then(|| serde_json::from_str(&item.diff).ok()).flatten()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::tests::TestDir;
    use serde_json::json;

    #[test]
    fn each_edit_tool_shows_its_lines_and_what_it_does_to_the_file() {
        let dir = TestDir::new();
        let cwd = dir.0.to_str().unwrap();
        let env = dir.file(".env", b"A=1\n");
        let secrets = "edits repo metadata, agent config or secrets";
        let edit = Edit::of_tool("Edit", &json!({"file_path": env, "old_string": "# mail\nA=1\nend", "new_string": "# mail\nA=2\nB=3\nend"}), cwd, secrets).unwrap();
        assert_eq!(edit.files[0], File { path: ".env".into(), added: 2, removed: 1, note: String::new(), lines: [" # mail", "-A=1", "+A=2", "+B=3", " end"].map(String::from).into() });
        assert_eq!((edit.title().as_str(), edit.reason.as_str(), edit.more), ("Edit .env", "This file can hold secrets.", 0));
        let write = Edit::of_tool("Write", &json!({"file_path": env, "content": "A=9\n"}), cwd, secrets).unwrap();
        assert_eq!((write.files[0].note.as_str(), write.files[0].lines.as_slice()), (WHOLE, &["+A=9".to_string()][..]));
        let fresh = Edit::of_tool("Write", &json!({"file_path": "/nowhere/new.txt", "content": ""}), cwd, "edits a file outside the project").unwrap();
        assert_eq!((fresh.files[0].note.as_str(), fresh.files[0].lines.len(), fresh.reason.as_str()), ("", 0, "Outside the project."));
        let book = Edit::of_tool("NotebookEdit", &json!({"notebook_path": "a.ipynb", "new_source": "x"}), cwd, secrets).unwrap();
        assert_eq!(book.files[0].note, UNKNOWN);
        let many = Edit::of_tool("MultiEdit", &json!({"file_path": "a", "edits": [{"old_string": "x", "new_string": "y"}, {"old_string": "x"}]}), cwd, secrets).unwrap();
        assert_eq!((many.files[0].note.as_str(), many.files[0].lines.len()), (UNKNOWN, 0));
        assert!(Edit::of_tool("Bash", &json!({"command": "ls"}), cwd, secrets).is_none());
    }

    #[test]
    fn a_line_added_at_the_end_or_an_unseen_character_is_visible() {
        assert_eq!(replaced("a", "a\n"), [" a", "+"]);
        assert_eq!(replaced("a\n", "b\n"), ["-a", "+b"]);
        assert_eq!(replaced("", "new\n"), ["+new"]);
        assert_eq!(replaced("gone\n", ""), ["-gone"]);
        assert_eq!(plain("a\u{202e}b\r\tc\u{200b}"), "a<U+202E>b<U+000D>\tc<U+200B>");
    }

    #[test]
    fn a_provider_patch_keeps_every_changed_line_and_drops_only_its_headers() {
        let text = "diff --git a/x b/x\n--- a/x\n+++ b/x\n@@ -1,2 +1,2 @@\n--- gone\n+++ here\n keep\n";
        assert_eq!(patch(text), ["@@ -1,2 +1,2 @@", "--- gone", "+++ here", " keep"]);
        assert_eq!(patch("@@\n--- gone\n+new"), ["@@", "--- gone", "+new"]);
        assert_eq!(patch("--- gone\n+new"), ["--- gone", "+new"]);
        let edit = Edit::of_changes(&json!([
            {"path": "/p/a", "kind": {"type": "add"}, "diff": "one\ntwo\n"},
            {"path": "/p/b", "kind": {"type": "update", "move_path": "/p/c"}, "diff": "@@ -1 +1 @@\n-x\n+y\n"},
            {"path": "/q/d", "kind": {"type": "update"}},
        ]), "/p").because("edits files leo cannot see", "", Some("/q"));
        assert_eq!(edit.files.iter().map(|f| (f.path.as_str(), f.added, f.removed, f.note.as_str())).collect::<Vec<_>>(), [
            ("a", 2, 0, ""), ("b", 1, 1, "Moves to c"), ("/q/d", 0, 0, UNKNOWN),
        ]);
        assert_eq!((edit.title().as_str(), edit.folder.as_str()), ("Edit 3 files", "/q"));
    }

    #[test]
    fn a_long_edit_says_how_many_lines_it_left_out_also_after_a_trip_to_another_mac() {
        let content: String = (0..5000).map(|n| format!("line number {n} of a long file\n")).collect();
        let edit = Edit::of_tool("Write", &json!({"file_path": "/nowhere/big", "content": content}), "/p", "x").unwrap();
        assert_eq!((edit.files[0].lines.len() + edit.more, edit.files[0].added), (5000, 5000));
        assert!(edit.more > 0 && edit.files[0].lines.iter().map(|l| l.len() + 1).sum::<usize>() <= CAP);
        let sent = Edit::received(&serde_json::to_value(&edit).unwrap()).unwrap();
        assert_eq!(sent, edit);
        let one = Edit::of_tool("Write", &json!({"file_path": "/nowhere/big", "content": "x".repeat(CAP * 2)}), "/p", "x").unwrap();
        assert_eq!((one.files[0].lines.len(), one.more), (0, 1));
    }

    #[test]
    fn a_secret_file_leaves_without_its_lines_and_other_files_without_their_keys() {
        let changes = json!([
            {"path": "/p/.env", "kind": {"type": "add"}, "diff": "PASSWORD=hunter2\n"},
            {"path": "/p/a.js", "kind": {"type": "add"}, "diff": "let a = 1;\nlet k = 'ghp_abcdefghijklmnop';\n"},
        ]);
        let masked = Edit::of_changes(&changes, "/p").masked();
        let told = Edit { reason: "needs ghp_abcdefghijklmnopqrstuvwxyz0123456789".into(), ..Edit::default() }.masked();
        assert!(!told.reason.contains("ghp_"), "{}", told.reason);
        assert_eq!((masked.files[0].added, masked.files[0].lines.len(), masked.files[0].note.as_str()), (1, 0, crate::remote::HIDDEN));
        assert_eq!(masked.files[1].lines, ["+let a = 1;", "+[redacted: looks like a secret]"]);
        let sent = masked.saved();
        assert!(!sent.contains("hunter2") && !sent.contains("ghp_"));
    }
}
