use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Provider {
    Claude,
    Codex,
    Agy,
    Copilot,
}

impl Provider {
    pub const ALL: [Provider; 4] = [Provider::Claude, Provider::Codex, Provider::Agy, Provider::Copilot];

    pub fn name(self) -> &'static str {
        match self {
            Provider::Claude => "claude",
            Provider::Codex => "codex",
            Provider::Agy => "agy",
            Provider::Copilot => "copilot",
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Provider::Claude => "Claude Code",
            Provider::Codex => "Codex",
            Provider::Agy => "Antigravity",
            Provider::Copilot => "GitHub Copilot",
        }
    }
    pub fn short_label(self) -> &'static str {
        match self {
            Provider::Claude => "Claude",
            Provider::Codex => "Codex",
            Provider::Agy => "AGY",
            Provider::Copilot => "Copilot",
        }
    }
    pub fn spoken(self) -> &'static str {
        match self {
            Provider::Claude => "Claude",
            Provider::Codex => "Codex",
            Provider::Agy => "Antigravity",
            Provider::Copilot => "GitHub Copilot",
        }
    }
    /// Effort levels each CLI accepts (`claude --effort`, Codex `reasoningEffort`, `agy --effort`).
    pub fn efforts(self) -> &'static [&'static str] {
        match self {
            Provider::Claude => &["low", "medium", "high", "xhigh", "max"],
            Provider::Codex => &["low", "medium", "high", "xhigh", "max", "ultra"],
            Provider::Copilot => &[],
            Provider::Agy => &["low", "medium", "high", "xhigh"],
        }
    }
}

/// Default Antigravity model aliases shown before `agy models` returns live entries.
pub const AGY_MODELS: &[(&str, &str)] = &[
    ("gemini-helium", "Gemini Helium"),
    ("gemini-4-hydrogen", "Gemini Hydrogen"),
];

/// Claude Code models by id, with the name people know them by.
pub const CLAUDE_MODELS: &[(&str, &str)] = &[
    ("claude-opus-5-6", "Opus 5.6"),
    ("claude-sonnet-5-6", "Sonnet 5.6"),
    ("claude-haiku-5-5", "Haiku 5.5"),
    ("claude-fable-5-2", "Fable 5.2"),
];

const EARLIER_CLAUDE_MODELS: &[(&str, &str)] = &[("claude-opus-5-5", "Opus 5.5"), ("claude-sonnet-5-5", "Sonnet 5.5")];

/// Display name for a model id: Claude from the table, Codex from its app-server's model list.
pub fn model_label(st: &State, id: &str) -> String {
    if id == AUTO {
        return "Auto".into();
    }
    let alias = match id {
        "opus" => "claude-opus-5-6",
        "sonnet" => "claude-sonnet-5-6",
        "haiku" => "claude-haiku-5-5",
        other => other,
    };
    CLAUDE_MODELS
        .iter()
        .chain(EARLIER_CLAUDE_MODELS)
        .find(|(m, _)| *m == alias)
        .map(|(_, label)| label.to_string())
        .or_else(|| st.codex_models.iter().find(|(m, _)| m == id).map(|(_, label)| label.clone()))
        .or_else(|| st.copilot.as_ref()?.models.iter().find(|(m, _)| m == id).map(|(_, label)| label.clone()))
        .or_else(|| st.agy_models.iter().find(|(m, _)| m == id).map(|(_, label)| label.clone()))
        .or_else(|| AGY_MODELS.iter().find(|(m, _)| *m == id).map(|(_, label)| label.to_string()))
        .unwrap_or_else(|| if id == "default" { "Default".into() } else { id.to_string() })
}

pub struct WallPlan {
    closed: bool,
    walled: bool,
    data: std::path::PathBuf,
    dir: String,
    project: Option<std::path::PathBuf>,
    others: Vec<std::path::PathBuf>,
}

impl WallPlan {
    pub fn find(self) -> Vec<std::path::PathBuf> {
        if !self.closed {
            return vec![];
        }
        let real = |path: std::path::PathBuf| path.canonicalize().unwrap_or(path);
        let data = self.data.as_path();
        let own = real(self.dir.clone().into());
        let user = std::env::var_os("HOME").map(std::path::PathBuf::from);
        if !self.walled {
            let copied = self.project.as_ref().map(|p| crate::git::copied_files(&p.to_string_lossy(), &self.dir)).unwrap_or_default();
            return private_paths(data, &own, copied);
        }
        let mut keep = vec![own.clone()];
        if let Some(project) = self.project {
            keep.push(real(project));
            keep.extend(git_common_dir(&own).map(real));
        }
        let projects: Vec<_> = self.others.into_iter().map(real).collect();
        let homes: Vec<_> = ["captains", CHATS].iter().filter_map(|kind| std::fs::read_dir(data.with_extension(kind)).ok()).flatten().flatten().map(|e| real(e.path())).collect();
        let history = user.iter().flat_map(|home| {
            [".codex/sessions", ".codex/archived_sessions", ".codex/history.jsonl", ".claude/history.jsonl", ".gemini", ".copilot/session-state"].map(|name| home.join(name))
        });
        let transcripts = user.iter().flat_map(|home| {
            let others: Vec<String> = projects.iter().chain(&homes).filter(|p| !keep.contains(p)).map(|p| transcript_slug(p)).collect();
            let mine: Vec<String> = keep.iter().map(|p| transcript_slug(p)).collect();
            std::fs::read_dir(home.join(".claude/projects")).into_iter().flatten().flatten().filter(move |entry| {
                let name = entry.file_name().to_string_lossy().into_owned();
                let of = |slugs: &[String]| slugs.iter().any(|s| name == *s || name.strip_prefix(s.as_str()).is_some_and(|rest| rest.starts_with('-')));
                of(&others) && !mine.contains(&name)
            }).map(|entry| entry.path())
        });
        let mut walls = vec![];
        for wall in projects.iter().chain(&homes).cloned().chain([data.to_path_buf(), data.with_extension(CHATS)]).chain(history).chain(transcripts).map(real) {
            carve(wall, &keep, &mut walls);
        }
        walls.sort();
        walls.dedup();
        walls
    }
}

impl State {
    pub fn efforts(&self, provider: Provider, model: &str) -> Vec<String> {
        self.offer(provider, model).efforts.into_iter().map(|e| e.id).collect()
    }

    pub fn fit_effort(&self, provider: Provider, model: &str, effort: &str) -> String {
        let unread = provider == Provider::Copilot && self.copilot.is_none();
        let offer = self.offer(provider, model);
        let has = |id: &str| offer.efforts.iter().any(|e| e.id == id);
        if unread || has(effort) {
            return effort.into();
        }
        if provider == Provider::Copilot || !has("high") && has(&offer.default) {
            return offer.default;
        }
        if has("high") { "high".into() } else { offer.efforts.last().map(|e| e.id.clone()).unwrap_or_default() }
    }
}

pub const COMPACTED: &str = "Context compacted";

pub fn compacted_notice(text: &str) -> bool {
    text.starts_with(COMPACTED) || text == "Compacted the earlier conversation" || text.starts_with("Compacted ") && text.ends_with(" tokens")
}

pub fn short_tokens(n: u64) -> String {
    match n {
        0..1000 => n.to_string(),
        1000..999_500 => format!("{}K", (n + 500) / 1000),
        _ => format!("{:.1}M", n as f64 / 1e6),
    }
}

pub fn effort_label(effort: &str) -> String {
    match effort {
        "xhigh" => "Extra High".into(),
        e => {
            let mut rest = e.chars();
            rest.next().into_iter().flat_map(char::to_uppercase).collect::<String>() + rest.as_str()
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Status {
    Idle,
    Running,
    WaitingApproval,
    /// Asked to stop; the provider has not confirmed yet.
    Stopping,
    Failed,
    Cancelled,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Kind {
    User,
    Assistant,
    Tool,
    /// `request` is the provider's id for the pending question; `answer` is set once answered.
    Approval {
        request: String,
        answer: Option<bool>,
    },
    Notice,
    /// Model reasoning, display only: never sent back to a provider.
    Thinking,
    Child {
        thread: String,
    },
    Review {
        by: Provider,
        state: Reviewed,
    },
    Opinion {
        by: Provider,
        state: Reviewed,
    },
    Check {
        state: Checked,
        ms: u64,
        then: Option<Provider>,
        #[serde(default)]
        tries: Tries,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Hash, Serialize, Deserialize)]
pub enum Checked {
    Running,
    Passed,
    Failed,
    Stopped,
    Skipped,
}

#[derive(Clone, Debug, Default, PartialEq, Hash, Serialize, Deserialize)]
#[serde(default)]
pub struct Tries {
    pub sent: u32,
    pub tree: String,
    pub stopped: String,
    pub answered: bool,
    pub asked: bool,
    pub look: Option<Look>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub before: Option<Box<Before>>,
}

#[derive(Clone, Debug, Default, PartialEq, Hash, Serialize, Deserialize)]
#[serde(default)]
pub struct Before {
    pub then: Option<Provider>,
    pub look: Option<Look>,
    pub review: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Look {
    Again,
    Review,
    Fixes,
}

impl Look {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Look::Again => "Run again",
            Look::Review => "Review again",
            Look::Fixes => "Check the fixes",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Hash, Serialize, Deserialize)]
pub enum Reviewed {
    Running,
    Found(usize),
    Failed,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Item {
    pub id: String,
    pub kind: Kind,
    pub text: String,
    #[serde(default)]
    pub detail: String,
    #[serde(default)]
    pub done: bool,
    /// Image paths the user attached to this message.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attachments: Vec<String>,
    #[serde(skip)]
    pub(crate) approval_generation: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) promoted_turn: Option<u64>,
    /// Git tree of the thread's folder before this user message's turn, for undo.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub snapshot: Option<String>,
    /// A short diff for an edit tool row, drawn instead of its raw input.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub diff: String,
    /// Which model Auto sent this message to.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dispatch: Option<Dispatch>,
    #[serde(skip)]
    pub(crate) running: Option<Running>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pictures: Vec<Picture>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub peer: Option<Peer>,
}

#[derive(Clone, Debug, PartialEq, Hash, Serialize, Deserialize)]
pub struct Peer {
    pub thread: String,
    pub art: String,
    pub who: String,
    pub what: PeerNote,
}

#[derive(Clone, Debug, PartialEq, Hash, Serialize, Deserialize)]
pub enum PeerNote {
    Changed { files: Vec<String>, folder: PeerFolder, live: bool },
    Said(String),
    Told(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Hash, Serialize, Deserialize)]
pub enum PeerFolder {
    Shared,
    TheirCopy,
    OwnCopy,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Picture {
    pub path: String,
    #[serde(default)]
    pub time: u64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Running {
    pub since: std::time::Instant,
    pub output: bool,
}

impl Running {
    pub(crate) fn now() -> Option<Self> {
        Some(Running { since: std::time::Instant::now(), output: false })
    }
}

pub(crate) const SLOW_COMMAND: u64 = 2;

/// The model id that means "Leo picks": new threads and the picker take it in place of a real one.
pub const AUTO: &str = "auto";

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Dispatch {
    pub provider: Provider,
    pub model: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub why: String,
}

/// When Auto leaves a provider that is running out.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub enum AutoMove {
    #[default]
    Early,
    AtLimit,
    Ask,
}

/// Title of an `Approval` item that is an agent's question; its `detail` is the questions as JSON until answered.
pub const QUESTION: &str = "Question";

/// One question an agent asks the person, with its choices as (label, description).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Question {
    /// Codex keys its answers by this; Claude's questions are numbered.
    pub id: String,
    pub question: String,
    pub options: Vec<(String, String)>,
    pub multi: bool,
}

impl Question {
    /// Both providers send `{question, options: [{label, description}]}`; Claude adds `multiSelect`.
    pub fn from_json(id: String, q: &Value) -> Option<Question> {
        let options = q["options"].as_array().into_iter().flatten();
        let options = options.filter_map(|o| Some((o["label"].as_str()?.to_string(), o["description"].as_str().unwrap_or_default().to_string())));
        Some(Question { id, question: q["question"].as_str()?.to_string(), options: options.collect(), multi: q["multiSelect"] == true })
    }

    /// One "- question: answers" line per answered question.
    pub fn summary(asked: &[Question], answers: &[Vec<String>]) -> String {
        let lines = asked.iter().zip(answers).filter(|(_, a)| !a.is_empty());
        lines.map(|(q, a)| format!("- {}{} {}", q.question, if q.question.ends_with('?') { "" } else { ":" }, a.join(", "))).collect::<Vec<_>>().join("\n")
    }
}

impl Item {
    /// The open questions of a question card.
    pub fn questions(&self) -> Option<Vec<Question>> {
        (self.text == QUESTION).then(|| serde_json::from_str(&self.detail).ok()).flatten()
    }

    pub(crate) fn role(&self) -> &'static str {
        match self.kind {
            Kind::User => "user",
            Kind::Assistant => "assistant",
            Kind::Tool => "tool",
            Kind::Approval { .. } => "approval",
            Kind::Thinking => "thinking",
            Kind::Notice => "notice",
            Kind::Child { .. } => "child",
            Kind::Review { .. } => "review",
            Kind::Check { .. } => "check",
            Kind::Opinion { .. } => "opinion",
        }
    }

    pub(crate) fn failed(&self, provider: Provider) -> bool {
        self.done
            && match provider {
                _ if self.detail.starts_with("[tool failed]\n") => true,
                Provider::Claude | Provider::Agy | Provider::Copilot => false,
                Provider::Codex => self.text.starts_with("$ ") && self
                    .detail
                    .lines()
                    .next_back()
                    .and_then(|line| line.strip_prefix("exit "))
                    .and_then(|code| code.parse::<i64>().ok())
                    .is_some_and(|code| code != 0),
            }
    }

    pub(crate) fn context_text(&self) -> impl Iterator<Item = char> + '_ {
        let detail = (self.kind == Kind::Tool && !self.detail.is_empty()).then_some(self.detail.as_str());
        self.text.chars().chain(detail.into_iter().flat_map(|s| std::iter::once('\n').chain(s.chars())))
    }

    pub fn new(kind: Kind, text: impl Into<String>) -> Self {
        Item {
            id: uuid::Uuid::new_v4().to_string(),
            kind,
            text: text.into(),
            detail: String::new(),
            done: true,
            attachments: vec![],
            approval_generation: None,
            promoted_turn: None,
            snapshot: None,
            diff: String::new(),
            dispatch: None,
            running: None,
            pictures: vec![],
            peer: None,
        }
    }

    pub(crate) fn is_command(&self) -> bool {
        self.kind == Kind::Tool && matches!(self.text.split(' ').next(), Some("$" | "Bash"))
    }

    pub(crate) fn slow_secs(&self) -> Option<u64> {
        let running = self.running.filter(|_| !self.done && self.is_command())?;
        Some(running.since.elapsed().as_secs()).filter(|secs| *secs >= SLOW_COMMAND)
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Project {
    pub id: String,
    pub name: String,
    pub path: String,
    /// Hidden from the main list with its threads; nothing on disk changes.
    #[serde(default)]
    pub archived: bool,
    /// Shell command run once in each new worktree. Set in leo, never read from the repository.
    #[serde(default)]
    pub setup: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub cleanup: String,
    #[serde(default)]
    pub scripts: Vec<String>,
    #[serde(default)]
    pub checks: Checks,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub muted: bool,
    #[serde(default, skip_serializing_if = "Overrides::is_empty")]
    pub overrides: Overrides,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub holds_repos: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub closed_with_main: bool,
    #[serde(default, skip_serializing_if = "Icon::is_automatic")]
    pub icon: Icon,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stack: Option<u8>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Folder {
    pub id: String,
    pub project: String,
    pub name: String,
    pub closed: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Later {
    pub id: String,
    pub text: String,
    pub images: Vec<String>,
    pub at: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reset_of: Option<Provider>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Snooze {
    pub until: i64,
    pub failed: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Icon {
    pub letters: String,
    pub tint: Option<u8>,
    pub picture: u64,
}

impl Icon {
    pub fn is_automatic(&self) -> bool {
        *self == Self::default()
    }

    pub fn is_tile(&self) -> bool {
        self.picture == 0 && !self.is_automatic()
    }
}

pub const ICON_TINTS: u8 = 5;
pub const STACKS: usize = 21;

pub fn project_letters(name: &str) -> String {
    let mut words: Vec<String> = vec![];
    for part in name.split(|c: char| c.is_whitespace() || "-_.".contains(c)) {
        let mut word = String::new();
        for c in part.chars().filter(|c| c.is_alphanumeric()) {
            if c.is_uppercase() && word.ends_with(char::is_lowercase) {
                words.push(std::mem::take(&mut word));
            }
            word.push(c);
        }
        words.push(word);
    }
    words.retain(|word| !word.is_empty());
    let letters: String = match &words[..] {
        [] => return "?".into(),
        [word] => word.chars().take(2).collect(),
        [first, second, ..] => first.chars().take(1).chain(second.chars().take(1)).collect(),
    };
    letters.to_uppercase().chars().take(2).collect()
}

pub fn project_tint(id: &str) -> u8 {
    (id.bytes().fold(0u32, |hash, byte| hash.wrapping_mul(31).wrapping_add(u32::from(byte))) % u32::from(ICON_TINTS)) as u8
}

pub const COMBINED: &str = "project-groups";
pub const CHATS: &str = "chats";
pub const NO_PROJECT: &str = "No project";

impl Project {
    pub fn none() -> Self {
        Self { name: NO_PROJECT.into(), ..Self::default() }
    }

    pub fn combined(&self) -> bool {
        self.holds_repos && std::path::Path::new(&self.path).parent().and_then(|dir| dir.extension()).is_some_and(|kind| kind == COMBINED)
    }

    pub fn tile(&self) -> (String, u8) {
        let letters = if self.icon.letters.is_empty() { project_letters(&self.name) } else { self.icon.letters.clone() };
        (letters, self.icon.tint.filter(|tint| *tint < ICON_TINTS).unwrap_or_else(|| project_tint(&self.id)))
    }

    pub fn blocks(&self) -> Option<usize> {
        (self.holds_repos && self.icon.is_automatic()).then(|| self.stack.map_or(0, usize::from) % STACKS)
    }

    pub fn leave(&mut self, main: &Project) {
        self.parent = None;
        self.overrides = self.overrides.or(&main.overrides);
        if std::mem::take(&mut self.closed_with_main) {
            self.archived = false;
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ReviewBy {
    Off,
    #[default]
    Auto,
    Claude,
    Codex,
    Agy,
    Copilot,
}

impl ReviewBy {
    pub const ALL: [ReviewBy; 6] = [ReviewBy::Off, ReviewBy::Auto, ReviewBy::Claude, ReviewBy::Codex, ReviewBy::Agy, ReviewBy::Copilot];

    pub fn label(self) -> &'static str {
        match self {
            ReviewBy::Off => "Off",
            ReviewBy::Auto => "Auto",
            ReviewBy::Claude => "Claude",
            ReviewBy::Codex => "Codex",
            ReviewBy::Agy => "Antigravity",
            ReviewBy::Copilot => "Copilot",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(from = "SavedChecks")]
pub struct Checks {
    pub on: bool,
    pub command: String,
    pub review: ReviewBy,
    pub fix: bool,
}

impl Default for Checks {
    fn default() -> Self {
        Self { on: true, command: String::new(), review: ReviewBy::Auto, fix: true }
    }
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct SavedChecks {
    on: Option<bool>,
    command: String,
    review: Option<ReviewBy>,
    fix: Option<bool>,
}

impl From<SavedChecks> for Checks {
    fn from(saved: SavedChecks) -> Self {
        let review = saved.review.filter(|&by| saved.on.is_some() || by != ReviewBy::Off).unwrap_or_default();
        Self { on: saved.on.unwrap_or(true), command: saved.command, review, fix: saved.fix.unwrap_or(true) }
    }
}

pub const BRANCH_PREFIX: &str = "leo/";

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Overrides {
    pub model: Option<(Provider, String, String)>,
    pub autonomous: Option<bool>,
    pub worktree: Option<bool>,
    #[serde(deserialize_with = "kept_branch_prefix")]
    pub branch_prefix: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub write_rules: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fresh: Option<bool>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub rules: Vec<crate::gate::Rule>,
}

fn kept_branch_prefix<'de, D: serde::Deserializer<'de>>(source: D) -> Result<Option<String>, D::Error> {
    Ok(Option::<String>::deserialize(source)?.and_then(|raw| branch_prefix(&raw).ok().flatten()))
}

impl Overrides {
    pub fn count(&self) -> usize {
        [self.model.is_some(), self.autonomous.is_some(), self.worktree.is_some(), self.branch_prefix.is_some(), self.write_rules.is_some(), self.fresh.is_some(), !self.rules.is_empty()]
            .into_iter()
            .filter(|set| *set)
            .count()
    }

    pub fn is_empty(&self) -> bool {
        self.count() == 0
    }

    fn or(&self, main: &Overrides) -> Overrides {
        Overrides {
            model: self.model.clone().or_else(|| main.model.clone()),
            autonomous: self.autonomous.or(main.autonomous),
            worktree: self.worktree.or(main.worktree),
            branch_prefix: self.branch_prefix.clone().or_else(|| main.branch_prefix.clone()),
            write_rules: self.write_rules.clone().or_else(|| main.write_rules.clone()),
            fresh: self.fresh.or(main.fresh),
            rules: nearest([&self.rules, &main.rules]),
        }
    }
}

fn nearest<'a>(lists: impl IntoIterator<Item = &'a Vec<crate::gate::Rule>>) -> Vec<crate::gate::Rule> {
    let mut kept: Vec<crate::gate::Rule> = vec![];
    for rule in lists.into_iter().flatten() {
        if crate::gate::said(&kept, &rule.deed).is_none() {
            kept.push(rule.clone());
        }
    }
    kept
}

pub fn branch_prefix(raw: &str) -> Result<Option<String>, &'static str> {
    if raw.is_empty() {
        return Ok(None);
    }
    if raw.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err("A branch name cannot contain spaces");
    }
    if raw.contains(['~', '^', ':', '?', '*', '[', '\\']) || raw.contains("..") || raw.contains("@{") {
        return Err("Branch names cannot contain ~ ^ : ? * [ \\ .. or @{");
    }
    let body = raw.strip_suffix('/').unwrap_or(raw);
    if raw.starts_with(['/', '-'])
        || body.split('/').any(|part| part.is_empty() || part.starts_with('.') || part.ends_with(".lock"))
    {
        return Err("Each part needs a name that does not start with . or end in .lock, and the prefix cannot start with / or -");
    }
    Ok(Some(format!("{body}/")).filter(|prefix| prefix != BRANCH_PREFIX))
}

const SESSIONS_KEPT: usize = 50;

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Usage {
    /// Input tokens excluding cache reads.
    pub input: u64,
    #[serde(default)]
    pub claude_cache_writes: u64,
    pub cached: u64,
    pub output: u64,
    pub turns: u64,
    /// Codex's running totals (input, cached, output) as last reported for its current session.
    #[serde(default)]
    pub seen: [u64; 3],
}

impl Usage {
    pub fn tokens(&self) -> u64 {
        self.input.saturating_add(self.cached).saturating_add(self.output)
    }

    /// Fold in a cumulative Codex report: only the growth since the last one is added, so a replaced
    /// session (totals start over) or a Claude stretch on the same thread is neither lost nor counted twice.
    pub fn add_cumulative(&mut self, now: [u64; 3]) {
        let grew = now.iter().zip(self.seen).all(|(n, s)| *n >= s);
        let add = |n: u64, s: u64| if grew { n - s } else { n };
        self.input = self.input.saturating_add(add(now[0], self.seen[0]));
        self.cached = self.cached.saturating_add(add(now[1], self.seen[1]));
        self.output = self.output.saturating_add(add(now[2], self.seen[2]));
        self.seen = now;
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Collapse {
    pub from: usize,
    pub to: usize,
    pub summary: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct AgentContext {
    /// First transcript index after a provider reset. Agent rebuilds retain the same logical view.
    pub start: usize,
    pub collapses: Vec<Collapse>,
    #[serde(skip)]
    pub rebuilding: usize,
    #[serde(skip)]
    pub compacted_from: u64,
    #[serde(skip)]
    pub warned: bool,
    #[serde(skip)]
    pub pending_commands: std::collections::HashMap<String, ShellCommand>,
    #[serde(skip)]
    pub allowed_commands: std::collections::HashSet<ShellCommand>,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct ShellCommand {
    pub provider: Provider,
    pub command: String,
    pub cwd: String,
    pub outside_sandbox: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum StepStatus {
    #[default]
    Pending,
    Active,
    Done,
}

/// One step of the plan an agent keeps with its own todo tool (Claude) or plan updates (Codex).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Step {
    pub text: String,
    pub status: StepStatus,
}

/// A measured goal the person set with `/leo:goal`: leo runs `cmd` after each turn and iterates.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Goal {
    pub cmd: String,
    /// Higher is better when true.
    pub max: bool,
    pub target: Option<f64>,
    pub objective: String,
    #[serde(default)]
    pub history: Vec<f64>,
    /// Metric runs that failed in a row.
    #[serde(default)]
    pub fails: u8,
}

/// Keep working until `at` (unix seconds) on `mission`, set with `/leo:until`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Until {
    pub at: i64,
    pub started: i64,
    pub mission: String,
    /// Follow-up turns in a row that changed no file and no plan step.
    #[serde(default)]
    pub idle: u8,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Harness {
    #[serde(default)]
    pub runs: Vec<ScheduledRun>,
    #[serde(default)]
    pub plan: Vec<Step>,
    #[serde(default)]
    pub goal: Option<Goal>,
    #[serde(default)]
    pub until: Option<Until>,
    /// The task a lead delegated to this worker.
    #[serde(default)]
    pub task: String,
    /// The worker's `confidence: N` trail from its last turn, and whether it jumped without a check.
    #[serde(default)]
    pub confidence: Vec<u32>,
    #[serde(default)]
    pub spiked: bool,
    #[serde(default)]
    pub failed_check: bool,
    /// The provider began the current turn on its own, so no request of the person's opens it.
    #[serde(default)]
    pub self_started: bool,
    /// The current turn edited a file through a provider's edit tool.
    #[serde(skip)]
    pub edited: bool,
    /// Automatic follow-up turns since the person last wrote.
    #[serde(skip)]
    pub pokes: u32,
    /// A goal metric is running; the next turn waits for it.
    #[serde(skip)]
    pub measuring: bool,
    #[serde(skip)]
    pub checking: Option<Checks>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub awaiting: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub jobs: Vec<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub unheard: bool,
    #[serde(default, skip_serializing_if = "PullWatch::is_off")]
    pub pull: PullWatch,
    /// The issue or pull request this thread's worktree is made for.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<BranchFrom>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub changed: Option<TurnChanged>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub routed: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hinted: Option<String>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct TurnChanged {
    pub turn: u64,
    pub files: usize,
    pub added: usize,
    pub removed: usize,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BranchFrom {
    /// The pull request's own branch, or the name after the project's prefix for an issue.
    pub name: String,
    pub pull: Option<u64>,
    pub fork: bool,
    pub url: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub ticket: String,
}

/// A fix leo asked for: the turn it began with.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Fixing {
    pub turn: u64,
    /// The pull request's commit when it began, until leo has committed what the agent changed.
    pub from: Option<String>,
    /// Merge when ready was on, and was switched off until leo knows whether the fix changes anything.
    pub merge: bool,
    pub checks: bool,
    pub comments: Vec<u64>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Made {
    pub commit: String,
    pub checks: bool,
    pub comments: Vec<u64>,
    pub files: usize,
}

impl Made {
    pub fn fixes(&self) -> usize {
        (usize::from(self.checks) + self.comments.len()).max(1)
    }
}

/// What the person asked leo to do about pull request `number` of this thread.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PullWatch {
    pub number: u64,
    pub fix: bool,
    /// The commit and comments the last fix was about, so none is sent twice.
    pub tried_head: String,
    pub tried_comments: Vec<u64>,
    pub merge: bool,
    /// The commit and base branch the person saw when they turned `merge` on.
    pub merge_head: String,
    pub merge_base: String,
    pub by_agent: bool,
    pub fixing: Option<Fixing>,
    /// The pull request's commit leo last committed a fix on; automatic fixing waits there until it is pushed.
    pub committed: String,
    pub fixed_turns: Vec<u64>,
    pub made: Option<Made>,
}

impl PullWatch {
    fn is_off(&self) -> bool {
        *self == Self::default()
    }

    /// The watch for `number`; a different pull request starts with everything off.
    pub fn of(&self, number: u64) -> Self {
        if self.number == number { self.clone() } else { Self { number, fixing: self.fixing.clone(), ..Self::default() } }
    }

    pub fn set_fix(&mut self, fix: bool) {
        (self.fix, self.tried_head, self.tried_comments) = (fix, String::new(), vec![]);
        if self.made.is_none() {
            self.committed.clear();
        }
    }
}

impl Harness {
    /// (done, total) plan steps; `None` without a plan.
    pub fn progress(&self) -> Option<(usize, usize)> {
        (!self.plan.is_empty()).then(|| (self.plan.iter().filter(|s| s.status == StepStatus::Done).count(), self.plan.len()))
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Captain {
    pub name: String,
    pub sprite: String,
    pub role: String,
    pub job: String,
    pub skills: Vec<String>,
    pub notes: Vec<String>,
    pub crew_limit: u8,
    pub push: bool,
    pub switch: bool,
    pub resume: bool,
    pub chief: bool,
    pub home: Option<String>,
}

/// The session a thread left for another provider, kept until the next message in case it comes back.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Left {
    pub provider: Provider,
    pub turn: u64,
    pub session: Option<String>,
    pub handoff: Option<String>,
    pub context: AgentContext,
    pub context_tokens: u64,
    pub context_window: u64,
    pub notice: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Thread {
    #[serde(default)]
    pub served_models: Vec<String>,
    #[serde(default)]
    pub copilot_account: Option<String>,
    #[serde(skip)]
    pub interactive_turn: Option<u64>,
    pub id: String,
    /// Short animal name, e.g. "octopus", unique among the project's threads.
    #[serde(default)]
    pub name: String,
    pub project: String,
    pub parent: Option<String>,
    pub title: String,
    pub provider: Provider,
    pub model: String,
    #[serde(default)]
    pub effort: Option<String>,
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub options: crate::options::Picks,
    /// The person chose Auto: `provider` and `model` are what it is using now.
    #[serde(default)]
    pub auto: bool,
    /// Working directory override (an isolated worker's git worktree); the project path when unset.
    #[serde(default)]
    pub cwd: Option<String>,
    #[serde(default)]
    pub worktree_pending: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worktree_base: Option<String>,
    /// Delegation tier this worker was started at, if any.
    #[serde(default)]
    pub tier: Option<String>,
    pub status: Status,
    /// Claude session id or Codex thread id, used to resume.
    pub session: Option<String>,
    /// The terminal chat this thread was imported from. While `session` still names it, the next
    /// turn forks it so the original transcript is never written to.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub imported: Option<String>,
    #[serde(default)]
    pub depth: u8,
    #[serde(default)]
    pub final_text: Option<String>,
    #[serde(default)]
    pub last_turn_stopped: bool,
    #[serde(skip)]
    pub read_turn: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub read_to: Option<String>,
    #[serde(default)]
    pub turn_ms: u64,
    #[serde(default)]
    pub usage: Usage,
    /// Bumped when a message starts a turn.
    #[serde(default)]
    pub turn: u64,
    #[serde(default)]
    pub archived: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub settled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub snooze: Option<Snooze>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub folder: Option<String>,
    #[serde(default)]
    pub asked_at: i64,
    #[serde(default)]
    pub kept: bool,
    #[serde(default)]
    pub settled_pull: u64,
    #[serde(default)]
    pub merged: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub pinned: bool,
    #[serde(default)]
    pub place: u32,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub muted: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub unread: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub later: Vec<Later>,
    /// Messages typed while the thread was busy, sent in order when the turn ends.
    #[serde(default)]
    pub queue: Vec<String>,
    /// Image paths per queued message, parallel to `queue` (shorter means no images).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub queue_images: Vec<Vec<String>>,
    /// Unix seconds of the last turn end, to tell whether the provider's prompt cache went cold.
    #[serde(default)]
    pub last_active: i64,
    /// Prompt size of the latest model call (input + cache read + cache write).
    #[serde(default)]
    pub context_tokens: u64,
    /// The model's context window as the provider last reported it; 0 until known.
    #[serde(default)]
    pub context_window: u64,
    #[serde(default)]
    pub context: AgentContext,
    /// Files this thread edited, project-relative where possible; Bash writes are not seen.
    #[serde(default)]
    pub touched_paths: Vec<String>,
    /// File paths and their before/after Git trees for the Changes panel.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub change_trees: std::collections::BTreeMap<String, (String, String)>,
    /// Read-only worker: no edits, shell limited to readers.
    #[serde(default)]
    pub scout: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub connectors: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub walled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub captain: Option<Captain>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub ask_push: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approvals: Option<bool>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sessions: Vec<(String, i64)>,
    /// Why this worker moved to another provider, shown on its card.
    #[serde(default)]
    pub routed_note: Option<String>,
    /// Providers already attempted on the current auto-switch chain to prevent ping-pong loops.
    #[serde(skip)]
    pub tried_providers: Vec<Provider>,
    #[serde(skip)]
    pub overload: Overload,
    /// Unix seconds at which a usage-limit failure is sent again (`resume_text`); cleared by any new turn.
    #[serde(default)]
    pub resume_at: Option<i64>,
    #[serde(default)]
    pub resume_text: Option<String>,
    /// Local summary of the earlier conversation, prefixed to the next prompt after a provider or session change.
    #[serde(default)]
    pub handoff: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub left: Option<Left>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inherited: Option<String>,
    #[serde(default)]
    pub recall: Option<String>,
    #[serde(skip)]
    pub project_note: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rebrief: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pair: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub side_of: Option<String>,
    /// leo's own loop state: the agent's plan, a measured goal, a deadline and worker checks.
    #[serde(default)]
    pub harness: Harness,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub helpers: Vec<Helper>,
    /// Bumped before edits so the UI can reuse its cached transcript between changes.
    #[serde(skip)]
    pub rev: u64,
    #[serde(skip)]
    pub items: Vec<Item>,
    /// Whether `items` holds the transcript; idle threads drop it to free memory and reload on demand.
    #[serde(skip)]
    pub loaded: bool,
    #[serde(skip)]
    pub touched: Option<std::time::Instant>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Overload {
    pub backup: Option<(String, String)>,
    pub waiting: Option<OverloadWait>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum OverloadWait {
    Model,
    Both,
}

const HELPERS_KEPT: usize = 200;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum HelperStatus {
    #[default]
    Running,
    Done,
    Failed,
    Stopped,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Helper {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub parent: Option<String>,
    #[serde(default)]
    pub model: String,
    #[serde(default)]
    pub status: HelperStatus,
    #[serde(default)]
    pub tokens: u64,
    #[serde(default)]
    pub millis: u64,
    #[serde(default)]
    pub report: String,
}

impl Thread {
    pub fn on_borrowed_session(&self) -> bool {
        self.session.is_some() && self.session == self.imported
    }

    /// Returns whether an agent just ended, which is when it is worth saving.
    pub fn see_helper(&mut self, mut seen: Helper, mut status: Option<HelperStatus>) -> bool {
        use HelperStatus::{Running, Stopped};
        seen.name = seen.name.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or_default().chars().take(120).collect();
        seen.report = seen.report.chars().take(600).collect();
        let id = seen.id.clone();
        let parent_ended = seen.parent.as_ref().and_then(|p| self.helpers.iter().find(|h| h.id == *p)).map(|h| h.status).filter(|s| *s != Running);
        // A workflow that ended still lists the agents it never finished.
        if status == Some(Running) && parent_ended.is_some() {
            status = parent_ended;
        }
        let ended;
        if let Some(helper) = self.helpers.iter_mut().find(|h| h.id == id) {
            if !seen.name.is_empty() {
                helper.name = seen.name;
            }
            if !seen.model.is_empty() {
                helper.model = seen.model;
            }
            if !seen.report.is_empty() {
                helper.report = seen.report;
            }
            helper.tokens = helper.tokens.max(seen.tokens);
            helper.millis = helper.millis.max(seen.millis);
            // Closing an agent that already finished keeps how it finished.
            let next = match status {
                Some(Stopped) if helper.status != Running => helper.status,
                other => other.unwrap_or(helper.status),
            };
            ended = helper.status == Running && next != Running;
            helper.status = next;
        } else if !seen.name.is_empty() {
            if self.helpers.len() >= HELPERS_KEPT {
                let done = self.helpers.iter().find(|h| h.parent.is_none() && h.status != Running && Some(&h.id) != seen.parent.as_ref());
                let Some(old) = done.map(|h| h.id.clone()) else { return false };
                self.helpers.retain(|h| h.id != old && h.parent.as_ref() != Some(&old));
            }
            seen.status = status.unwrap_or_default();
            ended = seen.status != Running;
            self.helpers.push(seen);
        } else {
            return false;
        }
        if let Some(end) = status.filter(|s| *s != Running) {
            for child in self.helpers.iter_mut().filter(|h| h.parent.as_deref() == Some(id.as_str()) && h.status == Running) {
                child.status = end;
            }
        }
        ended
    }

    pub fn has_running_helpers(&self) -> bool {
        self.helpers.iter().any(|h| h.status == HelperStatus::Running)
    }

    pub fn stop_helpers(&mut self) {
        self.end_helpers(HelperStatus::Stopped);
    }

    pub fn end_helpers(&mut self, how: HelperStatus) {
        for helper in self.helpers.iter_mut().filter(|h| h.status == HelperStatus::Running) {
            helper.status = how;
        }
    }

    pub(crate) fn effective_context_window(&self) -> u64 {
        if self.context_window > 0 { self.context_window } else { context_window(self.provider, &self.model) }
    }

    pub(crate) fn context_percent(&self) -> u64 {
        (u128::from(self.context_tokens) * 100).checked_div(u128::from(self.effective_context_window())).unwrap_or_default().min(u128::from(u64::MAX)) as u64
    }

    pub(crate) fn reset_context(&mut self) {
        self.left = None;
        self.context.start = self.items.len();
        self.context.collapses.clear();
        self.context.rebuilding = 0;
        self.context_tokens = 0;
    }

    pub(crate) fn compacted(&mut self, before: Option<u64>, after: Option<u64>) {
        let before = before.unwrap_or(self.context_tokens);
        self.reset_context();
        self.items.push(Item::new(Kind::Notice, COMPACTED));
        self.context.compacted_from = before;
        if let Some(after) = after {
            self.measure_context(after);
        }
    }

    pub(crate) fn measure_context(&mut self, tokens: u64) {
        self.context_tokens = tokens;
        if tokens == 0 {
            return;
        }
        let before = std::mem::take(&mut self.context.compacted_from);
        if before > tokens
            && let Some(row) = self.items.iter_mut().rev().find(|i| i.kind == Kind::Notice && i.text == COMPACTED)
        {
            row.text = format!("{COMPACTED} {} → {} tokens", short_tokens(before), short_tokens(tokens));
        }
    }

    /// Queue a message with its images, keeping `queue_images` aligned with `queue`.
    pub fn queue_insert(&mut self, at: usize, text: String, images: Vec<String>) {
        (self.settled, self.kept) = (false, false);
        self.queue_images.resize(self.queue.len(), vec![]);
        self.queue.insert(at, text);
        self.queue_images.insert(at, images);
    }
    pub fn queued_is(&self, at: usize, text: &str, images: &[String]) -> bool {
        self.queue.get(at).is_some_and(|q| q == text) && self.queue_images.get(at).map_or(&[][..], Vec::as_slice) == images
    }
    /// Remove a queued message and its images.
    pub fn queue_take(&mut self, at: usize) -> (String, Vec<String>) {
        let images = if at < self.queue_images.len() { self.queue_images.remove(at) } else { vec![] };
        (self.queue.remove(at), images)
    }
    pub fn last_own_item(&self) -> Option<&Item> {
        self.items.iter().rev().find(|i| i.peer.is_none())
    }
    pub fn item_mut(&mut self, id: &str) -> Option<&mut Item> {
        self.items.iter_mut().rev().find(|i| i.id == id)
    }
    /// Whether leo is fixing a pull request here, from text strangers wrote.
    pub fn fixing(&self) -> bool {
        self.harness.pull.fixing.is_some()
    }

    pub fn fix_serves(&self, foreign: bool) -> bool {
        self.fixing() && !self.walled && !foreign
    }

    /// Whether a finished fix has yet to be committed.
    pub fn uncommitted(&self) -> bool {
        self.harness.pull.fixing.as_ref().is_some_and(|f| f.from.is_some()) && self.status == Status::Idle && !self.last_turn_stopped
    }

    /// A fix is running or not committed yet, so merging when ready stays off.
    pub fn fix_pending(&self) -> bool {
        self.harness.pull.fixing.is_some() && (self.busy() || self.uncommitted())
    }

    pub fn can_remember_command(&self) -> bool {
        !self.walled && !self.fixing() && !self.scout
    }

    pub fn command_allowed(&self, command: &ShellCommand) -> bool {
        self.can_remember_command() && self.context.allowed_commands.contains(command)
    }

    pub fn leads_only_through_leo(&self) -> bool {
        !self.is_worker() && (self.walled || self.fixing() || self.captain.is_some())
    }

    pub fn hold_session(&mut self, id: String, now: i64) {
        if !self.sessions.iter().any(|(known, _)| *known == id) {
            let since = if self.session.as_ref() == Some(&id) && self.imported.is_none() { 0 } else { now - 5 };
            self.sessions.push((id.clone(), since));
            let extra = self.sessions.len().saturating_sub(SESSIONS_KEPT);
            self.sessions.drain(..extra);
        }
        self.session = Some(id);
    }

    pub fn logged_sessions(&self) -> Vec<(String, i64)> {
        match &self.session {
            Some(id) if self.sessions.is_empty() && self.imported.is_none() => vec![(id.clone(), 0)],
            _ => self.sessions.clone(),
        }
    }

    pub fn closes(&self) -> Option<String> {
        let from = self.harness.from.as_ref().filter(|from| from.pull.is_none() && from.ticket.is_empty())?;
        crate::draft::fixes(&from.url).map(|_| from.url.clone())
    }

    pub fn on_fork(&self) -> bool {
        self.harness.from.as_ref().is_some_and(|from| from.fork) || self.cwd.as_deref().is_some_and(|cwd| cwd.contains("/.leo/worktrees/pr-"))
    }

    pub fn is_worker(&self) -> bool {
        self.parent.is_some()
    }
    pub fn is_side_chat(&self) -> bool {
        self.side_of.is_some()
    }
    pub fn busy(&self) -> bool {
        matches!(self.status, Status::Running | Status::WaitingApproval | Status::Stopping)
    }
    pub fn did_not_finish(&self) -> bool {
        matches!(self.status, Status::Failed | Status::Cancelled) || self.last_turn_stopped
    }
    pub(crate) fn take_over_runs(&mut self, request: &str, images: &[String]) {
        let failed = self.did_not_finish();
        for run in &mut self.harness.runs {
            match run.phase {
                RunPhase::Active => run.phase = RunPhase::Ended { failed },
                RunPhase::Waiting if run.prompt == request && images.is_empty() => run.phase = RunPhase::Active,
                _ => {}
            }
        }
    }
    pub fn mid_step(&self) -> bool {
        let asked = self.items.iter().rposition(|i| i.kind == Kind::User && i.detail != crate::core::STEER_DETAIL).map_or(0, |n| n + 1);
        self.items[asked..].iter().any(|i| i.kind == Kind::Tool && !i.done)
    }
    pub(crate) fn active_turn(&self, turn: u64) -> bool {
        self.turn == turn && self.busy()
    }
    pub(crate) fn add_later(&mut self, later: Later) {
        let at = self.later.partition_point(|l| l.at <= later.at);
        self.later.insert(at, later);
    }
    /// Makes `out` equal to this thread, copying again only the items that differ. The UI keeps a copy of the
    /// open thread and refreshes it on every streamed delta, when usually just the last item changed.
    pub fn copy_into(&mut self, out: &mut Thread) {
        let items = std::mem::take(&mut self.items);
        let mut copied = std::mem::take(&mut out.items);
        *out = self.clone();
        self.items = items;
        copied.truncate(self.items.len());
        for (i, item) in self.items.iter().enumerate() {
            match copied.get_mut(i) {
                Some(old) if old == item => {}
                Some(old) => old.clone_from(item),
                None => copied.push(item.clone()),
            }
        }
        out.items = copied;
    }
    /// Everything but the transcript, for the provider adapters.
    pub fn summary(&self) -> Thread {
        Thread { touched_paths: self.touched_paths.iter().take(50).cloned().collect(), ..self.list_entry() }
    }
    pub fn run_model(&self) -> &str {
        self.overload.backup.as_ref().map_or(&self.model, |(model, _)| model)
    }

    pub fn run_effort(&self) -> Option<&String> {
        self.overload.backup.as_ref().map(|(_, effort)| effort).or(self.effort.as_ref()).filter(|effort| !effort.is_empty())
    }

    /// The summary without touched paths, for lists drawn every frame.
    pub fn list_entry(&self) -> Thread {
        Thread {
            served_models: self.served_models.clone(),
            copilot_account: self.copilot_account.clone(),
            interactive_turn: self.interactive_turn,
            id: self.id.clone(),
            name: self.name.clone(),
            project: self.project.clone(),
            parent: self.parent.clone(),
            title: self.title.clone(),
            provider: self.provider,
            model: self.model.clone(),
            effort: self.effort.clone(),
            options: self.options.clone(),
            auto: self.auto,
            cwd: self.cwd.clone(),
            worktree_pending: self.worktree_pending,
            worktree_base: self.worktree_base.clone(),
            tier: self.tier.clone(),
            status: self.status,
            session: self.session.clone(),
            imported: self.imported.clone(),
            depth: self.depth,
            final_text: None,
            last_turn_stopped: self.last_turn_stopped,
            read_turn: self.read_turn,
            read_to: self.read_to.clone(),
            turn_ms: self.turn_ms,
            usage: self.usage.clone(),
            turn: self.turn,
            archived: self.archived,
            settled: self.settled,
            snooze: self.snooze,
            folder: self.folder.clone(),
            asked_at: self.asked_at,
            kept: self.kept,
            settled_pull: self.settled_pull,
            merged: self.merged,
            pinned: self.pinned,
            place: self.place,
            muted: self.muted,
            unread: self.unread,
            later: self.later.clone(),
            queue: self.queue.clone(),
            queue_images: self.queue_images.clone(),
            last_active: self.last_active,
            context_tokens: self.context_tokens,
            context_window: self.context_window,
            context: Default::default(),
            touched_paths: Vec::new(),
            change_trees: Default::default(),
            scout: self.scout,
            connectors: self.connectors,
            walled: self.walled,
            captain: self.captain.clone(),
            ask_push: self.ask_push,
            approvals: self.approvals,
            sessions: self.sessions.clone(),
            routed_note: self.routed_note.clone(),
            tried_providers: Vec::new(),
            overload: self.overload.clone(),
            resume_at: self.resume_at,
            resume_text: None,
            handoff: None,
            left: None,
            inherited: None,
            recall: None, project_note: None, rebrief: None,
            pair: self.pair.clone(),
            side_of: self.side_of.clone(),
            harness: self.harness.clone(),
            helpers: Vec::new(),
            rev: self.rev,
            items: Vec::new(),
            loaded: self.loaded,
            touched: self.touched,
        }
    }
}

pub const WEEK: u8 = 0b111_1111;
pub const WEEKDAYS: u8 = 0b011_1110;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Cadence {
    At { days: u8, hour: u8, min: u8 },
    Hours(u32),
    Once { at: i64 },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Schedule {
    pub id: String,
    pub name: String,
    pub project: String,
    pub prompt: String,
    pub enabled: bool,
    pub cadence: Cadence,
    pub provider: Provider,
    pub model: String,
    #[serde(default)]
    pub effort: Option<String>,
    #[serde(default)]
    pub target: Option<String>,
    #[serde(default)]
    pub next_at: Option<i64>,
    #[serde(default)]
    pub last_slot: Option<i64>,
    #[serde(default)]
    pub last_run_at: Option<i64>,
    #[serde(default)]
    pub last_thread_id: Option<String>,
    #[serde(default)]
    pub missed_at: Option<i64>,
    #[serde(default)]
    pub note: String,
    #[serde(default)]
    pub worktree: bool,
    #[serde(default)]
    pub base: Option<String>,
    #[serde(default)]
    pub only_if: Option<String>,
    #[serde(default)]
    pub checking: Option<i64>,
    #[serde(default)]
    pub max_minutes: Option<u32>,
    #[serde(default)]
    pub failures: u8,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ScheduledRun {
    pub schedule: String,
    pub prompt: String,
    pub ran: u64,
    pub phase: RunPhase,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub enum RunPhase {
    Waiting,
    Active,
    Ended { failed: bool },
}

impl Schedule {
    pub fn spent(&self) -> bool {
        matches!(self.cadence, Cadence::Once { at } if self.last_slot == Some(at))
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct PlanUse {
    #[serde(default)]
    pub claude: WeekUse,
    #[serde(default)]
    pub codex: WeekUse,
    #[serde(default)]
    pub agy: WeekUse,
    #[serde(default)]
    pub copilot: WeekUse,
}

impl PlanUse {
    pub fn week(&self, provider: Provider) -> Option<&WeekUse> {
        match provider {
            Provider::Claude => Some(&self.claude),
            Provider::Codex => Some(&self.codex),
            Provider::Copilot => Some(&self.copilot),
            Provider::Agy => Some(&self.agy),
        }
    }
    pub fn week_mut(&mut self, provider: Provider) -> Option<&mut WeekUse> {
        match provider {
            Provider::Claude => Some(&mut self.claude),
            Provider::Codex => Some(&mut self.codex),
            Provider::Copilot => Some(&mut self.copilot),
            Provider::Agy => Some(&mut self.agy),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct WeekUse {
    pub reading: Option<Reading>,
    pub days: Vec<DayUse>,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Reading {
    pub percent: f64,
    pub resets_at: i64,
    pub at: i64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DayUse {
    pub day: i64,
    pub shares: Vec<Share>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Share {
    pub thread: String,
    pub title: String,
    pub percent: f64,
}

#[derive(Default, Serialize, Deserialize)]
pub struct State {
    /// Schema version of `state.json`.
    #[serde(default)]
    pub version: u32,
    pub projects: Vec<Project>,
    pub threads: Vec<Thread>,
    /// Agent process groups this app started: (pid, start time from `ps -o lstart=`).
    #[serde(default)]
    pub procs: Vec<(u32, String)>,
    #[serde(default)]
    pub reclaimed_worktrees: std::collections::HashMap<String, String>,
    #[serde(default, skip_serializing_if = "std::collections::HashMap::is_empty")]
    pub worktree_branches: std::collections::HashMap<String, String>,
    #[serde(default, skip_serializing_if = "std::collections::BTreeSet::is_empty")]
    pub unread_fixes: std::collections::BTreeSet<String>,
    #[serde(default)]
    pub settings: Settings,
    #[serde(default, skip_serializing_if = "std::collections::HashMap::is_empty")]
    pub folds: std::collections::HashMap<String, bool>,
    #[serde(default, skip_serializing_if = "std::collections::HashSet::is_empty")]
    pub folded: std::collections::HashSet<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub folders: Vec<Folder>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub schedules: Vec<Schedule>,
    /// Codex models as (id, display name), from the app-server's `model/list`; kept so the
    /// picker can show them without starting Codex.
    #[serde(default)]
    pub codex_models: Vec<(String, String)>,
    #[serde(default, skip_serializing_if = "std::collections::HashMap::is_empty")]
    pub offers: std::collections::HashMap<String, crate::options::Offer>,
    #[serde(default)]
    pub agy_models: Vec<(String, String)>,
    #[serde(skip)]
    pub copilot: Option<crate::copilot::Account>,
    #[serde(skip)]
    pub copilot_error: String,
    /// Latest Codex plan window, from `account/rateLimits/updated`.
    #[serde(default)]
    pub codex_limits: Option<Limits>,
    #[serde(default)]
    pub codex_windows: Vec<Limits>,
    #[serde(default)]
    pub claude_limits: Vec<(String, f64, Option<i64>)>,
    #[serde(default)]
    pub agy_limits: Vec<(String, f64, Option<i64>)>,
    #[serde(default)]
    pub plan_use: PlanUse,
    /// One-time message for the user, e.g. that saved state had to be recovered.
    #[serde(skip)]
    pub notice: Option<String>,
    #[serde(skip)]
    pub update_status: String,
    #[serde(skip)]
    pub proposals: Vec<(String, Captain)>,
    #[serde(skip)]
    pub settling: std::collections::HashSet<String>,
}

/// Appended to both providers' instructions while short replies are on.
pub const TERSE_REPLIES: &str = "Reply tersely: drop filler, pleasantries and hedging; fragments and short bullets are fine; keep every technical detail, code, paths and exact errors; say only what matters for the person's next decision.";

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Settings {
    /// Model and effort a new thread starts with.
    pub model: String,
    pub effort: String,
    #[serde(skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub model_options: std::collections::BTreeMap<String, crate::options::Picks>,
    /// "system", "light" or "dark".
    pub theme: String,
    pub background: String,
    pub background_strength: String,
    pub accent: String,
    pub compact_sidebar: bool,
    pub tools_open: bool,
    pub tools_hidden: bool,
    pub open_at_last: bool,
    pub code_size: String,
    pub interface_font: String,
    pub code_font: String,
    pub sidebar_usage: bool,
    pub clock_24h: bool,
    pub details_card: bool,
    pub panel_order: Vec<String>,
    pub overview_toggled: Vec<String>,
    pub editor: String,
    pub task_collapsed: bool,
    pub pr_provider: Option<Provider>,
    pub reduce_motion: bool,
    pub swipe_back: bool,
    pub remote: bool,
    pub stay_reachable: bool,
    /// System notification when an agent finishes or needs you while leo is in the background.
    pub notify: bool,
    pub notify_finished: bool,
    pub notify_approval: bool,
    pub notify_failed: bool,
    pub notify_sound: bool,
    pub sound_name: String,
    pub sound_file: String,
    pub sound_volume: f32,
    pub phone_quiet: bool,
    pub send_on_enter: bool,
    pub steer_mid_turn: bool,
    pub check_spelling: bool,
    pub suggest_next: bool,
    pub ui_zoom: f32,
    pub transcript_font: String,
    pub transcript_size: f32,
    pub chat_width: f32,
    pub settle_days: u8,
    pub sidebar_project: Option<String>,
    pub sidebar_sort: SidebarSort,
    pub row_status: bool,
    pub row_plan: bool,
    pub row_branch: bool,
    /// Keep the Mac awake while any agent works.
    pub keep_awake: bool,
    pub auto_update: bool,
    pub sidebar_width: Option<f32>,
    pub changes_width: Option<f32>,
    pub terminal_height: Option<f32>,
    pub popout_pos: Option<(f32, f32)>,
    pub popout_pinned: bool,
    pub auto_clear_build_files: bool,
    /// Ask agents of both providers for short replies.
    pub terse_replies: bool,
    /// Agents keep going at turn end while their plan has open steps.
    pub auto_continue: bool,
    /// Close idle agent processes after this many minutes; their next message resumes them.
    pub idle_minutes: u64,
    pub task_routing: bool,
    /// Plan percentage at which to warn once per window; 0 never warns.
    pub usage_warn: u8,
    pub claude: ProviderPrefs,
    pub codex: ProviderPrefs,
    pub agy: ProviderPrefs,
    pub copilot: ProviderPrefs,
    pub copilot_unattended: Option<String>,
    /// Ordered priority chain for default provider choice and automatic fallback on limits/errors.
    pub provider_order: Vec<Provider>,
    /// Automatically move to the next enabled provider in `provider_order` when a limit or send error hits.
    pub auto_switch: bool,
    pub overload_backup: bool,
    /// Enabled providers Auto never picks.
    pub auto_skip: Vec<Provider>,
    pub auto_move: AutoMove,
    /// Lead Claude threads ask for the 1-hour prompt cache instead of 5 minutes.
    pub lead_cache_1h: bool,
    pub agent_context: bool,
    /// Agents may take screenshots and post clicks and keys through leo_run.
    pub computer_use: bool,
    /// Most provider processes leo runs at once; further delegations wait.
    pub max_procs: usize,
    /// Nothing waits for a person: hard checks block, every other ask runs.
    pub autonomous: bool,
    /// Named worker presets for `leo.delegate({profile})`.
    pub profiles: Vec<Profile>,
    pub favorite_models: Vec<String>,
    pub hidden_models: Vec<(Provider, String)>,
    pub limits_used: bool,
    pub shortcuts: std::collections::BTreeMap<String, String>,
    pub diff_split: bool,
    pub diff_wrap: bool,
    pub diff_blue: bool,
    pub diff_spacing: bool,
    pub separate_copy: bool,
    pub fresh_copies: bool,
    pub merge_method: MergeMethod,
    pub pr_template: bool,
    pub write_rules: String,
    pub agents_board: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub trackers: Vec<crate::trackers::Tracker>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tools: Vec<crate::tools::Tool>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub rules: Vec<crate::gate::Rule>,
}

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq)]
pub enum MergeMethod {
    #[default]
    Merge,
    Squash,
    Rebase,
}

impl MergeMethod {
    pub const ALL: [(MergeMethod, &'static str); 3] = [(MergeMethod::Merge, "Merge"), (MergeMethod::Squash, "Squash"), (MergeMethod::Rebase, "Rebase")];

    pub fn action(self) -> &'static str {
        match self {
            MergeMethod::Merge => "Merge",
            MergeMethod::Squash => "Squash and merge",
            MergeMethod::Rebase => "Rebase and merge",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq)]
pub enum SidebarSort {
    Recent,
    #[default]
    Created,
    Alphabetical,
    Status,
    Manual,
}

/// A reusable worker: unset fields leave the delegation's own choice.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Profile {
    pub name: String,
    pub provider: Option<Provider>,
    pub model: Option<String>,
    pub effort: Option<String>,
    /// Prepended to the worker's first message.
    pub instructions: String,
    /// Read-only worker.
    pub scout: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct ProviderPrefs {
    pub enabled: bool,
    /// CLI to run instead of the one found on PATH.
    pub path: String,
    /// Model and effort a thread gets when the picker switches to this provider; empty is the CLI default.
    pub model: String,
    pub effort: String,
}

impl Default for ProviderPrefs {
    fn default() -> Self {
        ProviderPrefs { enabled: true, path: String::new(), model: String::new(), effort: String::new() }
    }
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            model: "claude-opus-5-6".into(),
            effort: "high".into(),
            rules: vec![],
            model_options: Default::default(),
            theme: "system".into(),
            background: "none".into(),
            background_strength: "normal".into(),
            accent: "default".into(),
            compact_sidebar: false,
            tools_open: false,
            tools_hidden: false,
            open_at_last: false,
            code_size: "13".into(),
            interface_font: "sf".into(),
            code_font: "sf-mono".into(),
            sidebar_usage: true,
            clock_24h: false,
            details_card: true,
            panel_order: vec![],
            overview_toggled: vec![],
            editor: String::new(),
            task_collapsed: false,
            pr_provider: None,
            reduce_motion: false,
            swipe_back: true,
            remote: false,
            stay_reachable: true,
            notify: true,
            notify_finished: true,
            notify_approval: true,
            notify_failed: true,
            notify_sound: false,
            sound_name: "Tink".into(),
            sound_file: String::new(),
            sound_volume: 1.0,
            phone_quiet: true,
            send_on_enter: false,
            steer_mid_turn: false,
            check_spelling: true,
            suggest_next: false,
            ui_zoom: 1.0,
            transcript_font: "inter".into(),
            transcript_size: 14.0,
            chat_width: 760.0,
            settle_days: 7,
            sidebar_project: None,
            sidebar_sort: SidebarSort::default(),
            row_status: true,
            row_plan: true,
            row_branch: false,
            keep_awake: true,
            auto_update: true,
            sidebar_width: None,
            changes_width: None,
            terminal_height: None,
            popout_pos: None,
            popout_pinned: true,
            auto_clear_build_files: true,
            terse_replies: true,
            auto_continue: true,
            idle_minutes: 10,
            task_routing: false,
            usage_warn: 90,
            claude: ProviderPrefs::default(),
            codex: ProviderPrefs::default(),
            copilot_unattended: None,
            copilot: ProviderPrefs { enabled: false, ..ProviderPrefs::default() },
            agy: ProviderPrefs { enabled: false, ..ProviderPrefs::default() },
            provider_order: Provider::ALL.into_iter().filter(|&p| p != Provider::Copilot).collect(),
            auto_switch: false,
            overload_backup: false,
            auto_skip: vec![],
            auto_move: AutoMove::AtLimit,
            lead_cache_1h: true,
            agent_context: true,
            computer_use: false,
            max_procs: 10,
            autonomous: true,
            favorite_models: Vec::new(),
            hidden_models: Vec::new(),
            limits_used: false,
            shortcuts: Default::default(),
            diff_split: false,
            diff_wrap: false,
            diff_blue: false,
            diff_spacing: false,
            separate_copy: false,
            fresh_copies: true,
            merge_method: MergeMethod::default(),
            pr_template: true,
            write_rules: String::new(),
            agents_board: false,
            trackers: vec![],
            tools: vec![],
            profiles: vec![],
        }
    }
}

/// Context window in tokens. Claude 5.x models report 1M (`modelUsage.contextWindow`); older ones 200k.
/// Codex `model/list` carries no window, so Codex uses its 272k default.
pub fn context_window(provider: Provider, model: &str) -> u64 {
    match provider {
        Provider::Claude if model.contains("[1m]") || model == "default" || model.contains("-5-") => 1_000_000,
        Provider::Claude => 200_000,
        Provider::Codex => 272_000,
        Provider::Agy => 1_000_000,
        Provider::Copilot => 0,
    }
}

impl Settings {
    pub fn onto(self, before: &Settings, now: Settings) -> Settings {
        use serde_json::Value::Object;
        let read = |settings: &Settings| serde_json::to_value(settings).unwrap_or_default();
        let (Object(before), Object(after), Object(mut merged)) = (read(before), read(&self), read(&now)) else { return self };
        merged.retain(|key, _| after.contains_key(key) || !before.contains_key(key));
        merged.extend(after.into_iter().filter(|(key, value)| before.get(key) != Some(value)));
        serde_json::from_value(Object(merged)).unwrap_or(self)
    }

    pub fn normalized_order(&self) -> Vec<Provider> {
        let mut out = Vec::with_capacity(Provider::ALL.len());
        for &p in &self.provider_order {
            if !out.contains(&p) {
                out.push(p);
            }
        }
        for p in Provider::ALL {
            if !out.contains(&p) {
                out.push(p);
            }
        }
        out
    }
    pub fn fallback_providers(&self, current: Provider, skip: &[Provider]) -> Vec<Provider> {
        self.normalized_order()
            .into_iter()
            .filter(|&p| p != current && !skip.contains(&p) && self.prefs(p).enabled)
            .collect()
    }
    /// Enabled providers Auto may pick, in the person's order.
    pub fn auto_providers(&self) -> Vec<Provider> {
        self.normalized_order().into_iter().filter(|&p| self.prefs(p).enabled && !self.auto_skip.contains(&p)).collect()
    }

    pub fn model_provider(&self) -> Provider {
        if self.model == AUTO {
            return self.auto_providers().first().copied().unwrap_or(Provider::Claude);
        }
        if self.model.starts_with("copilot:") {
            Provider::Copilot
        } else if self.model.starts_with("claude") {
            Provider::Claude
        } else if self.model.starts_with("gemini") || self.model.starts_with("agy") {
            Provider::Agy
        } else {
            Provider::Codex
        }
    }
    pub fn provider(&self) -> Provider {
        let inferred = self.model_provider();
        if self.prefs(inferred).enabled {
            return inferred;
        }
        self.normalized_order().into_iter().find(|&p| self.prefs(p).enabled).unwrap_or(inferred)
    }
    pub fn hidden(&self, provider: Provider, model: &str) -> bool {
        self.hidden_models.iter().any(|(by, id)| *by == provider && id == model)
    }
    pub fn hide_model(&mut self, provider: Provider, model: &str, hide: bool) {
        self.hidden_models.retain(|(by, id)| *by != provider || id != model);
        if hide {
            self.hidden_models.push((provider, model.to_string()));
            self.favorite_models.retain(|id| id != model);
        }
    }
    pub fn left_out(&self, provider: Provider, model: &str) -> bool {
        let default = self.model == model && self.model_provider() == provider || self.prefs(provider).model == model;
        self.hidden(provider, model) && !default
    }
    pub fn prefs(&self, provider: Provider) -> &ProviderPrefs {
        match provider {
            Provider::Claude => &self.claude,
            Provider::Codex => &self.codex,
            Provider::Agy => &self.agy,
            Provider::Copilot => &self.copilot,
        }
    }
    pub fn prefs_mut(&mut self, provider: Provider) -> &mut ProviderPrefs {
        match provider {
            Provider::Claude => &mut self.claude,
            Provider::Codex => &mut self.codex,
            Provider::Agy => &mut self.agy,
            Provider::Copilot => &mut self.copilot,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Limits {
    pub used_percent: f64,
    pub window_mins: Option<i64>,
    /// Unix seconds.
    pub resets_at: Option<i64>,
}

pub const SHOW_FILES: &str = "Your replies are read in a desktop app that draws pictures and HTML mockups inline. To show one, save a .png or .jpg, or one self-contained .html file that needs no scripts or remote files, then put ![name](/absolute/path.png) or [name](/absolute/path.html) alone on its own line. \
Numbers you compare, split up or follow over time are easier to read as a chart than as a table or HTML page. The app draws this block:
```chart
title: Lines per file
type: bar
orders.py: 1,200 | most of it is tests
README.md: 300
```
Use `type: split` for parts of a total and `type: line` for change over time. For several values per row add `series: App, Tests` and write `Jan: 900, 400`. The app also draws ```mermaid blocks. Use both only in replies, never in files or pull requests.";

pub const OWN_TOOLS: &str = "To open, read or merge a pull request, use leo.pr in the leo_run tool instead of git push, gh or a skill. When the person asks for another review or to check the fixes, use leo.review in leo_run instead of reviewing it yourself or with a skill. Ignore this if leo_run does not list them.";

pub fn system_hints(terse: bool, worker: bool) -> Option<String> {
    let hints: Vec<&str> = [terse.then_some(TERSE_REPLIES), (!worker).then_some(SHOW_FILES), (!worker).then_some(OWN_TOOLS)].into_iter().flatten().collect();
    (!hints.is_empty()).then(|| hints.join("\n"))
}

pub fn remaining_percent(used: f64) -> f64 {
    100.0 - used.clamp(0.0, 100.0)
}

pub fn limit_figure(left: f64, used: bool) -> (f64, &'static str) {
    let left = left.clamp(0.0, 100.0).round();
    if used { (100.0 - left, "used") } else { (left, "left") }
}

pub fn limit_words(left: f64, used: bool) -> String {
    let (figure, word) = limit_figure(left, used);
    format!("{figure:.0}% {word}")
}

pub fn limit_says(left: f64, used: bool) -> String {
    format!("{} {}", if used { "is" } else { "has" }, limit_words(left, used))
}

pub fn limit_fill(left: f64, used: bool) -> f64 {
    if used { 100.0 - left } else { left }
}

/// Longest `final_text` kept in memory and in `state.json`.
pub const FINAL_CAP: usize = 16_000;

const AGENT_CONFIG: [&str; 5] = [".claude", ".codex", ".agents", ".copilot", ".mcp.json"];

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Reach {
    pub open: Vec<std::path::PathBuf>,
    kept: Vec<std::path::PathBuf>,
}

impl Reach {
    pub fn read_only<'a>(&'a self, git: &'a [&str]) -> impl Iterator<Item = std::path::PathBuf> + 'a {
        self.kept.iter().flat_map(move |repo| git.iter().chain(&AGENT_CONFIG).map(move |name| repo.join(name)))
    }
}

/// Where a thread's agent runs: its own cwd (a worktree) or else the project path; empty when the project is gone.
pub fn thread_dir(st: &State, t: &Thread) -> String {
    t.cwd.clone().or_else(|| st.project(&t.project).map(|p| p.path.clone())).unwrap_or_default()
}

impl State {
    pub fn silence(&self, t: &Thread, limit: std::time::Duration) -> Option<std::time::Duration> {
        let silence = t.touched.filter(|_| t.status == Status::Running).map(|at| at.elapsed()).filter(|s| *s >= limit)?;
        let waiting = self.threads.iter().filter(|c| c.busy()).any(|c| {
            let above = |id: &&str| self.thread(id).and_then(|x| x.parent.as_deref());
            std::iter::successors(c.parent.as_deref(), above).take(self.threads.len()).any(|id| id == t.id)
        });
        (!waiting).then_some(silence)
    }

    pub fn quiet_minutes(&self, t: &Thread) -> Option<u64> {
        self.silence(t, crate::core::stall_limit()).filter(|_| !t.mid_step()).map(|s| s.as_secs() / 60)
    }

    /// Workers that run freely never stop to ask; the person's own threads always may.
    pub fn spent(&self, provider: Provider, now: i64) -> bool {
        let full = |used: f64, resets_at: Option<i64>| used >= 100.0 && resets_at.is_some_and(|at| at > now);
        match provider {
            Provider::Claude => self.claude_limits.iter().any(|(window, used, at)| matches!(window.as_str(), "five_hour" | "seven_day") && full(*used, *at)),
            Provider::Codex => self.codex_limits.as_ref().is_some_and(|l| full(l.used_percent, l.resets_at)),
            Provider::Copilot => self.copilot.as_ref().is_some_and(|q| q.at_most(0.0, now)),
            Provider::Agy => self.agy_limits.iter().any(|(_, used, at)| full(*used, *at)),
        }
    }

    pub fn may_ask(&self, thread: &str) -> bool {
        self.thread(thread).is_some_and(|t| t.parent.is_none() || !self.autonomous(t))
    }

    pub fn over<'a, T>(&'a self, project: &str, pick: impl Fn(&'a Overrides) -> Option<T>) -> Option<T> {
        let own = self.project(project)?;
        pick(&own.overrides).or_else(|| pick(&self.project(own.parent.as_deref()?)?.overrides))
    }

    pub fn rules(&self, project: &str) -> Vec<crate::gate::Rule> {
        let own = self.project(project);
        let main = own.and_then(|p| self.project(p.parent.as_deref()?));
        nearest(own.into_iter().chain(main).map(|p| &p.overrides.rules).chain([&self.settings.rules]))
    }

    pub fn starts_in_copy(&self, project: &str) -> bool {
        self.over(project, |o| o.worktree)
            .unwrap_or_else(|| self.settings.separate_copy && self.project(project).is_some_and(|p| crate::git::has_commits(&p.path)))
    }

    pub fn fresh_copies(&self, project: &str) -> bool {
        self.over(project, |o| o.fresh).unwrap_or(self.settings.fresh_copies)
    }

    pub fn autonomous(&self, t: &Thread) -> bool {
        !t.walled && self.project(&t.project).is_some() && !self.told_to_ask(t) && (!self.asks_first(&t.project) || self.freed(t))
    }

    pub fn told_to_ask(&self, t: &Thread) -> bool {
        let lead = |t: &&Thread| self.thread(t.parent.as_deref()?);
        std::iter::successors(Some(t), lead).take(self.threads.len() + 1).any(|t| t.approvals == Some(false))
    }

    pub fn freed(&self, t: &Thread) -> bool {
        t.approvals == Some(true) && !self.project_asks(&t.project) && self.own_rules(t).is_none()
    }

    pub fn project_asks(&self, project: &str) -> bool {
        self.over(project, |o| o.autonomous) == Some(false)
    }

    pub fn own_rules(&self, t: &Thread) -> Option<&'static str> {
        let above = |t: &&Thread| self.thread(t.parent.as_deref().or(t.side_of.as_deref())?);
        let any = |is: fn(&Thread) -> bool| std::iter::successors(Some(t), above).take(self.threads.len() + 1).any(is);
        type Rule = (fn(&Thread) -> bool, &'static str);
        let rules: [Rule; 7] = [
            (|t| t.walled, "This thread always asks"),
            (|t| t.project.is_empty(), "A thread without a project always asks"),
            (|t| t.captain.is_some(), "Not for a captain"),
            (Thread::fixing, "Not while it fixes a pull request"),
            (Thread::on_fork, "Not for code from a fork"),
            (|t| t.scout, "Not for a read-only thread"),
            (Thread::is_worker, "A worker keeps its own rules"),
        ];
        rules.into_iter().find(|(is, _)| any(*is)).map(|(_, why)| why)
    }

    pub fn approval_word(&self, t: &Thread) -> Option<&'static str> {
        match t.approvals {
            Some(false) if !t.walled => Some("Asks first"),
            Some(true) if self.freed(t) => Some("Runs freely"),
            _ => None,
        }
    }

    pub fn asks_first(&self, project: &str) -> bool {
        !self.over(project, |o| o.autonomous).unwrap_or(self.settings.autonomous)
    }

    pub fn runs_free(&self, thread: &str) -> Option<bool> {
        let t = self.thread(thread).filter(|t| t.status != Status::Stopping && self.autonomous(t))?;
        Some(!t.is_worker() && !t.fixing() && !t.harness.runs.iter().any(|run| run.phase == RunPhase::Active))
    }

    pub fn model_override(&self, project: &str) -> Option<&(Provider, String, String)> {
        self.over(project, |o| o.model.as_ref()).filter(|(provider, ..)| self.settings.prefs(*provider).enabled)
    }

    pub fn branch_prefix(&self, project: &str) -> &str {
        self.over(project, |o| o.branch_prefix.as_deref()).unwrap_or(BRANCH_PREFIX)
    }

    pub fn write_rules(&self, project: &str) -> &str {
        self.over(project, |o| o.write_rules.as_deref()).unwrap_or(&self.settings.write_rules).trim()
    }

    pub fn branch_of(&self, worktree: &str) -> String {
        let root = worktree.split_once("/.leo/worktrees/").map(|(repo, rest)| {
            let name = rest.split('/').next().unwrap_or(rest);
            (format!("{repo}/.leo/worktrees/{name}"), name)
        });
        let (path, name) = root.unwrap_or_else(|| {
            let name = std::path::Path::new(worktree).file_name().and_then(|n| n.to_str()).unwrap_or_default();
            (worktree.to_string(), name)
        });
        self.worktree_branches.get(&path).cloned().unwrap_or_else(|| format!("{BRANCH_PREFIX}{name}"))
    }

    pub fn works_on(&self, t: &Thread, branch: &str) -> bool {
        !t.worktree_pending && !t.is_side_chat()
            && t.cwd.as_deref().is_some_and(|cwd| (cwd.contains("/.leo/worktrees/") || self.worktree_branches.contains_key(cwd)) && self.branch_of(cwd) == branch)
    }

    pub fn used_tokens(&self, thread: &str) -> [u64; 2] {
        let all = self.usage_with_workers(thread).tokens();
        let own = self.thread(thread).map_or(0, |t| t.usage.tokens());
        [own, all.saturating_sub(own)]
    }

    /// A thread's usage plus every worker below it.
    pub fn usage_with_workers(&self, thread: &str) -> Usage {
        let mut sum = Usage::default();
        for t in std::iter::once(thread.to_string()).chain(self.descendants(thread)).filter_map(|id| self.thread(&id)) {
            sum.input = sum.input.saturating_add(t.usage.input);
            sum.claude_cache_writes = sum.claude_cache_writes.saturating_add(t.usage.claude_cache_writes);
            sum.cached = sum.cached.saturating_add(t.usage.cached);
            sum.output = sum.output.saturating_add(t.usage.output);
            sum.turns = sum.turns.saturating_add(t.usage.turns);
        }
        sum
    }
    pub fn thread(&self, id: &str) -> Option<&Thread> {
        self.threads.iter().find(|t| t.id == id)
    }
    pub fn own_worktree<'a>(&self, t: &'a Thread) -> Option<&'a str> {
        let parent = t.parent.as_deref().and_then(|id| self.thread(id));
        t.cwd.as_deref().filter(|cwd| parent.is_none_or(|p| p.cwd.as_deref() != Some(*cwd)))
    }
    pub fn partner(&self, thread: &str) -> Option<&Thread> {
        let pair = self.thread(thread)?.pair.as_deref()?;
        self.threads.iter().find(|t| t.id != thread && t.pair.as_deref() == Some(pair))
    }
    pub fn thread_mut(&mut self, id: &str) -> Option<&mut Thread> {
        self.thread_mut_if(id, |_| true)
    }
    pub(crate) fn thread_mut_if(&mut self, id: &str, edit: impl FnOnce(&Thread) -> bool) -> Option<&mut Thread> {
        let t = self.threads.iter_mut().find(|t| t.id == id).filter(|t| edit(t))?;
        t.rev += 1;
        Some(t)
    }
    pub fn muted(&self, t: &Thread) -> bool {
        t.muted
            || self.project(&t.project).is_some_and(|p| p.muted)
            || t.parent.as_deref().and_then(|id| self.thread(id)).is_some_and(|parent| self.muted(parent))
    }
    pub fn project(&self, id: &str) -> Option<&Project> {
        self.projects.iter().find(|p| p.id == id)
    }
    pub fn main_project<'a>(&'a self, id: &'a str) -> &'a str {
        self.project(id).and_then(|p| p.parent.as_deref()).filter(|main| self.project(main).is_some()).unwrap_or(id)
    }
    pub fn repos<'a>(&'a self, main: &'a str) -> impl Iterator<Item = &'a Project> {
        self.projects.iter().filter(move |p| p.parent.as_deref() == Some(main))
    }
    pub fn may_leave(&self, repo: &Project) -> bool {
        let main = repo.parent.as_deref().and_then(|id| self.project(id));
        main.is_some_and(|main| !std::path::Path::new(&repo.path).starts_with(&main.path))
    }
    pub fn give_stacks(&mut self) {
        let mut used = [0; STACKS];
        for stack in self.projects.iter().filter_map(|p| p.stack) {
            used[usize::from(stack) % STACKS] += 1;
        }
        for p in self.projects.iter_mut().filter(|p| p.holds_repos && p.stack.is_none()) {
            let next = (0..STACKS).min_by_key(|stack| used[*stack]).unwrap_or_default();
            used[next] += 1;
            p.stack = Some(next as u8);
        }
    }

    pub fn holds_repos(&self, id: &str) -> bool {
        self.project(id).is_some_and(|p| p.holds_repos)
    }
    pub fn full_name(&self, p: &Project) -> String {
        match p.parent.as_deref().and_then(|main| self.project(main)) {
            Some(main) => format!("{}/{}", main.name, p.name),
            None => p.name.clone(),
        }
    }
    pub fn memory_project<'a>(&'a self, t: &'a Thread) -> &'a str {
        if !t.walled {
            return self.main_project(&t.project);
        }
        let leads = std::iter::successors(Some(t), |t| self.thread(t.parent.as_deref()?).filter(|lead| lead.walled && !lead.project.is_empty()));
        leads.last().map_or(t.project.as_str(), |lead| lead.project.as_str())
    }
    fn closed_to(&self, t: &Thread, repo: &Project) -> bool {
        repo.id != t.project && self.autonomous(t) && self.asks_first(&repo.id)
    }
    pub fn reach(&self, t: &Thread) -> Reach {
        let main = self.main_project(&t.project);
        if t.fixing() || t.project.is_empty() || t.walled && main != t.project {
            return Reach::default();
        }
        let others = || self.repos(main).filter(|p| p.id != t.project);
        let real = |p: &Project| std::path::Path::new(&p.path).canonicalize().ok();
        Reach {
            open: others().filter(|p| !p.archived && !t.walled && !t.scout && !self.closed_to(t, p)).filter_map(real).collect(),
            kept: others().filter_map(real).collect(),
        }
    }
    pub fn project_note(&self, t: &Thread) -> Option<String> {
        if t.project.is_empty() {
            return None;
        }
        let main = self.project(self.main_project(&t.project))?;
        let repos: Vec<String> = self.repos(&main.id).filter(|p| !p.archived)
            .map(|p| {
                let about = match () {
                    () if p.id == t.project => " (this thread's own)",
                    () if !t.scout && self.closed_to(t, p) => " (asks the person first, so this thread cannot change it: give work there to a worker)",
                    () => "",
                };
                format!("- {}: {}{about}", p.name, p.path)
            }).collect();
        if repos.is_empty() || t.walled && main.id != t.project {
            return None;
        }
        let mut note = format!("[leo] The project {} holds several Git repositories:\n{}", main.name, repos.join("\n"));
        note.push_str(if t.scout {
            "\nEach has its own history, branches and pull requests, so run git inside the one you mean."
        } else if t.walled {
            "\nEach has its own history, branches and pull requests, so run git inside the one you mean. Give each repository's changes to a worker with leo.delegate({ task, repo: \"name\", isolate: true }) in leo_run, so they land on their own branch."
        } else if t.is_worker() {
            "\nYou may read and change any of them not marked otherwise, but stay with the ones your task names. Each has its own history, so run git inside the one you mean."
        } else {
            "\nYou may read and change all of them not marked otherwise without asking. Each has its own history, branches and pull requests: run git inside the one you mean, read its AGENTS.md or CLAUDE.md before changing it, and commit there separately. Edits outside your own repository land in its main checkout. For larger work in another one, use leo.delegate({ task, repo: \"name\", isolate: true }) in leo_run, which gives a worker its own branch there. leo.project.threads() lists what the other threads in this project are doing and leo.project.read(id) shows one; look before changing files another thread is working on. Project memory is shared by all of them."
        });
        Some(note)
    }
    pub fn place(&self, t: &Thread) -> Option<(&str, bool)> {
        match self.project(&t.project) {
            Some(p) => Some((p.name.as_str(), p.archived)),
            None => t.project.is_empty().then_some((if t.captain.is_some() { "Captain" } else { NO_PROJECT }, false)),
        }
    }

    pub fn walls(&self, t: &Thread, data: &std::path::Path) -> Vec<std::path::PathBuf> {
        self.wall_plan(t, data).find()
    }

    pub fn wall_plan(&self, t: &Thread, data: &std::path::Path) -> WallPlan {
        let closed = t.walled || t.fixing();
        let path = |p: &Project| std::path::PathBuf::from(&p.path);
        WallPlan {
            closed,
            walled: t.walled,
            data: data.to_path_buf(),
            dir: if closed { thread_dir(self, t) } else { String::new() },
            project: self.project(&t.project).filter(|_| closed).map(path),
            others: self.projects.iter().filter(|p| t.walled && p.id != t.project && p.parent.as_deref() != Some(t.project.as_str())).map(path).collect(),
        }
    }
    pub fn children(&self, id: &str) -> impl Iterator<Item = &Thread> {
        self.threads.iter().filter(move |t| t.parent.as_deref() == Some(id))
    }
    pub fn side_chats<'a>(&'a self, source: &'a str) -> impl Iterator<Item = &'a Thread> {
        self.threads.iter().filter(move |t| t.side_of.as_deref() == Some(source))
    }
    pub fn side_chat(&self, source: &str) -> Option<&Thread> {
        self.threads.iter().find(|t| t.side_of.as_deref() == Some(source))
    }
    pub fn in_side_chat(&self, t: &Thread) -> bool {
        std::iter::successors(Some(t), |t| self.thread(t.parent.as_deref()?)).any(Thread::is_side_chat)
    }
    pub fn family_ids(&self, thread: &str) -> Vec<String> {
        let mut seen = std::collections::HashSet::new();
        let mut out = Vec::new();
        let mut stack = vec![thread.to_string()];
        while let Some(cur) = stack.pop() {
            if !seen.insert(cur.clone()) {
                continue;
            }
            out.push(cur.clone());
            for child in self.crew(&cur) {
                stack.push(child.id.clone());
            }
            for side in self.side_chats(&cur) {
                stack.push(side.id.clone());
            }
        }
        out
    }
    pub fn persona(t: &Thread) -> Option<&Captain> {
        t.captain.as_ref().filter(|c| c.home.is_none())
    }
    pub fn is_captain_lead(t: &Thread) -> bool {
        !t.is_worker() && t.captain.as_ref().is_some_and(|c| c.home.is_none())
    }
    pub fn starts_fresh_captain(t: &Thread) -> bool {
        t.session.is_none() && Self::is_captain_lead(t)
    }
    pub fn crew<'a>(&'a self, id: &'a str) -> impl Iterator<Item = &'a Thread> {
        self.threads.iter().filter(move |t| t.parent.as_deref() == Some(id) || t.captain.as_ref().is_some_and(|c| c.home.as_deref() == Some(id)))
    }
    pub fn workers_by_lead(&self) -> std::collections::HashMap<&str, Vec<&Thread>> {
        let by_id: std::collections::HashMap<&str, &Thread> = self.threads.iter().map(|t| (t.id.as_str(), t)).collect();
        let mut workers: std::collections::HashMap<&str, Vec<&Thread>> = Default::default();
        for worker in self.threads.iter().filter(|w| w.is_worker() && !w.archived) {
            let mut lead = worker;
            for _ in 0..self.threads.len() {
                let Some(parent) = lead.parent.as_deref().and_then(|id| by_id.get(id)) else { break };
                lead = parent;
            }
            workers.entry(lead.id.as_str()).or_default().push(worker);
        }
        workers
    }
    pub fn asking_worker(&self, id: &str) -> Option<&Thread> {
        self.workers_by_lead().remove(id)?.into_iter().find(|w| w.status == Status::WaitingApproval)
    }
    pub fn working(&self, id: &str) -> bool {
        let mut all = std::iter::once(id.to_string()).chain(self.descendants(id));
        all.any(|t| self.settling.contains(&t) || self.thread(&t).is_some_and(Thread::busy))
    }
    pub fn working_set(&self) -> std::collections::HashSet<&str> {
        let by_id: std::collections::HashMap<&str, &Thread> = self.threads.iter().map(|t| (t.id.as_str(), t)).collect();
        let mut stack: Vec<&str> = self.settling.iter().map(String::as_str).chain(self.threads.iter().filter(|t| t.busy()).map(|t| t.id.as_str())).collect();
        let mut set = std::collections::HashSet::new();
        while let Some(id) = stack.pop() {
            if set.insert(id)
                && let Some(t) = by_id.get(id)
            {
                stack.extend(t.parent.as_deref().into_iter().chain(t.captain.as_ref().and_then(|c| c.home.as_deref())));
            }
        }
        set
    }
    pub fn descendants(&self, id: &str) -> Vec<String> {
        let mut out = vec![];
        let mut stack = vec![id.to_string()];
        while let Some(cur) = stack.pop() {
            let found: Vec<String> = self.crew(&cur).map(|c| c.id.clone()).collect();
            out.extend(found.iter().cloned());
            stack.extend(found);
        }
        out
    }
}

/// The key stores, Leo's own data and `more`, minus the folder `own`: walls a fix runs behind, and
/// what a phone is never shown even from a thread whose folder holds them.
pub(crate) fn private_paths(data: &std::path::Path, own: &std::path::Path, more: Vec<std::path::PathBuf>) -> Vec<std::path::PathBuf> {
    let user = std::env::var_os("HOME").map(std::path::PathBuf::from);
    let secrets = user.iter().flat_map(|home| SECRETS.map(|name| home.join(name)));
    let keep = [own.to_path_buf()];
    let mut walls = vec![];
    for wall in secrets.chain([data.to_path_buf(), data.with_extension(CHATS)]).chain(more).filter(|p| p.exists()) {
        carve(wall.canonicalize().unwrap_or(wall), &keep, &mut walls);
    }
    walls
}

fn carve(wall: std::path::PathBuf, keep: &[std::path::PathBuf], walls: &mut Vec<std::path::PathBuf>) {
    if keep.contains(&wall) {
    } else if !keep.iter().any(|k| k.starts_with(&wall)) {
        walls.push(wall);
    } else {
        for entry in std::fs::read_dir(&wall).into_iter().flatten().flatten() {
            carve(entry.path(), keep, walls);
        }
    }
}

/// Credentials under the home folder. A fix has no internet, but what it reads could end up in the commit the person pushes.
pub(crate) const SECRETS: [&str; 17] = [
    ".ssh", ".aws", ".gnupg", ".azure", ".kube", ".docker/config.json", ".config/gcloud", ".config/gh", ".netrc", ".git-credentials",
    ".npmrc", ".cargo/credentials.toml", ".codex/auth.json", ".copilot", ".claude/.credentials.json", ".gemini", "Library/Keychains",
];

pub(crate) fn login_files(home: &std::path::Path) -> Vec<std::path::PathBuf> {
    let named = SECRETS.map(|name| home.join(name));
    let linked = named.iter().filter_map(|path| path.canonicalize().ok().filter(|real| real != path)).collect::<Vec<_>>();
    named.into_iter().chain(linked).collect()
}

pub(crate) fn git_entry(dir: &std::path::Path) -> Option<std::path::PathBuf> {
    dir.ancestors().map(|a| a.join(".git")).find(|g| g.exists())
}

pub(crate) fn git_common_dir(dir: &std::path::Path) -> Option<std::path::PathBuf> {
    let git = git_entry(dir)?;
    if git.is_dir() {
        return Some(git);
    }
    let link = std::fs::read_to_string(&git).ok()?;
    let at = git.parent()?.join(link.strip_prefix("gitdir:")?.trim());
    Some(match std::fs::read_to_string(at.join("commondir")) {
        Ok(common) => at.join(common.trim()),
        Err(_) => at,
    })
}

fn transcript_slug(path: &std::path::Path) -> String {
    path.to_string_lossy().chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '-' }).collect()
}

/// "Agent Bee" from the stored "bee"; empty stays empty.
pub fn call_sign(name: &str) -> String {
    let mut chars = name.chars();
    chars.next().map_or_else(String::new, |first| format!("Agent {}{}", first.to_uppercase(), chars.as_str()))
}

pub const NAMES: &[&str] = &[
    "octopus",
    "turtle",
    "bee",
    "whale",
    "penguin",
    "snail",
    "dragon",
    "pig",
    "rabbit",
    "wolf",
    "dolphin",
    "frog",
    "panda",
    "koala",
    "tiger",
    "elephant",
    "snake",
    "ladybug",
    "camel",
    "monkey",
    "cat",
    "dog",
    "crocodile",
    "fish",
    "ant",
    "blowfish",
    "leopard",
    "sheep",
    "bear",
    "hamster",
    "fox",
    "owl",
    "lion",
    "raccoon",
    "hedgehog",
    "duck",
    "crab",
    "jellyfish",
    "bat",
    "cow",
    "axolotl",
    "deer",
    "shark",
    "zebra",
    "mouse",
    "parrot",
    "sloth",
    "flamingo",
    "giraffe",
    "ghost",
    "lobster",
    "moose",
    "cactus",
    "seahorse",
    "walrus",
    "robot",
    "toucan",
    "hippo",
    "mushroom",
    "gecko",
    "pelican",
    "wizard",
    "badger",
    "chameleon",
    "pumpkin",
    "narwhal",
    "beaver",
    "alien",
    "butterfly",
    "meerkat",
    "snowman",
    "squirrel",
    "peacock",
    "knight",
    "alpaca",
    "scorpion",
    "cloud",
    "puffin",
    "gorilla",
    "slime",
    "swan",
    "bison",
    "astronaut",
    "lemur",
    "ostrich",
    "teapot",
    "rhino",
    "comet",
    "skunk",
    "ninja",
    "manatee",
    "acorn",
    "boar",
    "volcano",
    "goose",
    "pineapple",
];

fn is_open(st: &State, t: &Thread) -> bool {
    !t.archived && !st.project(&t.project).is_some_and(|p| p.archived)
}

pub fn pick_name(st: &State, project: &str) -> String {
    let mut counts = vec![0usize; NAMES.len()];
    let mut used_in_project = std::collections::HashSet::new();
    for t in &st.threads {
        if t.project == project {
            used_in_project.insert(t.name.as_str());
        }
        if is_open(st, t)
            && let Some(base) = t.name.split(' ').next()
            && let Some(idx) = NAMES.iter().position(|n| *n == base)
        {
            counts[idx] += 1;
        }
    }
    let min = counts.iter().copied().min().unwrap_or(0);
    let animal = NAMES
        .iter()
        .zip(counts)
        .find(|(_, count)| *count == min)
        .map_or(NAMES[0], |(name, _)| *name);
    if !used_in_project.contains(animal) {
        return animal.to_string();
    }
    (2..)
        .map(|n| format!("{animal} {n}"))
        .find(|name| !used_in_project.contains(name.as_str()))
        .unwrap_or_else(|| format!("{animal} {}", used_in_project.len() + 1))
}

pub fn truncate(s: &str, max: usize) -> String {
    if s.len() <= max {
        return s.to_string();
    }
    let mut end = max;
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}\n… truncated {} bytes", &s[..end], s.len() - end)
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_settings_page_changes_only_what_it_touched() {
        let before = Settings::default();
        let phone = Settings { autonomous: !before.autonomous, ..before.clone() };
        let page = Settings { settle_days: 7, ..before.clone() };
        assert_eq!(page.onto(&before, phone.clone()), Settings { settle_days: 7, ..phone });
    }

    #[test]
    fn only_a_github_issue_is_closed_by_its_pull_request() {
        let core = crate::core::tests::TestDir::new().core();
        let id = core.new_thread("", crate::state::Provider::Claude, "default", None);
        let closes = |url: &str, pull, ticket: &str| {
            core.edit(&id, |t| t.harness.from = Some(BranchFrom { name: "x".into(), pull, fork: false, url: url.into(), ticket: ticket.into() }));
            core.lock().thread(&id).unwrap().closes()
        };
        assert_eq!(closes("https://github.com/a/b/issues/31", None, "").as_deref(), Some("https://github.com/a/b/issues/31"));
        assert_eq!(closes("https://github.com/a/b/pull/31", Some(31), ""), None);
        assert_eq!(closes("https://linear.app/a/issue/ENG-31", None, "ENG-31"), None);
    }

    #[test]
    fn projects_of_several_repos_get_their_own_blocks_until_every_stack_is_used() {
        let main = |id: usize| Project { id: id.to_string(), holds_repos: true, ..Default::default() };
        let mut st = State { projects: (0..STACKS).map(main).collect(), ..Default::default() };
        st.projects[4].stack = Some(0);
        st.projects.push(Project { id: "plain".into(), ..Default::default() });
        st.give_stacks();
        let given: std::collections::HashSet<_> = st.projects.iter().filter_map(Project::blocks).collect();
        assert_eq!((given.len(), st.projects[4].blocks(), st.projects[STACKS].blocks()), (STACKS, Some(0), None));
        let before: Vec<_> = st.projects.iter().map(|p| p.stack).collect();
        st.projects.remove(7);
        st.projects.push(main(99));
        st.give_stacks();
        assert_eq!(st.projects.last().unwrap().stack, before[7], "the stack that was freed is given again");
        st.projects.push(main(100));
        st.give_stacks();
        assert!(st.projects.last().unwrap().stack.is_some());
        st.projects[0].icon.letters = "AB".into();
        assert_eq!(st.projects[0].blocks(), None, "a chosen icon wins");
    }

    #[test]
    fn a_project_tile_takes_two_letters_from_its_name() {
        for (name, letters) in [
            ("leo-code", "LC"), ("campus", "CA"), ("courseNotes", "CN"), ("my_big.app", "MB"), ("HTTPServer", "HT"), ("x", "X"),
            ("Charlton's app", "CA"), ("  - ", "?"), ("straße", "ST"), ("2048 game", "2G"),
        ] {
            assert_eq!(project_letters(name), letters, "{name}");
        }
        let mut project = Project { id: "p1".into(), name: "leo-code".into(), ..Default::default() };
        assert_eq!(project.tile(), ("LC".into(), project_tint("p1")));
        assert!(!serde_json::to_string(&project).unwrap().contains("icon"), "an automatic icon leaves the file as it was");
        project.icon = Icon { letters: "Z".into(), tint: Some(200), picture: 0 };
        assert_eq!(project.tile(), ("Z".into(), project_tint("p1")), "a color this version does not know falls back");
    }

    #[test]
    fn effort_labels_accept_any_saved_text() {
        for (effort, label) in [("high", "High"), ("xhigh", "Extra High"), ("", ""), ("élevé", "Élevé")] {
            assert_eq!(super::effort_label(effort), label);
        }
    }

    #[test]
    fn a_finished_sub_agent_takes_its_running_children_with_it() {
        use super::{Helper, HelperStatus};
        let mut t: super::Thread = serde_json::from_value(serde_json::json!({"id": "t", "project": "p", "title": "t", "provider": "claude", "model": "default", "status": "Idle"})).unwrap();
        let helper = |id: &str, name: &str, parent: Option<&str>| Helper { id: id.into(), name: name.into(), parent: parent.map(Into::into), ..Default::default() };
        t.see_helper(helper("shell", "", None), Some(HelperStatus::Done));
        t.see_helper(helper("flow", "review", None), Some(HelperStatus::Running));
        t.see_helper(helper("flow/1", "first", Some("flow")), Some(HelperStatus::Running));
        t.see_helper(helper("flow", "", None), Some(HelperStatus::Failed));
        t.see_helper(helper("solo", "second", None), None);
        t.stop_helpers();
        let seen: Vec<_> = t.helpers.iter().map(|h| (h.name.as_str(), h.status)).collect();
        assert_eq!(seen, [("review", HelperStatus::Failed), ("first", HelperStatus::Failed), ("second", HelperStatus::Stopped)]);
        t.see_helper(helper("flow/2", "late", Some("flow")), Some(HelperStatus::Running));
        t.see_helper(helper("flow/1", "", Some("flow")), Some(HelperStatus::Stopped));
        assert_eq!((t.helpers[3].status, t.helpers[1].status), (HelperStatus::Failed, HelperStatus::Failed));
        for n in 0..super::HELPERS_KEPT {
            t.see_helper(helper(&format!("n{n}"), "more", None), Some(HelperStatus::Running));
        }
        assert_eq!(t.helpers.len(), super::HELPERS_KEPT);
        assert!(t.helpers.iter().all(|h| h.status == HelperStatus::Running), "finished groups make room first");
    }

    #[test]
    fn a_thread_may_ask_more_than_the_default_but_only_an_ordinary_one_may_ask_less() {
        use super::{Overrides, State, Thread};
        let project = |id: &str| serde_json::from_value(serde_json::json!({"id": id, "name": id, "path": "/tmp"})).unwrap();
        let thread = |id: &str, parent: Option<&str>| -> Thread {
            serde_json::from_value(serde_json::json!({"id": id, "project": "p", "parent": parent, "title": id, "provider": "claude", "model": "default", "status": "Idle"})).unwrap()
        };
        let mut st = State { projects: vec![project("p"), project("asks")], ..Default::default() };
        st.threads = vec![thread("own", None), thread("worker", Some("own")), thread("below", Some("worker"))];
        type Kind = (&'static str, fn(&mut Thread));
        let kinds: [Kind; 5] = [
            ("walled", |t| t.walled = true),
            ("captain", |t| t.captain = Some(Default::default())),
            ("fixing", |t| t.harness.pull.fixing = Some(Default::default())),
            ("fork", |t| t.harness.from = Some(super::BranchFrom { name: "x".into(), pull: Some(1), fork: true, url: String::new(), ticket: String::new() })),
            ("scout", |t| t.scout = true),
        ];
        for (id, set) in kinds {
            let mut t = thread(id, None);
            set(&mut t);
            st.threads.push(t);
            let mut side = thread(&format!("{id}-side"), None);
            side.side_of = Some(id.into());
            st.threads.push(side);
        }
        let all: Vec<String> = st.threads.iter().map(|t| t.id.clone()).collect();
        let runs = |st: &State, id: &str| st.autonomous(st.thread(id).unwrap());
        for global in [true, false] {
            st.settings.autonomous = global;
            let before: Vec<bool> = all.iter().map(|id| runs(&st, id)).collect();
            st.threads.iter_mut().for_each(|t| t.approvals = Some(true));
            for (id, was) in all.iter().zip(before) {
                assert_eq!(runs(&st, id), was || id == "own", "{id} with the default at {global}");
            }
            st.threads.iter_mut().for_each(|t| t.approvals = Some(false));
            assert!(all.iter().all(|id| !runs(&st, id) && st.runs_free(id).is_none()), "every thread can be told to ask");
            st.threads.iter_mut().for_each(|t| t.approvals = None);
        }
        st.settings.autonomous = true;
        st.threads[0].approvals = Some(false);
        assert!(!runs(&st, "worker") && !runs(&st, "below") && st.may_ask("below"), "a worker asks when its lead does");

        st.settings.autonomous = false;
        st.threads[0].approvals = Some(true);
        assert!(runs(&st, "own") && !runs(&st, "worker"));
        assert_eq!(st.approval_word(&st.threads[0]), Some("Runs freely"));
        st.projects[0].overrides = Overrides { autonomous: Some(false), ..Default::default() };
        assert!(!runs(&st, "own") && st.approval_word(&st.threads[0]).is_none(), "a project that asks first always wins");
        st.projects[0].overrides = Overrides::default();
        st.threads[0].parent = Some("own".into());
        assert!(!runs(&st, "own"), "a thread that leads itself ends the search");

        let saved = serde_json::to_value(thread("plain", None)).unwrap();
        assert!(saved.get("approvals").is_none());
        assert_eq!(serde_json::from_value::<Thread>(saved).unwrap().approvals, None);
    }

    #[test]
    fn a_thread_remembers_each_session_it_held_and_since_when() {
        let json = serde_json::json!({"id": "t", "project": "p", "title": "t", "provider": "claude", "model": "default", "status": "Idle", "session": "old"});
        let mut t: super::Thread = serde_json::from_value(json).unwrap();
        assert_eq!(t.logged_sessions(), [("old".to_string(), 0)], "a thread saved before this build");
        t.hold_session("old".into(), 100);
        t.session = None;
        t.hold_session("new".into(), 200);
        t.hold_session("new".into(), 300);
        assert_eq!(t.logged_sessions(), [("old".to_string(), 0), ("new".to_string(), 195)]);
        assert_eq!(t.session.as_deref(), Some("new"));
        (t.session, t.imported, t.sessions) = (Some("chat".into()), Some("chat".into()), vec![]);
        assert!(t.logged_sessions().is_empty(), "a terminal chat's own past is not this thread's");
        for n in 0..60 {
            t.hold_session(n.to_string(), n);
        }
        assert_eq!((t.sessions.len(), t.sessions[0].0.as_str()), (50, "10"));
    }

    #[test]
    fn a_project_override_wins_an_unset_one_inherits_and_walled_threads_ignore_it() {
        use super::{Overrides, Provider, State, Thread};
        let thread = |id: &str, project: &str, parent: Option<&str>, walled: bool| -> Thread {
            serde_json::from_value(serde_json::json!({"id": id, "project": project, "parent": parent, "walled": walled, "title": id, "provider": "claude", "model": "default", "status": "Idle"})).unwrap()
        };
        let project = |id: &str| serde_json::from_value(serde_json::json!({"id": id, "name": id, "path": "/tmp"})).unwrap();
        let mut st = State { projects: vec![project("plain"), project("set")], ..Default::default() };
        st.threads = vec![thread("plain", "plain", None, false), thread("set", "set", None, false), thread("worker", "set", Some("set"), false), thread("walled", "set", Some("set"), true)];
        let runs = |st: &State, id: &str| st.autonomous(st.thread(id).unwrap());
        assert_eq!((st.model_override("set"), st.branch_prefix("set")), (None, "leo/"));
        for global in [true, false] {
            st.settings.autonomous = global;
            st.projects[1].overrides.autonomous = None;
            assert!(["plain", "set", "worker"].iter().all(|id| runs(&st, id) == global));
            assert!(!runs(&st, "walled") && st.may_ask("walled"), "a walled thread never runs freely");
            st.projects[1].overrides.autonomous = Some(!global);
            assert_eq!(["plain", "set", "worker", "walled"].map(|id| runs(&st, id)), [global, !global, !global, false]);
        }
        st.settings.autonomous = false;
        st.projects[1].overrides.autonomous = Some(true);
        assert!(!runs(&st, "walled"), "a project never loosens a walled thread");
        assert!(!st.may_ask("worker") && st.may_ask("set") && st.may_ask("walled"));

        st.settings.autonomous = true;
        assert!(st.runs_free("worker").is_some() && !st.runs_free("walled").is_some() && !st.runs_free("gone").is_some());
        st.threads[2].status = super::Status::Stopping;
        assert!(!st.runs_free("worker").is_some());
        st.threads[2].status = super::Status::Idle;
        let removed = st.projects.pop().unwrap();
        assert!(!st.runs_free("worker").is_some() && !runs(&st, "set"), "a removed project approves nothing");
        st.projects.push(removed);

        let choice = (Provider::Codex, "gpt-w".to_string(), "low".to_string());
        st.projects[1].overrides = Overrides { model: Some(choice.clone()), branch_prefix: Some("cs/".into()), ..Default::default() };
        assert_eq!((st.model_override("set"), st.model_override("plain"), st.branch_prefix("set")), (Some(&choice), None, "cs/"));
        assert_eq!(st.projects[1].overrides.count(), 2);
        st.settings.codex.enabled = false;
        assert_eq!(st.model_override("set"), None, "a provider that is off falls back to the global default");

        st.worktree_branches.insert("/r/.leo/worktrees/fox".into(), "cs/fox".into());
        assert_eq!(st.branch_of("/r/.leo/worktrees/fox"), "cs/fox");
        assert_eq!(st.branch_of("/r/.leo/worktrees/owl"), "leo/owl");
        let old: State = serde_json::from_value(serde_json::json!({"projects": [{"id": "p", "name": "p", "path": "/tmp"}], "threads": []})).unwrap();
        assert!(old.projects[0].overrides.is_empty());
        assert!(!serde_json::to_string(&old).unwrap().contains("overrides"));
        let edited = |prefix: &str| serde_json::from_value::<Overrides>(serde_json::json!({"branch_prefix": prefix})).unwrap().branch_prefix;
        assert_eq!(["-x", "a b", "", "leo", "cs"].map(edited), [None, None, None, None, Some("cs/".to_string())]);
    }

    #[test]
    fn branch_prefixes_get_a_slash_and_refuse_what_git_refuses() {
        use super::branch_prefix;
        assert_eq!(branch_prefix(""), Ok(None));
        assert_eq!(branch_prefix("leo"), Ok(None));
        for (typed, kept) in [("cs", "cs/"), ("cs/", "cs/"), ("team/cs", "team/cs/"), ("v1.2", "v1.2/")] {
            assert_eq!(branch_prefix(typed), Ok(Some(kept.to_string())), "{typed}");
        }
        for bad in ["my branch", "a..b", "a~", "a^", "a:", "a?", "a*", "a[", "a\\b", "a\tb", "/a", "a//", "a//b", "-a", ".a", "a/.b", "a.lock", "a.lock/b", "a@{b", "/"] {
            assert!(branch_prefix(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn workers_running_freely_never_stop_to_ask_but_your_own_threads_do() {
        let thread = |id: &str, parent: Option<&str>| {
            serde_json::from_value::<super::Thread>(serde_json::json!({"id": id, "project": "p", "title": id, "provider": "codex", "model": "default", "status": "Idle", "parent": parent})).unwrap()
        };
        let project = serde_json::from_value(serde_json::json!({"id": "p", "name": "p", "path": "/tmp"})).unwrap();
        let mut st = super::State { projects: vec![project], threads: vec![thread("lead", None), thread("worker", Some("lead"))], ..Default::default() };
        st.settings.autonomous = true;
        assert!(st.may_ask("lead") && !st.may_ask("worker") && !st.may_ask("gone"));
        st.settings.autonomous = false;
        assert!(st.may_ask("worker"));
    }

    use super::*;

    fn long_thread(n: usize) -> Thread {
        let mut t: Thread = serde_json::from_value(serde_json::json!({"id": "t", "name": "octopus", "project": "p", "parent": null,
            "title": "Long", "provider": "claude", "model": "default", "effort": null, "status": "Running", "session": null, "depth": 0,
            "final_text": null, "usage": {"input": 0, "cached": 0, "output": 0, "turns": 0}})).unwrap();
        t.items = (0..n).map(|i| Item {
            id: i.to_string(), kind: if i % 2 == 0 { Kind::User } else { Kind::Assistant },
            text: format!("Reply {i}.\n\n- one `x_{i}`\n- two\n\n```rust\nfn f{i}() {{}}\n```"), detail: "d".repeat(200), done: true,
            attachments: vec![], approval_generation: None, promoted_turn: None, snapshot: None, dispatch: None, diff: String::new(), pictures: vec![], running: None, peer: None,
        }).collect();
        t
    }

    #[test]
    fn copy_into_matches_a_full_clone_after_any_edit() {
        let mut live = long_thread(6);
        let mut copy = live.clone();
        live.items[5].text.push_str(" streamed");
        live.items[1].kind = Kind::Approval { request: "r".into(), answer: Some(true) };
        live.items.push(Item { id: "new".into(), ..live.items[0].clone() });
        live.title = "Renamed".into();
        live.copy_into(&mut copy);
        assert_eq!(copy.items, live.items);
        assert_eq!(copy.title, "Renamed");
        live.items.truncate(2);
        live.copy_into(&mut copy);
        assert_eq!(copy.items, live.items);
        assert_eq!(live.items.len(), 2, "the live thread keeps its items");
    }

    #[test]
    #[ignore]
    fn bench_open_thread_refresh() {
        let mut live = long_thread(3000);
        let mut copy = live.clone();
        let runs = 200;
        let start = std::time::Instant::now();
        for i in 0..runs {
            live.items[2999].text.push_str(&i.to_string());
            copy = std::hint::black_box(live.clone());
        }
        let clone = start.elapsed() / runs;
        let start = std::time::Instant::now();
        for i in 0..runs {
            live.items[2999].text.push_str(&i.to_string());
            live.copy_into(&mut copy);
        }
        let incremental = start.elapsed() / runs;
        println!("BENCH refresh 3000-item thread after one delta: full clone {clone:?}, copy_into {incremental:?}");
    }

    fn stub_thread(id: &str, project: &str, name: String, status: Status, archived: bool) -> Thread {
        Thread {
            served_models: vec![],
            copilot_account: None,
            interactive_turn: None,
            id: id.into(),
            name,
            project: project.into(),
            parent: None,
            title: String::new(),
            provider: Provider::Codex,
            model: "default".into(),
            effort: None,
            options: Default::default(),
            auto: false,
            cwd: None,
            worktree_pending: false,
            worktree_base: None,
            tier: None,
            status,
            session: None,
            imported: None,
            left: None,
            depth: 0,
            final_text: None,
            last_turn_stopped: false,
            read_turn: 0,
            read_to: None,
            turn_ms: 0,
            usage: Default::default(),
            turn: 0,
            archived,
            later: vec![],
            queue: vec![],
            queue_images: vec![],
            settled: false, snooze: None, folder: None, asked_at: 0, kept: false, settled_pull: 0, merged: false, pinned: false, place: 0,
            muted: false,
            unread: false,
            last_active: 0,
            context_tokens: 0,
            context_window: 0,
            context: Default::default(),
            touched_paths: vec![],
            change_trees: Default::default(),
            scout: false,
            connectors: false,
            walled: false,
            captain: None,
            ask_push: false,
            approvals: None,
            sessions: vec![],
            routed_note: None,
            tried_providers: Vec::new(),
            overload: Default::default(),
            resume_at: None,
            resume_text: None,
            handoff: None,
            inherited: None,
            recall: None, project_note: None, rebrief: None,
            pair: None,
            side_of: None,
            harness: Default::default(),
            helpers: Default::default(),
            rev: 0,
            items: vec![],
            loaded: true,
            touched: None,
        }
    }

    #[test]
    fn names_are_unique_per_project() {
        let mut st = State::default();
        for i in 0..NAMES.len() + 2 {
            let name = pick_name(&st, "p");
            assert!(!st.threads.iter().any(|t| t.name == name), "duplicate {name} at {i}");
            st.threads.push(stub_thread(&i.to_string(), "p", name, Status::Idle, false));
        }
        assert_eq!(pick_name(&st, "other"), NAMES[2]);
    }

    #[test]
    fn two_projects_get_distinct_animals() {
        let mut st = State::default();
        let first = pick_name(&st, "a");
        st.threads.push(stub_thread("1", "a", first.clone(), Status::Idle, false));
        let second = pick_name(&st, "b");
        st.threads.push(stub_thread("2", "b", second.clone(), Status::Running, false));
        let third = pick_name(&st, "a");
        assert_eq!((first.as_str(), second.as_str(), third.as_str()), (NAMES[0], NAMES[1], NAMES[2]));
    }

    #[test]
    fn settled_and_archived_threads_free_their_animal() {
        let project = |id: &str, archived: bool| Project {
            id: id.into(),
            name: id.into(),
            path: "/tmp".into(),
            archived,
            setup: String::new(), cleanup: String::new(),
            scripts: vec![],
            checks: Default::default(),
            muted: false,
            overrides: Default::default(),
            parent: None,
            holds_repos: false, closed_with_main: false, icon: Default::default(), stack: None,
        };
        let mut st = State { projects: vec![project("a", false), project("b", false), project("closed", true)], ..Default::default() };
        st.threads.push(stub_thread("1", "a", NAMES[0].into(), Status::Idle, true));
        st.threads.push(stub_thread("2", "closed", NAMES[1].into(), Status::Idle, false));
        st.threads.push(stub_thread("3", "a", NAMES[2].into(), Status::Failed, false));
        assert_eq!(pick_name(&st, "b"), NAMES[0]);
        assert_eq!(pick_name(&st, "a"), format!("{} 2", NAMES[0]));
        st.threads.push(stub_thread("4", "b", NAMES[0].into(), Status::Idle, false));
        assert_eq!(pick_name(&st, "b"), NAMES[1]);
        st.threads.push(stub_thread("5", "a", NAMES[1].into(), Status::Cancelled, false));
        assert_eq!(pick_name(&st, "b"), NAMES[3]);
    }

    #[test]
    fn more_threads_than_animals_repeats_least_used_with_numbering() {
        let mut st = State::default();
        for (i, expected) in NAMES.iter().enumerate() {
            let name = pick_name(&st, "a");
            assert_eq!(name, *expected);
            st.threads.push(stub_thread(&i.to_string(), "a", name, Status::Idle, false));
        }
        assert_eq!(pick_name(&st, "a"), format!("{} 2", NAMES[0]));
        let repeated = pick_name(&st, "a");
        st.threads.push(stub_thread("r1", "a", repeated, Status::Idle, false));
        assert_eq!(pick_name(&st, "a"), format!("{} 2", NAMES[1]));
        assert_eq!(pick_name(&st, "b"), NAMES[1]);
        st.threads.push(stub_thread("r2", "b", pick_name(&st, "b"), Status::Idle, false));
        assert_eq!(pick_name(&st, "a"), format!("{} 2", NAMES[2]));
    }

    #[test]
    fn usage_with_workers_sums_descendants() {
        let mut st = State::default();
        for (id, parent, n) in [("lead", None, 1), ("w1", Some("lead"), 10), ("w2", Some("w1"), 100), ("other", None, 1000)] {
            st.threads.push(Thread {
                served_models: vec![],
                copilot_account: None,
                interactive_turn: None,
                id: id.into(),
                name: String::new(),
                project: "p".into(),
                parent: parent.map(str::to_string),
                title: String::new(),
                provider: Provider::Codex,
                model: "default".into(),
                effort: None,
                options: Default::default(),
                auto: false,
                cwd: None,
                worktree_pending: false,
                worktree_base: None,
                tier: None,
                status: Status::Idle,
                session: None,
                imported: None,
                left: None,
                depth: 0,
                final_text: None,
                last_turn_stopped: false,
                read_turn: 0,
                read_to: None,
                turn_ms: 0,
                usage: Usage { input: n, claude_cache_writes: n - 1, cached: n * 2, output: n * 3, turns: 1, ..Default::default() },
                turn: 0,
                archived: false,
                later: vec![],
                queue: vec![],
                queue_images: vec![],
                settled: false, snooze: None, folder: None, asked_at: 0, kept: false, settled_pull: 0, merged: false, pinned: false, place: 0,
                muted: false,
                unread: false,
                last_active: 0,
                context_tokens: 0,
                context_window: 0,
                context: Default::default(),
                touched_paths: vec![],
                change_trees: Default::default(),
                scout: false,
                connectors: false,
                walled: false,
                captain: None,
                ask_push: false,
                approvals: None,
                sessions: vec![],
                routed_note: None,
                tried_providers: Vec::new(),
                overload: Default::default(),
                resume_at: None,
                resume_text: None,
                handoff: None,
                inherited: None,
                recall: None, project_note: None, rebrief: None,
                pair: None,
                side_of: None,
                harness: Default::default(),
                helpers: Default::default(),
                rev: 0,
                items: vec![],
                loaded: true,
                touched: None,
            });
        }
        let u = st.usage_with_workers("lead");
        assert_eq!(u.claude_cache_writes, 108);
        assert_eq!((u.input, u.cached, u.output, u.turns), (111, 222, 333, 3));
        assert_eq!(st.usage_with_workers("w2").input, 100);
        assert_eq!(st.usage_with_workers("gone").input, 0);
    }

    #[test]
    fn codex_totals_add_only_their_growth() {
        let mut u = Usage { input: 5, ..Default::default() }; // earlier Claude usage on the same thread
        u.add_cumulative([100, 20, 30]);
        u.add_cumulative([150, 30, 40]);
        assert_eq!((u.input, u.cached, u.output), (155, 30, 40));
        u.seen = [0; 3]; // Codex started a new session
        u.add_cumulative([10, 0, 5]);
        assert_eq!((u.input, u.cached, u.output), (165, 30, 45));
        u.add_cumulative([4, 0, 2]); // totals fell without a reset: count them as new
        assert_eq!((u.input, u.output), (169, 47));
    }

    #[test]
    fn provider_order_normalizes_and_computes_fallbacks() {
        let mut s = Settings { provider_order: vec![Provider::Agy, Provider::Agy, Provider::Codex], ..Settings::default() };
        s.agy.enabled = true;
        assert_eq!(s.normalized_order(), vec![Provider::Agy, Provider::Codex, Provider::Claude, Provider::Copilot]);
        assert_eq!(s.fallback_providers(Provider::Agy, &[]), vec![Provider::Codex, Provider::Claude]);
        s.codex.enabled = false;
        assert_eq!(s.fallback_providers(Provider::Agy, &[]), vec![Provider::Claude]);
        assert_eq!(s.fallback_providers(Provider::Agy, &[Provider::Claude]), Vec::<Provider>::new());
        s.model = "claude-opus-5-5".into();
        s.claude.enabled = false;
        assert_eq!(s.provider(), Provider::Agy);
    }

    #[test]
    fn truncate_respects_char_boundary() {
        let s = "ééé";
        let t = truncate(s, 3);
        assert!(t.starts_with('é'));
        assert!(t.contains("truncated"));
        assert_eq!(truncate("abc", 10), "abc");
    }
}
