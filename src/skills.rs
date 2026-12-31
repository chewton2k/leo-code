//! Slash-menu entries: skills and commands each provider can run. Reads only small files; the UI goes through `cached`.

use crate::{core::Core, state::Provider};
use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const FRESH: Duration = Duration::from_secs(30);
const DIR_CAP: usize = 300;
const HEAD: u64 = 8192;

#[derive(Clone, Debug, PartialEq)]
pub struct Skill {
    pub name: String,
    pub description: String,
    /// "project", "user", "plugin", "codex" or "built-in".
    pub source: &'static str,
}

type SlotEntry<T> = (Option<Instant>, Arc<Vec<T>>, bool);

/// A keyed list that loads on a spawned thread and serves the last result for `FRESH`, so the UI never waits.
pub struct Slots<T>(Mutex<BTreeMap<String, SlotEntry<T>>>);

impl<T: Send + Sync + 'static> Slots<T> {
    pub const fn new() -> Self {
        Self(Mutex::new(BTreeMap::new()))
    }

    fn peek(&self, key: &str) -> Option<Arc<Vec<T>>> {
        let slots = self.0.lock().unwrap_or_else(|e| e.into_inner());
        slots.get(key).filter(|entry| entry.0.is_some()).map(|entry| entry.1.clone())
    }

    pub fn get(&'static self, key: &str, load: impl FnOnce() -> Vec<T> + Send + 'static, wake: impl FnOnce() + Send + 'static) -> Arc<Vec<T>> {
        self.get_status(key, load, wake).0
    }

    pub fn get_status(
        &'static self,
        key: &str,
        load: impl FnOnce() -> Vec<T> + Send + 'static,
        wake: impl FnOnce() + Send + 'static,
    ) -> (Arc<Vec<T>>, bool) {
        let mut m = self.0.lock().unwrap_or_else(|e| e.into_inner());
        let e = m.entry(key.to_string()).or_insert_with(|| (None, Arc::new(Vec::new()), false));
        if !e.2 && e.0.is_none_or(|t| t.elapsed() > FRESH) {
            e.2 = true;
            let key = key.to_string();
            std::thread::spawn(move || {
                let v = Arc::new(load());
                self.0.lock().unwrap_or_else(|e| e.into_inner()).insert(key, (Some(Instant::now()), v, false));
                wake();
            });
        }
        (e.1.clone(), e.0.is_some())
    }
}

static SLOTS: Slots<Skill> = Slots::new();

#[cfg(test)]
pub(crate) fn seed(project_dir: &str, provider: Provider, names: &[&str]) {
    let list = names.iter().map(|name| Skill { name: name.to_string(), description: String::new(), source: "user" }).collect();
    let key = format!("{}\0{project_dir}", provider.name());
    SLOTS.0.lock().unwrap_or_else(|e| e.into_inner()).insert(key, (Some(Instant::now()), Arc::new(list), false));
}

pub fn known(project_dir: &str, provider: Provider, wake: impl FnOnce() + Send + 'static) -> Arc<Vec<Skill>> {
    known_status(project_dir, provider, wake).0
}

pub fn known_status(project_dir: &str, provider: Provider, wake: impl FnOnce() + Send + 'static) -> (Arc<Vec<Skill>>, bool) {
    let key = format!("{}\0{project_dir}", provider.name());
    if let Some(list) = SLOTS.peek(&key) {
        return (list, true);
    }
    let dir = project_dir.to_owned();
    SLOTS.get_status(&format!("local\0{key}"), move || {
        load(Path::new(&dir), std::env::var_os("HOME").map(PathBuf::from).as_deref(), provider, None)
    }, wake)
}

/// The cached list for a project and provider; empty until the first load lands, then `wake` is called.
pub fn cached(core: Arc<Core>, project_dir: &str, provider: Provider, wake: impl FnOnce() + Send + 'static) -> Arc<Vec<Skill>> {
    let dir = project_dir.to_string();
    SLOTS.get(&format!("{}\0{project_dir}", provider.name()), move || {
        let codex = (provider == Provider::Codex).then(|| crate::codex::list_skills(&core, &dir)).flatten();
        load(Path::new(&dir), std::env::var_os("HOME").map(PathBuf::from).as_deref(), provider, codex)
    }, wake)
}

pub fn is_installed(skill: &Skill) -> bool {
    !matches!(skill.source, "built-in" | "leo")
}

pub fn distance(a: &str, b: &str) -> usize {
    let a: Vec<char> = a.chars().flat_map(char::to_lowercase).collect();
    let b: Vec<char> = b.chars().flat_map(char::to_lowercase).collect();
    let (n, m) = (a.len(), b.len());
    if n == 0 {
        return m;
    }
    if m == 0 {
        return n;
    }
    let mut prev2 = vec![0usize; m + 1];
    let mut prev: Vec<usize> = (0..=m).collect();
    let mut cur = vec![0usize; m + 1];
    for i in 1..=n {
        cur[0] = i;
        for j in 1..=m {
            let cost = usize::from(a[i - 1] != b[j - 1]);
            let mut best = (prev[j] + 1).min(cur[j - 1] + 1).min(prev[j - 1] + cost);
            if i > 1 && j > 1 && a[i - 1] == b[j - 2] && a[i - 2] == b[j - 1] {
                best = best.min(prev2[j - 2] + 1);
            }
            cur[j] = best;
        }
        std::mem::swap(&mut prev2, &mut prev);
        std::mem::swap(&mut prev, &mut cur);
    }
    prev[m]
}

pub fn closest<'a>(list: &'a [Skill], word: &str, installed_only: bool) -> Option<&'a str> {
    let q = word.to_lowercase();
    let q_len = q.chars().count();
    let most = if q_len <= 4 { 1 } else { 2 };
    let mut best: Option<(usize, &str)> = None;
    for s in list {
        if installed_only && !is_installed(s) {
            continue;
        }
        if s.name.chars().count().abs_diff(q_len) > 3 {
            continue;
        }
        let d = distance(&q, &s.name);
        if s.name != word && d <= most && best.is_none_or(|(bd, bn)| (d, s.name.len(), s.name.as_str()) < (bd, bn.len(), bn)) {
            best = Some((d, s.name.as_str()));
        }
    }
    best.map(|(_, name)| name)
}

fn after_use_chars(chars: &[char]) -> bool {
    let mut i = chars.len();
    while i > 0 && chars[i - 1].is_whitespace() {
        i -= 1;
    }
    if i == chars.len() || i < 3 {
        return false;
    }
    matches!((chars[i - 3], chars[i - 2], chars[i - 1]), ('u' | 'U', 's' | 'S', 'e' | 'E'))
        && (i == 3 || (!chars[i - 4].is_alphanumeric() && chars[i - 4] != '_'))
}

fn word_char(c: char) -> bool {
    c.is_alphanumeric() || matches!(c, '-' | '_' | ':')
}

pub fn plain_word_candidate(draft: &str, cursor: usize) -> Option<(usize, usize)> {
    let chars: Vec<char> = draft.chars().collect();
    let end = cursor.min(chars.len());
    let start = chars[..end].iter().rposition(|c| c.is_whitespace()).map_or(0, |i| i + 1);
    if end - start < 4 || chars.get(end).copied().is_some_and(word_char) {
        return None;
    }
    if !chars[start..end].iter().copied().all(word_char) {
        return None;
    }
    Some((start, end))
}

pub fn plain_word_suggestions<'a>(list: &'a [Skill], draft: &str, cursor: usize, limit: usize) -> Option<(usize, usize, Vec<&'a Skill>)> {
    let (start, end) = plain_word_candidate(draft, cursor)?;
    let chars: Vec<char> = draft.chars().collect();
    let q: String = chars[start..end].iter().flat_map(|c| c.to_lowercase()).collect();
    let after_use = after_use_chars(&chars[..start]);
    let mut rows: Vec<&Skill> = list
        .iter()
        .filter(|s| {
            if !is_installed(s) || !(s.name.contains('-') || after_use) {
                return false;
            }
            let name = s.name.to_lowercase();
            name.starts_with(&q) && name != q
        })
        .collect();
    if rows.is_empty() {
        return None;
    }
    rows.sort_by_key(|s| (s.name.len(), s.name.as_str()));
    rows.truncate(limit);
    Some((start, end, rows))
}

pub fn slash_typo<'a>(list: &'a [Skill], draft: &str, cursor: usize) -> Option<(usize, usize, String, &'a str)> {
    let chars: Vec<char> = draft.chars().collect();
    let end = cursor.min(chars.len());
    let start = chars[..end].iter().rposition(|c| c.is_whitespace()).map_or(0, |i| i + 1);
    let word_end = chars[end..].iter().position(|c| c.is_whitespace()).map_or(chars.len(), |i| end + i);
    if chars.get(start) != Some(&'/') || end <= start || word_end <= start + 1 {
        return None;
    }
    let name_chars = &chars[start + 1..word_end];
    if name_chars.len() <= 2 || !name_chars.iter().copied().all(word_char) {
        return None;
    }
    let raw: String = name_chars.iter().collect();
    let q = raw.to_lowercase();
    if list.iter().any(|s| s.name.to_lowercase() == q) {
        return None;
    }
    let query_at_cursor: String = chars[start + 1..end].iter().flat_map(|c| c.to_lowercase()).collect();
    if list.iter().any(|s| rank(&s.name, &query_at_cursor).is_some()) {
        return None;
    }
    let fix = closest(list, &q, false)?;
    Some((start, word_end, raw, fix))
}

/// Case-insensitive match quality, lower is better: prefix, substring, then subsequence. `q` must be lowercase.
pub fn rank(hay: &str, q: &str) -> Option<u8> {
    let h = hay.to_lowercase();
    if h.starts_with(q) {
        return Some(0);
    }
    if h.contains(q) {
        return Some(1);
    }
    let mut it = h.chars();
    q.chars().all(|c| it.any(|x| x == c)).then_some(2)
}

/// leo's own commands: leo runs them instead of sending them to the agent, for both providers.
pub const LEO_COMMANDS: &[(&str, &str)] = &[
    ("leo:goal", "Iterate until a measured number improves: min|max [target] <command>, review, or off"),
    ("leo:until", "Keep working until a time: HH:MM [mission], or off"),
    ("leo:review", "Review uncommitted changes, the last turn (last), or the whole branch (branch)"),
    ("leo:btw", "Ask a side question in a new read-only thread"),
    ("leo:pr-explain", "Explain a pull request [#number] or this branch’s PR"),
    ("leo:pr-review", "Review a pull request [#number] or this branch’s PR"),
    ("leo:pr-describe", "Draft a title and description for a pull request [#number]"),
    ("leo:pr-ask", "Ask about a pull request [#number] <question>"),
];

fn built_in(name: &str, description: &str) -> Skill {
    Skill { name: name.into(), description: description.into(), source: "built-in" }
}

fn load(project: &Path, home: Option<&Path>, provider: Provider, codex: Option<Vec<Skill>>) -> Vec<Skill> {
    let mut out = Vec::new();
    let has_project = !project.as_os_str().is_empty();
    match provider {
        Provider::Claude => {
            out.push(built_in("compact", "Summarize the conversation to free up context"));
            out.push(built_in("clear", "Start over with an empty conversation"));
            if has_project {
                let c = project.join(".claude");
                skills_in(&c.join("skills"), "project", "", &mut out);
                commands_in(&c.join("commands"), "project", "", &mut out);
            }
            if let Some(h) = home {
                let c = h.join(".claude");
                skills_in(&c.join("skills"), "user", "", &mut out);
                commands_in(&c.join("commands"), "user", "", &mut out);
                for (plugin, dir) in plugins(project, h) {
                    let prefix = format!("{plugin}:");
                    skills_in(&dir.join("skills"), "plugin", &prefix, &mut out);
                    commands_in(&dir.join("commands"), "plugin", &prefix, &mut out);
                }
            }
        }
        Provider::Copilot => {
            out.push(built_in("compact", "Summarize the conversation to free up context"));
            out.push(built_in("plan", "Plan the work before making changes"));
            for (dir, source) in copilot_roots(project, home) {
                skills_in(&dir, source, "", &mut out);
            }
        }
        Provider::Agy => {
            out.push(built_in("compact", "Summarize the conversation to free up context"));
            if has_project {
                for d in [".gemini", ".agents", ".agent"] {
                    skills_in(&project.join(d).join("skills"), "project", "", &mut out);
                }
            }
            if let Some(h) = home {
                for d in [h.join(".gemini/config/skills"), h.join(".agents/skills")] {
                    skills_in(&d, "agy", "", &mut out);
                }
            }
        }
        Provider::Codex => {
            out.push(built_in("compact", "Summarize the conversation to free up context"));
            if let Some(skills) = codex {
                out.extend(skills);
            } else {
                if has_project {
                    for d in [".codex", ".agents"] {
                        skills_in(&project.join(d).join("skills"), "project", "", &mut out);
                    }
                }
                if let Some(h) = home {
                    for d in [h.join(".codex/skills"), h.join(".codex/skills/.system"), h.join(".agents/skills")] {
                        skills_in(&d, "codex", "", &mut out);
                    }
                }
            }
        }
    }
    out.extend(LEO_COMMANDS.iter().map(|(name, description)| Skill { name: name.to_string(), description: description.to_string(), source: "leo" }));
    let mut seen = HashSet::new();
    out.retain(|s| seen.insert(s.name.clone()));
    out
}

pub(crate) fn copilot_roots(project: &Path, home: Option<&Path>) -> Vec<(PathBuf, &'static str)> {
    let mut roots = vec![];
    if !project.as_os_str().is_empty() {
        for dir in [".github/skills", ".copilot/skills", ".agents/skills", ".claude/skills", ".codex/skills"] {
            roots.push((project.join(dir), "project"));
        }
    }
    if let Some(home) = home {
        for dir in [".copilot/skills", ".agents/skills", ".claude/skills", ".codex/skills", ".codex/skills/.system", ".gemini/config/skills"] {
            roots.push((home.join(dir), "user"));
        }
        roots.extend(plugins(project, home).into_iter().map(|(_, dir)| (dir.join("skills"), "plugin")));
    }
    roots.retain(|(dir, _)| dir.is_dir());
    roots
}

/// Enabled plugins (user and project settings) with the directory of their installed copy.
fn plugins(project: &Path, home: &Path) -> Vec<(String, PathBuf)> {
    let json = |p: PathBuf| fs::read_to_string(p).ok().and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok());
    let mut enabled: BTreeMap<String, bool> = BTreeMap::new();
    let mut files = vec![home.join(".claude/settings.json")];
    if !project.as_os_str().is_empty() {
        files.push(project.join(".claude/settings.json"));
        files.push(project.join(".claude/settings.local.json"));
    }
    for f in files {
        if let Some(m) = json(f).and_then(|v| v.get("enabledPlugins")?.as_object().cloned()) {
            enabled.extend(m.into_iter().filter_map(|(k, v)| Some((k, v.as_bool()?))));
        }
    }
    let Some(installed) = json(home.join(".claude/plugins/installed_plugins.json")) else { return vec![] };
    enabled
        .into_iter()
        .filter(|(_, on)| *on)
        .filter_map(|(key, _)| {
            let entries = installed.get("plugins")?.get(&key)?.as_array()?;
            let e = entries.iter().find(|e| e.get("scope").and_then(|s| s.as_str()) == Some("user")).or(entries.last())?;
            let dir = PathBuf::from(e.get("installPath")?.as_str()?);
            dir.is_dir().then(|| (key.split('@').next().unwrap_or(&key).to_string(), dir))
        })
        .collect()
}

/// `name` and `description` from the YAML frontmatter, or None if the file cannot be read.
fn front(path: &Path) -> Option<[String; 2]> {
    let mut buf = Vec::new();
    fs::File::open(path).ok()?.take(HEAD).read_to_end(&mut buf).ok()?;
    let text = String::from_utf8_lossy(&buf);
    let mut lines = text.trim_start_matches('\u{feff}').lines();
    let mut f = [String::new(), String::new()];
    if lines.next().map(str::trim) != Some("---") {
        return Some(f);
    }
    let mut cur = None;
    for l in lines {
        if l.trim_end() == "---" {
            break;
        }
        if l.starts_with([' ', '\t']) {
            if let (Some(i), false) = (cur, l.trim().is_empty()) {
                let s: &mut String = &mut f[i];
                if !s.is_empty() {
                    s.push(' ');
                }
                s.push_str(l.trim());
            }
            continue;
        }
        cur = match l.split_once(':') {
            Some(("name", v)) => Some((0, v)),
            Some(("description", v)) => Some((1, v)),
            _ => None,
        }
        .map(|(i, v)| {
            let v = v.trim();
            if !matches!(v, ">" | "|" | ">-" | "|-" | ">+" | "|+") {
                f[i] = v.trim_matches(['"', '\'']).to_string();
            }
            i
        });
    }
    f[1] = f[1].chars().take(240).collect();
    Some(f)
}

fn entries(dir: &Path) -> Vec<PathBuf> {
    let Ok(rd) = fs::read_dir(dir) else { return vec![] };
    let mut v: Vec<PathBuf> = rd.flatten().map(|e| e.path()).collect();
    v.sort();
    v.truncate(DIR_CAP);
    v
}

fn skills_in(dir: &Path, source: &'static str, prefix: &str, out: &mut Vec<Skill>) {
    for d in entries(dir) {
        let Some([name, description]) = front(&d.join("SKILL.md")) else { continue };
        let name = if name.is_empty() { d.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default() } else { name };
        out.push(Skill { name: format!("{prefix}{name}"), description, source });
    }
}

fn commands_in(dir: &Path, source: &'static str, prefix: &str, out: &mut Vec<Skill>) {
    for f in entries(dir).into_iter().filter(|f| f.extension().is_some_and(|e| e == "md")) {
        let Some([_, description]) = front(&f) else { continue };
        let name = f.file_stem().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        out.push(Skill { name: format!("{prefix}{name}"), description, source });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Tmp(PathBuf);
    impl Tmp {
        fn new() -> Self {
            Self(std::env::temp_dir().join(format!("leo-skills-{}", uuid::Uuid::new_v4())))
        }
        fn put(&self, rel: &str, text: &str) {
            let p = self.0.join(rel);
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(p, text).unwrap();
        }
    }
    impl Drop for Tmp {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn names(v: &[Skill]) -> Vec<(&str, &str)> {
        v.iter().map(|s| (s.name.as_str(), s.source)).collect()
    }

    #[test]
    fn copilot_menu_uses_the_session_roots_with_project_precedence() {
        let tmp = Tmp::new();
        for path in ["repo/.github/skills/run", "home/.copilot/skills/run", "home/.copilot/skills/test",
            "repo/.claude/skills/build", "repo/.codex/skills/deploy", "home/.agents/skills/lint", "home/.gemini/config/skills/review"] {
            tmp.put(&format!("{path}/SKILL.md"), "do it");
        }
        let list = load(&tmp.0.join("repo"), Some(&tmp.0.join("home")), Provider::Copilot, None);
        assert_eq!(list.iter().filter(|s| is_installed(s)).map(|s| s.name.as_str()).collect::<Vec<_>>(),
            ["run", "build", "deploy", "test", "lint", "review"]);
        assert_eq!(list.iter().find(|s| s.name == "run").unwrap().source, "project");
        assert!(["plan", "compact", "leo:review"].iter().all(|&name| list.iter().any(|s| s.name == name)));
    }

    #[test]
    fn claude_sources_in_order_with_frontmatter() {
        let (proj, home) = (Tmp::new(), Tmp::new());
        proj.put(".claude/skills/review/SKILL.md", "---\nname: review\ndescription: \"Review a diff\"\n---\nbody");
        proj.put(".claude/commands/ship.md", "---\ndescription: Ship it\n---\nrun");
        home.put(".claude/skills/pdf/SKILL.md", "---\ndescription: >\n  Read\n  PDFs\nname: pdf\n---\n");
        home.put(".claude/skills/review/SKILL.md", "---\nname: review\n---\n");
        home.put(".claude/settings.json", r#"{"enabledPlugins":{"fancy@m":true,"off@m":false}}"#);
        let (fancy, off) = (home.0.join("cache/fancy"), home.0.join("cache/off"));
        home.put("cache/fancy/skills/plan/SKILL.md", "---\nname: plan\ndescription: Plan\n---\n");
        home.put("cache/off/skills/nope/SKILL.md", "---\nname: nope\n---\n");
        home.put(
            ".claude/plugins/installed_plugins.json",
            &format!(r#"{{"plugins":{{"fancy@m":[{{"scope":"user","installPath":{:?}}}],"off@m":[{{"installPath":{:?}}}]}}}}"#, fancy, off),
        );
        let v = load(&proj.0, Some(&home.0), Provider::Claude, None);
        assert_eq!(
            names(&v),
            [("compact", "built-in"), ("clear", "built-in"), ("review", "project"), ("ship", "project"), ("pdf", "user"), ("fancy:plan", "plugin"),
             ("leo:goal", "leo"), ("leo:until", "leo"), ("leo:review", "leo"), ("leo:btw", "leo"),
             ("leo:pr-explain", "leo"), ("leo:pr-review", "leo"), ("leo:pr-describe", "leo"), ("leo:pr-ask", "leo")]
        );
        assert_eq!(v[2].description, "Review a diff");
        assert_eq!(v[4].description, "Read PDFs");
    }

    #[test]
    fn codex_reads_its_own_dirs_and_missing_dirs_are_empty() {
        let (proj, home) = (Tmp::new(), Tmp::new());
        home.put(".codex/skills/.system/statusline/SKILL.md", "---\nname: statusline\ndescription: Footer\n---\n");
        home.put(".agents/skills/humanizer/SKILL.md", "no frontmatter");
        proj.put(".claude/skills/ignored/SKILL.md", "---\nname: ignored\n---\n");
        let v = load(&proj.0, Some(&home.0), Provider::Codex, None);
        assert_eq!(
            names(&v),
            [("compact", "built-in"), ("statusline", "codex"), ("humanizer", "codex"), ("leo:goal", "leo"), ("leo:until", "leo"), ("leo:review", "leo"), ("leo:btw", "leo"),
             ("leo:pr-explain", "leo"), ("leo:pr-review", "leo"), ("leo:pr-describe", "leo"), ("leo:pr-ask", "leo")]
        );
        assert_eq!(load(Path::new("/nonexistent-leo"), None, Provider::Claude, None).len(), 2 + LEO_COMMANDS.len());
    }

    #[test]
    fn passive_skill_lookup_uses_local_files_then_reuses_menu_results() {
        let project = Tmp::new();
        project.put(".agents/skills/offline/SKILL.md", "---\nname: offline\ndescription: local\n---");
        let dir = project.0.to_str().unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        known(dir, Provider::Codex, move || tx.send(()).unwrap());
        rx.recv_timeout(Duration::from_secs(5)).unwrap();
        assert!(known(dir, Provider::Codex, || unreachable!()).iter().any(|s| s.name == "offline"));
        let key = format!("{}\0{dir}", Provider::Codex.name());
        assert!(SLOTS.peek(&key).is_none());
        let (tx, rx) = std::sync::mpsc::channel();
        SLOTS.get(&key, || vec![built_in("synced", "")], move || tx.send(()).unwrap());
        rx.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_eq!(known(dir, Provider::Codex, || unreachable!())[0].name, "synced");
    }

    #[test]
    fn rank_orders_prefix_substring_subsequence() {
        assert_eq!((rank("compact", "co"), rank("recompact", "co"), rank("commit", "cmt"), rank("clear", "co")), (Some(0), Some(1), Some(2), None));
    }

    fn sample_skills() -> Vec<Skill> {
        vec![
            built_in("compact", "Summarize"),
            built_in("clear", "Clear"),
            Skill { name: "deep-review".into(), description: "Review diff".into(), source: "user" },
            Skill { name: "deep-research".into(), description: "Research".into(), source: "user" },
            Skill { name: "diagnosing-bugs".into(), description: "Debug".into(), source: "user" },
            Skill { name: "study".into(), description: "Learn".into(), source: "user" },
            Skill { name: "prototype".into(), description: "Experiment".into(), source: "user" },
            Skill { name: "technical-workflow".into(), description: "Build".into(), source: "user" },
            Skill { name: "leo:review".into(), description: "Leo review".into(), source: "leo" },
            Skill { name: "fancy:code-review".into(), description: "Plugin".into(), source: "plugin" },
        ]
    }

    fn suggested(list: &[Skill], draft: &str) -> Vec<String> {
        plain_word_suggestions(list, draft, draft.chars().count(), 4)
            .map(|(_, _, rows)| rows.into_iter().map(|s| s.name.clone()).collect())
            .unwrap_or_default()
    }

    #[test]
    fn distance_and_closest_handle_typos_and_transpositions() {
        let list = sample_skills();
        assert_eq!(distance("deep-reveiw", "deep-review"), 1);
        assert_eq!(distance("deep-reviXX", "deep-review"), 2);
        assert_eq!(distance("deep-review", "deep-review"), 0);
        assert_eq!(distance("DEEP-REVEIW", "deep-review"), 1);
        assert_eq!(distance("café", "cafe"), 1);
        assert_eq!(closest(&list, "deep-reveiw", true), Some("deep-review"));
        assert_eq!(closest(&list, "comapct", true), None);
        assert_eq!(closest(&list, "comapct", false), Some("compact"));
        assert_eq!(closest(&list, "leo:revwie", false), Some("leo:review"));
        assert_eq!(closest(&list, "completely-unknown", false), None);
        assert_eq!(closest(&list, "deep-review", false), None);
    }

    #[test]
    fn plain_word_suggestions_match_hyphenated_or_after_use_only() {
        let list = sample_skills();
        assert_eq!(suggested(&list, "Before you merge, use deep-rev"), vec!["deep-review"]);
        assert_eq!(suggested(&list, "deep-rev"), vec!["deep-review"]);
        assert_eq!(suggested(&list, "deep"), vec!["deep-review", "deep-research"]);
        assert_eq!(suggested(&list, "tech"), vec!["technical-workflow"]);
        assert_eq!(suggested(&list, "use stud"), vec!["study"]);
        assert_eq!(suggested(&list, "Use  prot"), vec!["prototype"]);
        assert_eq!(suggested(&list, "(use stud"), vec!["study"]);
        assert_eq!(suggested(&list, "use\nstud"), vec!["study"]);
    }

    #[test]
    fn plain_word_suggestions_stay_quiet_for_ordinary_and_disallowed_words() {
        let list = sample_skills();
        for draft in [
            "stud",
            "study",
            "prot",
            "prototype",
            "please stud",
            "reuse stud",
            "because prot",
            "use stu",
            "dee",
            "revi",
            "deep-review",
            "use deep-review",
            "use comp",
            "use leo:",
            "/deep-rev",
            "@deep-rev",
            "src/deep-rev",
            "hello world",
            "check the code",
            "deep-rev.",
        ] {
            assert!(suggested(&list, draft).is_empty(), "expected no suggestion for {draft:?}");
        }
        assert!(plain_word_candidate("stud", 4).is_some());
        assert!(plain_word_candidate("stu", 3).is_none());
        assert!(plain_word_candidate("/deep-rev", 9).is_none());
        assert!(plain_word_candidate("src/deep-rev", 12).is_none());
    }

    #[test]
    fn slash_typo_warns_only_for_close_unknown_commands() {
        let list = sample_skills();
        let typo = slash_typo(&list, "/deep-reveiw", 12);
        assert_eq!(typo, Some((0, 12, "deep-reveiw".into(), "deep-review")));
        let mid = slash_typo(&list, "run /comapct now", 12);
        assert_eq!(mid, Some((4, 12, "comapct".into(), "compact")));
        let inner = slash_typo(&list, "/deep-reveiw", 11);
        assert_eq!(inner, Some((0, 12, "deep-reveiw".into(), "deep-review")));
        assert_eq!(slash_typo(&list, "/deep-reveiw", 10), None);
        for draft in ["/deep-review", "/deep-rev", "/model", "/unknowncommand", "/ab", "/usr/bin", "deep-reveiw", "/deep-reveiw "] {
            assert_eq!(slash_typo(&list, draft, draft.chars().count()), None, "expected quiet for {draft:?}");
        }
        assert_eq!(slash_typo(&list, "/deep-reveiw", 3), None);
    }

    #[test]
    fn antigravity_lists_compaction_and_the_projects_own_skills() {
        let dir = crate::core::tests::TestDir::new();
        for (folder, name) in [(".gemini", "one"), (".agents", "two"), (".agent", "three")] {
            let skill = dir.0.join(folder).join("skills").join(name);
            fs::create_dir_all(&skill).unwrap();
            fs::write(skill.join("SKILL.md"), format!("---\nname: {name}\ndescription: d\n---\n")).unwrap();
        }
        let list = load(&dir.0, None, Provider::Agy, None);
        let named = |source: &str| list.iter().filter(|s| s.source == source).map(|s| s.name.as_str()).collect::<Vec<_>>();
        assert_eq!((named("built-in"), named("project")), (vec!["compact"], vec!["one", "two", "three"]));
    }

    #[test]
    fn empty_project_dir_does_not_read_cwd_skills() {
        if Path::new(".claude/skills/cwd-probe/SKILL.md").exists() {
            for provider in [Provider::Claude, Provider::Codex] {
                assert!(load(Path::new(""), None, provider, None).iter().all(|s| s.name != "cwd-probe"), "{provider:?} read the working folder");
            }
            return;
        }
        let dir = crate::core::tests::TestDir::new();
        for root in [".claude", ".codex"] {
            let skill = dir.0.join(root).join("skills/cwd-probe");
            fs::create_dir_all(&skill).unwrap();
            fs::write(skill.join("SKILL.md"), "---\nname: cwd-probe\n---\n").unwrap();
        }
        let name = "skills::tests::empty_project_dir_does_not_read_cwd_skills";
        let child = std::process::Command::new(std::env::current_exe().unwrap()).args(["--exact", name]).current_dir(&dir.0).output().unwrap();
        let out = String::from_utf8_lossy(&child.stdout);
        assert!(child.status.success() && out.contains("1 passed"), "{out}");
    }

    #[test]
    fn slash_typo_is_quiet_with_the_cursor_before_the_word() {
        let list = sample_skills();
        assert_eq!(slash_typo(&list, "/comapct", 0), None);
        assert_eq!(slash_typo(&list, "run /comapct", 4), None);
    }

    #[test]
    fn plain_word_suggestions_stay_quiet_inside_a_word() {
        let list = sample_skills();
        assert!(plain_word_suggestions(&list, "technically", 4, 4).is_none());
        assert!(plain_word_suggestions(&list, "deep-review", 6, 4).is_none());
        assert!(plain_word_candidate("technically", 4).is_none());
        assert!(plain_word_suggestions(&list, "tech now", 4, 4).is_some());
    }

    #[test]
    fn short_names_only_match_one_edit_away() {
        let list = vec![Skill { name: "tdd".into(), description: String::new(), source: "user" }];
        assert_eq!(slash_typo(&list, "look in /tmp", 12), None);
        assert_eq!(closest(&list, "tdb", true), Some("tdd"));
        assert_eq!(closest(&list, "TDD", true), Some("tdd"));
    }

    #[test]
    fn a_stale_local_list_is_loaded_again() {
        let dir = crate::core::tests::TestDir::new();
        let root = dir.0.to_string_lossy().into_owned();
        let old = Instant::now().checked_sub(FRESH * 2).unwrap();
        SLOTS.0.lock().unwrap().insert(format!("local\0claude\0{root}"), (Some(old), Arc::new(Vec::new()), false));
        let (tx, rx) = std::sync::mpsc::channel();
        known_status(&root, Provider::Claude, move || {
            let _ = tx.send(());
        });
        rx.recv_timeout(Duration::from_secs(5)).expect("the list was not loaded again");
        assert!(!known(&root, Provider::Claude, || {}).is_empty());
    }
}
