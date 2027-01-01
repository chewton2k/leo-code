use crate::core::{AUTO_DETAIL, Core};
use crate::state::{Kind, State, Thread};
use std::fs::File;
use std::io::{BufRead, BufReader};
use std::path::Path;

pub(crate) const LEAST: usize = 3;
pub(crate) const MOST: usize = 50;
const BEFORE: usize = 34;
const AFTER: usize = 86;

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Hit {
    pub thread: String,
    pub item: String,
    pub count: usize,
    pub line: [String; 3],
}

pub(crate) struct Scope<'a> {
    pub allowed: fn(&State, &Thread) -> bool,
    pub mask: Option<fn(&str) -> String>,
    pub stop: &'a dyn Fn() -> bool,
}

#[derive(serde::Deserialize)]
struct Said {
    id: String,
    text: String,
    #[serde(default)]
    detail: String,
}

pub(crate) fn chats(core: &Core, query: &str, scope: &Scope) -> Vec<Hit> {
    let words = Words::new(query);
    let mut threads: Vec<_> = {
        let st = core.lock();
        st.threads.iter().enumerate().filter(|(_, t)| (scope.allowed)(&st, t)).map(|(at, t)| (t.last_active, at, t.id.clone())).collect()
    };
    threads.sort_by_key(|(active, ..)| std::cmp::Reverse(*active));
    let mut hits = Vec::new();
    for (_, at, thread) in threads {
        if hits.len() == MOST || (scope.stop)() {
            break;
        }
        let open: Option<Vec<Said>> = {
            let st = core.lock();
            let Some(t) = st.threads.get(at).filter(|t| t.id == thread).or_else(|| st.thread(&thread)) else { continue };
            t.loaded.then(|| {
                t.items.iter().filter(|i| matches!(i.kind, Kind::User | Kind::Assistant))
                    .map(|i| Said { id: i.id.clone(), text: i.text.clone(), detail: i.detail.clone() }).collect()
            })
        };
        let found = match open {
            Some(said) => said.iter().fold(None, |found, said| words.look(said, found, scope.mask)),
            None => words.scan(&core.store.thread_path(&thread), scope),
        };
        hits.extend(found.map(|(item, count, line)| Hit { thread, item, count, line }));
    }
    hits
}

type Found = Option<(String, usize, [String; 3])>;

struct Words {
    lower: String,
    saved: Option<String>,
}

impl Words {
    fn new(query: &str) -> Self {
        let lower = query.trim().to_lowercase();
        let saved = lower.is_ascii().then(|| serde_json::Value::from(lower.as_str()).to_string()).map(|quoted| quoted[1..quoted.len() - 1].to_string());
        Self { lower, saved }
    }

    fn scan(&self, path: &Path, scope: &Scope) -> Found {
        let mut file = BufReader::with_capacity(256 * 1024, File::open(path).ok()?);
        let (mut line, mut found) = (Vec::new(), None);
        loop {
            line.clear();
            if (scope.stop)() || file.read_until(b'\n', &mut line).ok()? == 0 {
                return found;
            }
            let Ok(text) = std::str::from_utf8(&line) else { continue };
            let kind = text.split_once("\"kind\":").map_or("", |(_, rest)| rest);
            if !kind.starts_with("\"User\"") && !kind.starts_with("\"Assistant\"") {
                continue;
            }
            if scope.mask.is_none() && self.saved.as_ref().is_some_and(|saved| !text.to_ascii_lowercase().contains(saved.as_str())) {
                continue;
            }
            if let Ok(said) = serde_json::from_str::<Said>(text) {
                found = self.look(&said, found, scope.mask);
            }
        }
    }

    fn look(&self, said: &Said, found: Found, mask: Option<fn(&str) -> String>) -> Found {
        if self.lower.is_empty() || said.detail == AUTO_DETAIL {
            return found;
        }
        let masked = mask.map(|mask| mask(&said.text));
        let text = masked.as_deref().unwrap_or(&said.text);
        let lower = text.to_lowercase();
        let Some((at, _)) = lower.rmatch_indices(&self.lower).next() else { return found };
        let count = lower.matches(&self.lower).count() + found.map_or(0, |(_, count, _)| count);
        Some((said.id.clone(), count, around(text, at, at + self.lower.len())))
    }
}

fn around(text: &str, from: usize, to: usize) -> [String; 3] {
    let (mut start, mut end, mut lowered) = (0, text.len(), 0);
    for (at, letter) in text.char_indices() {
        if lowered <= from {
            start = at;
        }
        if lowered >= to {
            end = at;
            break;
        }
        lowered += letter.to_lowercase().map(char::len_utf8).sum::<usize>();
    }
    let first = text[..start].char_indices().rev().nth(BEFORE - 1).map_or(0, |(at, _)| at);
    let last = text[end..].char_indices().nth(AFTER).map_or(text.len(), |(at, _)| end + at);
    let (before, after) = (one_line(&text[first..start]), one_line(&text[end..last]));
    [
        format!("{}{}", if first > 0 { "…" } else { "" }, before.trim_start()),
        one_line(&text[start..end]),
        format!("{}{}", after.trim_end(), if last < text.len() { "…" } else { "" }),
    ]
}

fn one_line(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for letter in text.chars() {
        if !letter.is_whitespace() && !letter.is_control() {
            out.push(letter);
        } else if !out.ends_with(' ') {
            out.push(' ');
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::{Item, Provider};
    use crate::store::Store;
    use std::sync::Arc;

    const ALL: Scope = Scope { allowed: |_, _| true, mask: None, stop: &|| false };

    fn closed(core: &Core, id: &str, active: i64, items: &[(Kind, &str)]) -> std::path::PathBuf {
        let path = core.store.thread_path(id);
        let lines: Vec<String> = items.iter().enumerate().map(|(at, (kind, text))| {
            let mut item = Item::new(kind.clone(), *text);
            item.id = format!("{id}-{at}");
            serde_json::to_string(&item).unwrap() + "\n"
        }).collect();
        core.edit(id, |t| {
            (t.loaded, t.last_active) = (false, active);
            t.items.clear();
        });
        core.store.flush();
        std::fs::write(&path, lines.concat()).unwrap();
        path
    }

    fn start() -> (Arc<crate::core::tests::TestDir>, Arc<Core>, [String; 2]) {
        let dir = crate::core::tests::TestDir::new();
        let core = Core::new(Store::open(dir.0.clone()), || {});
        let project = core.open_project(&dir.0.to_string_lossy());
        let ids = [(); 2].map(|()| core.new_thread(&project, Provider::Claude, "default", None));
        (dir, core, ids)
    }

    #[test]
    fn finds_the_newest_message_of_each_chat_and_leaves_files_alone() {
        let (_dir, core, [old, new]) = start();
        closed(&core, &old, 10, &[(Kind::User, "Open the Section page"), (Kind::Tool, "section"), (Kind::Thinking, "section")]);
        let path = closed(&core, &new, 20, &[(Kind::User, "A \"section\" first"), (Kind::Assistant, "One section.\nThen   the second SECTION."), (Kind::Assistant, "Done")]);
        let mut bytes = std::fs::read(&path).unwrap();
        bytes.extend(b"{\"id\":\"cut\",\"kind\":\"User\",\"text\":\"section");
        std::fs::write(&path, &bytes).unwrap();
        let hits = chats(&core, " Section ", &ALL);
        assert_eq!(hits.iter().map(|hit| (hit.thread.as_str(), hit.count)).collect::<Vec<_>>(), [(new.as_str(), 3), (old.as_str(), 1)]);
        assert_eq!(hits[0].item, format!("{new}-1"));
        assert_eq!(hits[0].line, ["One section. Then the second ", "SECTION", "."].map(String::from));
        assert_eq!(chats(&core, "a \"section\"", &ALL).len(), 1);
        assert_eq!(std::fs::read(&path).unwrap(), bytes);
        std::fs::remove_file(&path).unwrap();
        assert_eq!(chats(&core, "section", &ALL).len(), 1);
    }

    #[test]
    fn reads_open_chats_from_memory_and_stops_when_told() {
        let (_dir, core, [one, two]) = start();
        closed(&core, &two, 1, &[(Kind::User, "Économie")]);
        core.edit(&one, |t| {
            t.loaded = true;
            t.items = vec![Item::new(Kind::Assistant, "not saved yet: économie")];
        });
        assert_eq!(chats(&core, "ÉCONOMIE", &ALL).len(), 2);
        assert!(chats(&core, "économie", &Scope { stop: &|| true, ..ALL }).is_empty());
        let hidden = Scope { allowed: |_, t| t.loaded, mask: Some(|text| text.replace("saved", "***")), stop: &|| false };
        assert_eq!(chats(&core, "économie", &hidden).len(), 1);
        assert!(chats(&core, "saved", &hidden).is_empty());
    }

    #[test]
    fn closed_chats_match_only_the_masked_text() {
        let (_dir, core, [id, _]) = start();
        closed(&core, &id, 1, &[(Kind::Assistant, "private")]);
        let scope = Scope { mask: Some(|_| "hidden".into()), ..ALL };
        assert!(chats(&core, "private", &scope).is_empty());
        assert_eq!(chats(&core, "hidden", &scope).len(), 1);
    }

    #[test]
    fn long_messages_are_cut_around_the_match() {
        let text = format!("{}İ needle{}", "x".repeat(500), " y".repeat(500));
        let at = text.to_lowercase().find("needle").unwrap();
        let [before, hit, after] = around(&text, at, at + 6);
        assert_eq!(hit, "needle");
        assert!(before.starts_with('…') && before.ends_with("İ ") && before.chars().count() == BEFORE + 1);
        assert!(after.ends_with('…') && after.chars().count() <= AFTER + 1);
    }
}
