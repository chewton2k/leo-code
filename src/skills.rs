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
        e.1.clone()
    }
}

static SLOTS: Slots<Skill> = Slots::new();

pub fn known(project_dir: &str, provider: Provider, wake: impl FnOnce() + Send + 'static) -> Arc<Vec<Skill>> {
    let key = format!("{}\0{project_dir}", provider.name());
    if let Some(list) = SLOTS.peek(&key) {
        return list;
    }
    let local = format!("local\0{key}");
    if let Some(list) = SLOTS.peek(&local) {
        return list;
    }
    let dir = project_dir.to_owned();
    SLOTS.get(&local, move || {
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
];

fn built_in(name: &str, description: &str) -> Skill {
    Skill { name: name.into(), description: description.into(), source: "built-in" }
}

fn load(project: &Path, home: Option<&Path>, provider: Provider, codex: Option<Vec<Skill>>) -> Vec<Skill> {
    let mut out = Vec::new();
    match provider {
        Provider::Claude => {
            out.push(built_in("compact", "Summarize the conversation to free up context"));
            out.push(built_in("clear", "Start over with an empty conversation"));
            let c = project.join(".claude");
            skills_in(&c.join("skills"), "project", "", &mut out);
            commands_in(&c.join("commands"), "project", "", &mut out);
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
        Provider::Agy => {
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
                for d in [".codex", ".agents"] {
                    skills_in(&project.join(d).join("skills"), "project", "", &mut out);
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

/// Enabled plugins (user and project settings) with the directory of their installed copy.
fn plugins(project: &Path, home: &Path) -> Vec<(String, PathBuf)> {
    let json = |p: PathBuf| fs::read_to_string(p).ok().and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok());
    let mut enabled: BTreeMap<String, bool> = BTreeMap::new();
    for f in [home.join(".claude/settings.json"), project.join(".claude/settings.json"), project.join(".claude/settings.local.json")] {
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
             ("leo:goal", "leo"), ("leo:until", "leo"), ("leo:review", "leo"), ("leo:btw", "leo")]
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
            [("compact", "built-in"), ("statusline", "codex"), ("humanizer", "codex"), ("leo:goal", "leo"), ("leo:until", "leo"), ("leo:review", "leo"), ("leo:btw", "leo")]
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
}
