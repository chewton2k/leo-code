//! Persistent per-project memory, swarm blackboard and outcome-based routing (Ruflo-inspired).
//! Pure Rust, zero external dependencies, bounded size and sub-millisecond lexical/trigram search.

use crate::store::Store;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::ops::Range;
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

pub const NAMESPACES: [&str; 5] = ["patterns", "decisions", "failures", "tasks", "swarm"];
pub const RULE_NAMESPACES: [&str; 3] = ["patterns", "decisions", "failures"];
pub const DEFAULT_NAMESPACE: &str = "patterns";
const MAX_ENTRIES: usize = 500;
const MAX_TRAJECTORIES: usize = 300;
const MAX_RULE_CHARS: usize = 240;
const MAX_RULE_LINES: usize = 4;
const MAX_KEY_LEN: usize = 120;
const MAX_VALUE_CHARS: usize = 2_000;
const MAX_TAGS: usize = 8;
const MAX_TAG_LEN: usize = 32;
const SWARM_TTL_SECS: i64 = 86_400;
const SCHEMA_VERSION: u32 = 1;
const NOTE_CHARS: usize = 280;
const BLOCK: usize = 8;
const RECENT: usize = 16;
const VIEW_LINES: usize = 60;
const RECALL_HITS: usize = 20;
pub(crate) const HINTS_HEADER: &str = "Project memory (from prior runs; verify before relying on it):";

const STOP: &[&str] = &[
    "the", "and", "for", "with", "that", "this", "from", "into", "are", "was", "were", "have", "has", "had",
    "you", "your", "not", "but", "can", "will", "would", "should", "could", "what", "when", "where", "which",
    "how", "why", "who", "then", "than", "them", "they", "its", "our", "also", "just", "like", "need", "want",
    "please", "make", "use", "using", "used", "add", "fix", "get", "set", "all", "any", "out", "via", "per",
    "file", "code", "update", "change", "check", "run",
];

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Entry {
    pub namespace: String,
    pub key: String,
    pub value: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
    /// Lead thread ID for ephemeral `swarm` entries; empty for project-wide namespaces.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub scope: String,
    #[serde(default)]
    pub pin: bool,
    #[serde(default)]
    pub hits: u32,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Trajectory {
    pub task: String,
    pub tier: String,
    pub provider: String,
    pub ok: bool,
    #[serde(default)]
    pub spiked: bool,
    #[serde(default)]
    pub confidence_first: Option<u32>,
    #[serde(default)]
    pub confidence_last: Option<u32>,
    #[serde(default)]
    pub duration_ms: u64,
    #[serde(default)]
    pub tokens_in: u64,
    #[serde(default)]
    pub tokens_cached: u64,
    #[serde(default)]
    pub tokens_out: u64,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub touched: Vec<String>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub failure: String,
    pub ts: i64,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub worker: String,
    /// The lead's check of the result; None until it reports one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub passed: Option<bool>,
}

impl Trajectory {
    fn failed(&self) -> bool {
        !self.ok || self.spiked || self.passed == Some(false)
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Hit {
    pub namespace: String,
    pub key: String,
    pub value: String,
    pub tags: Vec<String>,
    pub pin: bool,
    pub score: f32,
    pub updated_at: i64,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Stats {
    pub entries: usize,
    pub pinned: usize,
    pub swarm: usize,
    pub trajectories: usize,
    pub ok_rate_pct: Option<u32>,
    pub by_namespace: HashMap<String, usize>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct InspectRow {
    pub project_id: String,
    pub project_name: String,
    pub namespace: String,
    pub key: String,
    pub value: String,
    pub scope: String,
    pub pin: bool,
    pub hits: u32,
    pub updated_at: i64,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Advice {
    pub tier: String,
    pub direction: String,
    pub reason: String,
    pub samples: usize,
}

#[derive(Default, Serialize, Deserialize)]
struct ProjectMemory {
    #[serde(default)]
    version: u32,
    #[serde(default)]
    entries: Vec<Entry>,
    #[serde(default)]
    trajectories: Vec<Trajectory>,
}

#[derive(Default, Serialize, Deserialize)]
struct Journal {
    #[serde(default)]
    notes: Vec<String>,
    #[serde(default)]
    summaries: BTreeMap<String, String>,
}

fn span(lo: usize, size: usize) -> String {
    format!("{}-{}", lo + 1, lo + size)
}

fn parse_span(text: &str, notes: usize) -> Result<(usize, usize), String> {
    let parsed = text.trim().trim_start_matches('#').split_once('-').and_then(|(a, b)| Some((a.parse::<usize>().ok()?.checked_sub(1)?, b.parse::<usize>().ok()?)));
    parsed
        .and_then(|(lo, hi)| Some((lo, hi.checked_sub(lo).filter(|_| hi <= notes)?)))
        .filter(|&(lo, size)| size % BLOCK == 0 && (size / BLOCK).is_power_of_two() && lo % size == 0)
        .ok_or_else(|| format!("{text:?} is not a summary span; use one leo gave you, such as 1-8"))
}

fn one_line(text: &str) -> Result<String, String> {
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if text.is_empty() || text.chars().count() > NOTE_CHARS {
        return Err(format!("write one line of 1 to {NOTE_CHARS} characters"));
    }
    if looks_secret(&text) {
        return Err("refused to store content that looks like a secret or private key".into());
    }
    Ok(text)
}

impl Journal {
    fn summary(&self, lo: usize, size: usize) -> Option<&String> {
        self.summaries.get(&span(lo, size))
    }

    fn raw(&self, lo: usize, hi: usize) -> impl Iterator<Item = String> + '_ {
        (lo..hi).map(|i| format!("#{} {}", i + 1, self.notes[i]))
    }

    fn parts(&self, lo: usize, size: usize) -> Vec<String> {
        if size == BLOCK {
            return self.raw(lo, lo + size).collect();
        }
        let half = size / 2;
        [lo, lo + half].map(|lo| match self.summary(lo, half) {
            Some(text) => format!("#{}: {text}", span(lo, half)),
            None => format!("#{}: (no summary yet; zoom into it)", span(lo, half)),
        }).into()
    }

    fn due(&self) -> Option<serde_json::Value> {
        let n = self.notes.len();
        let (lo, size) = std::iter::successors(Some(BLOCK), |size| Some(size * 2))
            .take_while(|size| *size <= n)
            .flat_map(|size| (0..=n - size).step_by(size).map(move |lo| (lo, size)))
            .find(|&(lo, size)| {
                let half = size / 2;
                self.summary(lo, size).is_none() && (size == BLOCK || self.summary(lo, half).is_some() && self.summary(lo + half, half).is_some())
            })?;
        Some(serde_json::json!({"span": span(lo, size), "lines": self.parts(lo, size)}))
    }

    fn view(&self) -> Vec<String> {
        let n = self.notes.len();
        let older = n.saturating_sub(RECENT) / BLOCK * BLOCK;
        let (mut lo, mut lines) = (0, vec![]);
        while lo < older {
            let widest = std::iter::successors(Some(BLOCK), |size| Some(size * 2))
                .take_while(|size| lo % size == 0 && lo + size <= older)
                .filter(|&size| self.summary(lo, size).is_some())
                .last();
            match widest {
                Some(size) => lines.push(format!("#{}: {}", span(lo, size), self.summaries[&span(lo, size)])),
                None => lines.extend(self.raw(lo, lo + BLOCK)),
            }
            lo += widest.unwrap_or(BLOCK);
        }
        let recent: Vec<String> = self.raw(older, n).collect();
        let mut excess = lines.len().saturating_sub(VIEW_LINES - recent.len());
        if excess > 0 {
            lines.retain(|line| {
                let cut = excess > 0 && !line.split(' ').next().is_some_and(|head| head.ends_with(':'));
                excess -= usize::from(cut);
                !cut
            });
            lines.drain(..excess.min(lines.len()));
            lines.insert(0, "(older lines not shown; search them with recall)".into());
        }
        lines.extend(recent);
        lines
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RuleDraft {
    pub namespace: String,
    pub key: String,
    pub rule: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RuleError {
    Secret,
    Invalid(String),
    Conflict { existing: String },
}

pub fn detect_correction(text: &str) -> Option<RuleDraft> {
    let raw = text.trim();
    if raw.is_empty()
        || raw.starts_with('/')
        || raw.contains("<!--")
        || raw.ends_with('?')
        || raw.chars().count() > MAX_RULE_CHARS
        || raw.lines().count() > MAX_RULE_LINES
    {
        return None;
    }
    let normalized = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    if normalized.ends_with('?') {
        return None;
    }
    let lower = normalized.to_lowercase();
    const QUESTION_OPENERS: &[&str] = &[
        "can you ", "could you ", "would you ", "will you ", "should we ", "should i ",
        "do you ", "is there ", "are there ", "what ", "why ", "how ", "when ", "where ",
        "maybe ", "i think ",
    ];
    if QUESTION_OPENERS.iter().any(|p| lower.starts_with(p)) {
        return None;
    }
    let (body, stripped_no) = strip_opener(&normalized);
    let body_lower = body.to_lowercase();
    let replaces = stripped_no
        && (body_lower.starts_with("use ") || [", not ", " never ", " rather than "].iter().any(|p| body_lower.contains(p)));
    let matched = if let Some(rest) = strip_any_prefix(&body_lower, &["don't ", "dont ", "do not "]) {
        const SOFT: &[&str] = &["worry", "mind", "bother", "forget"];
        let trimmed_end = rest.trim_end_matches(['.', '!']);
        !trimmed_end.is_empty() && rest.split_whitespace().count() >= 2 && !SOFT.iter().any(|s| trimmed_end == *s || trimmed_end == format!("{s} about it"))
    } else if body_lower.starts_with("never ") || body_lower.starts_with("always ") {
        body.split_whitespace().count() >= 3
    } else if let Some(rest) = body_lower.strip_prefix("not ") {
        const NOT_PLAIN: &[&str] = &[
            "sure", "yet", "really", "now", "quite", "working", "showing", "compiling",
            "passing", "failing", "loading", "bad", "good", "great", "needed", "necessary",
            "possible", "able", "ready", "found", "there", "here", "that", "this", "what",
            "why", "how",
        ];
        let first = rest.split_whitespace().next().unwrap_or("").trim_end_matches([',', '.', '!']);
        let has_contrast = body_lower.contains(',') || body_lower.contains(" instead");
        let words = rest.split_whitespace().count();
        words >= 2 && !NOT_PLAIN.contains(&first) && (has_contrast || (!rest.starts_with("a ") && !rest.starts_with("an ") && !rest.starts_with("the ")))
    } else {
        replaces || has_instead_directive(&body_lower)
    };
    if !matched {
        return None;
    }
    let rule = format_rule(body)?;
    if rule.chars().count() < 8 {
        return None;
    }
    let key = slugify_rule_key(&rule);
    Some(RuleDraft { namespace: DEFAULT_NAMESPACE.into(), key, rule })
}

fn strip_any_prefix<'a>(s: &'a str, prefixes: &[&str]) -> Option<&'a str> {
    prefixes.iter().find_map(|p| s.strip_prefix(p))
}

fn strip_opener(s: &str) -> (&str, bool) {
    let mut cur = s.trim_start_matches(['"', '\'']).trim();
    let lower = cur.to_lowercase();
    for p in ["actually, ", "actually ", "wait, ", "hey, ", "sorry, ", "sorry ", "please ", "from now on, ", "from now on ", "in this repo, ", "in this project, "] {
        if let Some(rest) = lower.starts_with(p).then(|| cur.get(p.len()..)).flatten() {
            cur = rest.trim();
            break;
        }
    }
    let lower = cur.to_lowercase();
    for p in ["no, ", "no — ", "no - ", "no. ", "no! "] {
        if let Some(rest) = lower.starts_with(p).then(|| cur.get(p.len()..)).flatten() {
            return (rest.trim(), true);
        }
    }
    (cur, false)
}

fn has_instead_directive(lower: &str) -> bool {
    let Some(idx) = lower.find(" instead") else { return false };
    let after = &lower[idx + " instead".len()..];
    let boundary = after.is_empty() || after.starts_with(['.', '!', ',', ';', ' ']);
    boundary && idx >= 3
}

fn format_rule(body: &str) -> Option<String> {
    let mut rule = body.trim().trim_end_matches(['"', '\'']).trim().to_string();
    if rule.is_empty() {
        return None;
    }
    if let Some(first) = rule.chars().next() {
        let up: String = first.to_uppercase().collect();
        rule = format!("{up}{}", &rule[first.len_utf8()..]);
    }
    if !rule.ends_with(['.', '!', ')', '`']) {
        rule.push('.');
    }
    Some(clip_chars(&rule, MAX_VALUE_CHARS))
}

fn slugify_rule_key(rule: &str) -> String {
    const EXTRA_STOP: &[&str] = &["dont", "never", "always", "instead", "bare", "only", "must", "keep", "put", "call", "pass"];
    let mut parts: Vec<String> = Vec::new();
    for tok in tokenize(rule) {
        if EXTRA_STOP.contains(&tok.as_str()) || parts.contains(&tok) {
            continue;
        }
        parts.push(tok);
        if parts.len() == 4 {
            break;
        }
    }
    if parts.is_empty() {
        return "project-rule".into();
    }
    let slug = parts.join("-");
    clip_chars(&slug, 40)
}

#[derive(Default)]
struct MemoryState {
    projects: HashMap<String, ProjectMemory>,
    journals: HashMap<String, Journal>,
    dirty_hits: std::collections::HashSet<String>,
}

/// Owned by `Core`; loads each project's memory lazily and persists through `Store`.
#[derive(Default)]
pub(crate) struct Memory {
    state: Mutex<MemoryState>,
}

fn now_secs() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64)
}

pub fn normalize_namespace(ns: Option<&str>) -> Result<&'static str, String> {
    let raw = ns.unwrap_or(DEFAULT_NAMESPACE).trim().to_lowercase();
    let ns = if raw.is_empty() { DEFAULT_NAMESPACE } else { raw.as_str() };
    NAMESPACES.iter().copied().find(|n| *n == ns).ok_or_else(|| {
        format!("unknown namespace {ns:?}; expected one of: {}", NAMESPACES.join(", "))
    })
}

/// Reject values carrying high-confidence secret patterns so credentials never persist in memory.
pub fn looks_secret(text: &str) -> bool {
    const PREFIXES: &[&str] = &[
        "-----BEGIN RSA PRIVATE KEY-----",
        "-----BEGIN OPENSSH PRIVATE KEY-----",
        "-----BEGIN EC PRIVATE KEY-----",
        "-----BEGIN PRIVATE KEY-----",
        "-----BEGIN PGP PRIVATE KEY-----",
        "AKIA",
        "ghp_",
        "gho_",
        "ghs_",
        "ghr_",
        "github_pat_",
        "xoxb-",
        "xoxp-",
        "xoxa-",
        "AIza",
        "sk-ant-",
        "sk-proj-",
    ];
    if PREFIXES.iter().any(|p| text.contains(p)) {
        return true;
    }
    // Generic `sk-...` tokens (OpenAI/Anthropic-style, at least 24 chars after prefix).
    text.split(|c: char| !c.is_ascii_alphanumeric() && !matches!(c, '-' | '_')).any(|tok| {
        tok.strip_prefix("sk-")
            .is_some_and(|rest| rest.len() >= 24 && rest.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_')))
    })
}

const SECRET_STARTS: [&str; 19] = [
    "sk-ant-", "sk-proj-", "sk_live_", "rk_live_", "ghp_", "gho_", "ghs_", "ghr_", "ghu_", "github_pat_", "xoxb-", "xoxp-", "xoxa-", "xoxr-", "xoxs-", "AIza",
    "AKIA", "sk-svcacct-", "sk-",
];

fn secret_start(token: &str) -> Option<&'static str> {
    SECRET_STARTS.into_iter().find(|start| token.starts_with(start)).filter(|start| {
        let rest = &token[start.len()..];
        if *start == "sk-" { rest.len() >= 24 && rest.bytes().any(|b| b.is_ascii_digit()) } else { rest.len() >= 16 }
    })
}

pub fn find_secrets(text: &str) -> Vec<Range<usize>> {
    let mut found: Vec<Range<usize>> = Vec::new();
    let mut from = 0;
    while let Some(at) = text[from..].find("-----BEGIN ").map(|at| from + at) {
        from = at + 11;
        let Some(head) = text[from..].find("-----").map(|end| from + end) else { break };
        if text[from..head].contains('\n') || !(text[from..head].ends_with("PRIVATE KEY") || text[from..head].ends_with("PRIVATE KEY BLOCK")) {
            continue;
        }
        let body = head + 5;
        let close = text[body..].find("-----END ").and_then(|end| {
            let tail = body + end + 9;
            text[tail..].find("-----").map(|close| tail + close + 5)
        });
        let end = close.unwrap_or_else(|| text[body..].find("\n\n").map_or(text.len(), |gap| body + gap));
        let mut runs = text[body..end].split(|c: char| !c.is_ascii_alphanumeric() && !matches!(c, '+' | '/' | '=')).filter(|run| !run.is_empty());
        let long = |run: &str| run.len() >= 16;
        if if close.is_some() { runs.any(long) } else { runs.next().is_some_and(long) } {
            found.push(at..end);
            from = end;
        }
    }
    let blocks = found.len();
    let mut start = 0;
    for token in text.split_inclusive(|c: char| !c.is_ascii_alphanumeric() && !matches!(c, '-' | '_')) {
        let bare = token.trim_end_matches(|c: char| !c.is_ascii_alphanumeric() && !matches!(c, '-' | '_'));
        let whole = start..start + bare.len();
        start += token.len();
        if secret_start(bare).is_some() && !found[..blocks].iter().any(|block| block.contains(&whole.start)) {
            found.push(whole);
        }
    }
    found.sort_by_key(|range| range.start);
    found
}

pub fn secret_label(secret: &str) -> String {
    secret_start(secret).map_or_else(|| "PRIVATE KEY ••••".into(), |start| format!("{}••••", start.replace('_', "-")))
}

pub fn hide_secrets(text: &str, mark: &str, kept: &impl Fn(&str) -> bool) -> String {
    let mut out = String::with_capacity(text.len());
    let mut at = 0;
    for range in find_secrets(text) {
        if !kept(&text[range.clone()]) {
            out.push_str(&text[at..range.start]);
            out.push_str(mark);
            at = range.end;
        }
    }
    out + &text[at..]
}

pub fn strip_secrets(text: &str, pastes: &HashMap<String, String>, mark: &str, kept: impl Fn(&str) -> bool) -> (String, HashMap<String, String>) {
    let mut text = text.to_string();
    let mut clean: HashMap<String, String> = HashMap::new();
    let mut names: Vec<&String> = pastes.keys().collect();
    names.sort_by_key(|name| std::cmp::Reverse(name.len()));
    for name in names {
        let full = &pastes[name];
        let hidden = hide_secrets(full, mark, &kept);
        if hidden == *full {
            clean.insert(name.clone(), hidden);
            continue;
        }
        let mut shown = name.clone();
        for secret in find_secrets(full).into_iter().map(|range| &full[range]).filter(|secret| !kept(secret)) {
            let head: String = secret.chars().take(8).collect();
            if let Some(at) = shown.find(&head) {
                let same: usize = shown[at..].chars().zip(secret.chars()).take_while(|(a, b)| a == b).map(|(c, _)| c.len_utf8()).sum();
                shown.replace_range(at..at + same, mark);
            }
        }
        let numbered = |n: usize| match shown.strip_suffix(']').filter(|_| shown.starts_with("[Pasted ")) {
            Some(open) => format!("{open} #{n}]"),
            None => format!("{shown} #{n}"),
        };
        let fresh = (2..).map(numbered).find(|name| !pastes.contains_key(name) && !clean.contains_key(name)).unwrap_or_default();
        text = text.replace(name.as_str(), &fresh);
        clean.insert(fresh, hidden);
    }
    (hide_secrets(&text, mark, &kept), clean)
}

fn clip_chars(s: &str, max: usize) -> String {
    s.chars().take(max).collect()
}

/// Split prose, paths, `snake_case` and `camelCase` into lowercase search tokens.
pub(crate) fn tokenize(text: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut cur = String::new();
    let mut prev_lower = false;
    let flush = |cur: &mut String, out: &mut Vec<String>| {
        if cur.len() >= 2 && !STOP.contains(&cur.as_str()) {
            out.push(std::mem::take(cur));
        } else {
            cur.clear();
        }
    };
    for ch in text.chars() {
        if ch.is_ascii_alphanumeric() {
            if ch.is_ascii_uppercase() && prev_lower && !cur.is_empty() {
                flush(&mut cur, &mut tokens);
            }
            cur.push(ch.to_ascii_lowercase());
            prev_lower = ch.is_ascii_lowercase() || ch.is_ascii_digit();
        } else {
            flush(&mut cur, &mut tokens);
            prev_lower = false;
        }
    }
    flush(&mut cur, &mut tokens);
    tokens
}

fn trigrams(s: &str) -> HashSet<[u8; 3]> {
    let bytes: Vec<u8> = s.to_lowercase().bytes().filter(|b| b.is_ascii_alphanumeric()).collect();
    if bytes.len() < 3 {
        return HashSet::new();
    }
    bytes.windows(3).map(|w| [w[0], w[1], w[2]]).collect()
}

fn trigram_jaccard(a: &HashSet<[u8; 3]>, b: &HashSet<[u8; 3]>) -> f32 {
    if a.is_empty() || b.is_empty() {
        return 0.0;
    }
    let inter = a.intersection(b).count() as f32;
    let union = (a.len() + b.len()) as f32 - inter;
    if union <= 0.0 { 0.0 } else { inter / union }
}

fn overlap_ratio(a: &[String], b: &[String]) -> f32 {
    let sa: HashSet<&str> = a.iter().filter(|w| w.len() >= 4).map(String::as_str).collect();
    let sb: HashSet<&str> = b.iter().filter(|w| w.len() >= 4).map(String::as_str).collect();
    let denom = sa.len().min(sb.len());
    if denom == 0 {
        return 0.0;
    }
    sa.intersection(&sb).count() as f32 / denom as f32
}

fn scope_visible(entry: &Entry, ns: Option<&str>, scope: &str) -> bool {
    if let Some(filter) = ns
        && entry.namespace != filter
    {
        return false;
    }
    entry.namespace != "swarm" || (!scope.is_empty() && entry.scope == scope)
}

fn rank(entries: &[Entry], query: &str, now: i64, limit: usize, keep: impl Fn(&Entry) -> bool, enough: impl Fn(f32) -> bool) -> Vec<(usize, f32)> {
    let query_lower = query.to_lowercase();
    let query_tokens = tokenize(query);
    let wanted: HashSet<&str> = query_tokens.iter().map(String::as_str).collect();
    let query_trigrams = trigrams(query);
    let docs: Vec<(usize, Vec<String>)> = entries
        .iter()
        .enumerate()
        .filter(|(_, e)| keep(e))
        .map(|(i, e)| {
            let mut toks = tokenize(&e.key);
            for t in &e.tags {
                toks.extend(tokenize(t));
            }
            toks.extend(tokenize(&e.value));
            (i, toks)
        })
        .collect();
    if docs.is_empty() {
        return vec![];
    }
    let n_docs = docs.len() as f32;
    let mut df: HashMap<&str, usize> = HashMap::new();
    for (_, toks) in &docs {
        let unique: HashSet<&str> = toks.iter().map(String::as_str).collect();
        for tok in unique {
            *df.entry(tok).or_insert(0) += 1;
        }
    }
    let avg_len = (docs.iter().map(|(_, t)| t.len()).sum::<usize>() as f32 / n_docs).max(1.0);
    let mut scored: Vec<(usize, f32)> = Vec::new();
    for (idx, toks) in &docs {
        let e = &entries[*idx];
        let mut tf: HashMap<&str, usize> = HashMap::new();
        for t in toks {
            *tf.entry(t.as_str()).or_insert(0) += 1;
        }
        let doc_len = toks.len() as f32;
        let mut bm25 = 0.0_f32;
        for qt in &wanted {
            let f = *tf.get(qt).unwrap_or(&0) as f32;
            if f > 0.0 {
                let d = *df.get(qt).unwrap_or(&0) as f32;
                let idf = ((n_docs - d + 0.5) / (d + 0.5) + 1.0).ln();
                let denom = f + 1.2 * (1.0 - 0.75 + 0.75 * (doc_len / avg_len));
                bm25 += idf * (f * 2.2) / denom;
            }
        }
        let tri = trigram_jaccard(&query_trigrams, &trigrams(&format!("{} {} {}", e.key, e.tags.join(" "), e.value)));
        let key_boost = if e.key.to_lowercase() == query_lower {
            3.0
        } else if e.key.to_lowercase().contains(&query_lower) {
            1.2
        } else {
            0.0
        };
        let raw = bm25 + tri * 2.0 + key_boost;
        if !enough(raw) {
            continue;
        }
        let age_days = (now.saturating_sub(e.updated_at) as f32 / 86_400.0).max(0.0);
        let recency = 1.0 / (1.0 + age_days / 30.0);
        let pin_boost = if e.pin { 1.15 } else { 1.0 };
        scored.push((*idx, raw * (0.75 + 0.25 * recency) * pin_boost));
    }
    scored.sort_by(|a, b| b.1.total_cmp(&a.1));
    scored.truncate(limit);
    scored
}

fn prune_entries(mem: &mut ProjectMemory, now: i64) {
    mem.entries.retain(|e| e.namespace != "swarm" || now.saturating_sub(e.updated_at) < SWARM_TTL_SECS);
    if mem.entries.len() <= MAX_ENTRIES {
        return;
    }
    while mem.entries.len() > MAX_ENTRIES {
        // Prefer evicting expired/unpinned entries with fewest hits, then oldest update.
        let Some(victim) = mem
            .entries
            .iter()
            .enumerate()
            .filter(|(_, e)| !e.pin)
            .min_by_key(|(_, e)| (e.namespace != "swarm", e.hits, e.updated_at))
            .map(|(i, _)| i)
        else {
            break;
        };
        mem.entries.remove(victim);
    }
}

fn load_project(store: &Store, project: &str) -> ProjectMemory {
    let mut mem = match store.read_memory(project) {
        Some(bytes) if !bytes.trim_ascii().is_empty() => match serde_json::from_slice::<ProjectMemory>(&bytes) {
            Ok(mem) => mem,
            Err(e) => {
                store.quarantine_memory(project, &e.to_string());
                ProjectMemory::default()
            }
        },
        _ => ProjectMemory::default(),
    };
    mem.version = SCHEMA_VERSION;
    prune_entries(&mut mem, now_secs());
    if mem.trajectories.len() > MAX_TRAJECTORIES {
        let drop_n = mem.trajectories.len() - MAX_TRAJECTORIES;
        mem.trajectories.drain(..drop_n);
    }
    mem
}

fn persist(store: &Store, project: &str, mem: &ProjectMemory) {
    if let Ok(bytes) = serde_json::to_vec(mem) {
        store.save_memory(project, bytes);
    }
}

fn tier_index(tier: &str) -> Option<usize> {
    match tier {
        "small" => Some(0),
        "medium" => Some(1),
        "large" => Some(2),
        _ => None,
    }
}

const TIER_NAMES: [&str; 3] = ["small", "medium", "large"];

fn write_entry(mem: &mut ProjectMemory, new: Entry, replace_pin: bool) -> Result<Entry, String> {
    if let Some(existing) = mem.entries.iter_mut().find(|e| e.namespace == new.namespace && e.key == new.key && e.scope == new.scope) {
        if existing.pin && !replace_pin {
            return Err("cannot overwrite a pinned memory entry; unpin it in Settings first".to_string());
        }
        *existing = Entry { hits: existing.hits, created_at: existing.created_at, ..new };
        Ok(existing.clone())
    } else {
        if mem.entries.iter().filter(|e| e.pin).count() >= MAX_ENTRIES {
            return Err(format!("memory is full: all {MAX_ENTRIES} entries are pinned; unpin some in Settings first"));
        }
        mem.entries.push(new.clone());
        Ok(new)
    }
}

impl Memory {
    fn with_project<R>(&self, store: &Store, project: &str, f: impl FnOnce(&mut ProjectMemory) -> R) -> R {
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let mem = st.projects.entry(project.to_string()).or_insert_with(|| load_project(store, project));
        f(mem)
    }

    fn with_project_and_dirty<R>(
        &self,
        store: &Store,
        project: &str,
        f: impl FnOnce(&mut ProjectMemory, &mut std::collections::HashSet<String>) -> R,
    ) -> R {
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let MemoryState { projects, dirty_hits, .. } = &mut *st;
        let mem = projects.entry(project.to_string()).or_insert_with(|| load_project(store, project));
        f(mem, dirty_hits)
    }

    fn with_journal<R>(&self, store: &Store, thread: &str, f: impl FnOnce(&mut Journal) -> R) -> R {
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let journal = st.journals.entry(thread.to_string()).or_insert_with(|| {
            let file = format!("journal-{thread}");
            let Some(bytes) = store.read_memory(&file) else { return Journal::default() };
            serde_json::from_slice(&bytes).unwrap_or_else(|e| {
                store.quarantine_memory(&file, &e.to_string());
                Journal::default()
            })
        });
        f(journal)
    }

    pub fn journal(&self, store: &Store, thread: &str, op: &str, text: &str, at: &str) -> Result<serde_json::Value, String> {
        self.with_journal(store, thread, |journal| {
            let save = |journal: &Journal| {
                if let Ok(bytes) = serde_json::to_vec(journal) {
                    store.save_memory(&format!("journal-{thread}"), bytes);
                }
            };
            match op {
                "note" => {
                    journal.notes.push(one_line(text)?);
                    save(journal);
                    Ok(serde_json::json!({"saved": journal.notes.len(), "summarize": journal.due()}))
                }
                "summarize" => {
                    let (lo, size) = parse_span(at, journal.notes.len())?;
                    journal.summaries.insert(span(lo, size), one_line(text)?);
                    save(journal);
                    Ok(serde_json::json!({"summarize": journal.due()}))
                }
                "zoom" => {
                    let (lo, size) = parse_span(at, journal.notes.len())?;
                    Ok(serde_json::json!(journal.parts(lo, size)))
                }
                "recall" => {
                    let words: Vec<String> = text.split_whitespace().map(str::to_lowercase).collect();
                    let hit = |note: &str| !words.is_empty() && words.iter().all(|w| note.to_lowercase().contains(w));
                    let mut hits: Vec<String> = journal.notes.iter().enumerate().rev().filter(|(_, note)| hit(note))
                        .take(RECALL_HITS).map(|(i, note)| format!("#{} {note}", i + 1)).collect();
                    hits.reverse();
                    Ok(serde_json::json!(hits))
                }
                "log" => Ok(serde_json::json!({"memory": journal.view(), "summarize": journal.due()})),
                _ => Err(format!("unknown memory operation {op:?}")),
            }
        })
    }

    pub fn journal_view(&self, store: &Store, thread: &str) -> Option<String> {
        let lines = self.with_journal(store, thread, |journal| journal.view());
        (!lines.is_empty()).then(|| lines.join("\n").replace('@', "@ "))
    }

    pub fn forget_journal(&self, store: &Store, thread: &str) {
        self.state.lock().unwrap_or_else(|e| e.into_inner()).journals.insert(thread.to_string(), Journal::default());
        store.remove_memory(&format!("journal-{thread}"));
    }

    /// Persist projects whose hit counters were updated by reads without a subsequent write.
    pub fn flush_dirty(&self, store: &Store) {
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let dirty: Vec<String> = st.dirty_hits.drain().collect();
        for project in dirty {
            if let Some(mem) = st.projects.get(&project) {
                persist(store, &project, mem);
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn put(
        &self,
        store: &Store,
        project: &str,
        namespace: Option<&str>,
        key: &str,
        value: &str,
        tags: Vec<String>,
        scope: &str,
        pin: bool,
    ) -> Result<Entry, String> {
        let ns = normalize_namespace(namespace)?;
        let key = key.trim();
        let value = value.trim();
        if key.is_empty() || key.chars().count() > MAX_KEY_LEN {
            return Err(format!("key must be 1 to {MAX_KEY_LEN} characters"));
        }
        if value.is_empty() {
            return Err("value cannot be empty".into());
        }
        if looks_secret(value) || looks_secret(key) || tags.iter().any(|t| looks_secret(t)) {
            return Err("refused to store content that looks like a secret or private key".into());
        }
        let value = clip_chars(value, MAX_VALUE_CHARS);
        let tags: Vec<String> = tags
            .into_iter()
            .map(|t| clip_chars(t.trim(), MAX_TAG_LEN).to_lowercase())
            .filter(|t| !t.is_empty())
            .take(MAX_TAGS)
            .collect();
        let scope = if ns == "swarm" { scope.to_string() } else { String::new() };
        let now = now_secs();
        self.with_project(store, project, |mem| {
            let new = Entry { namespace: ns.to_string(), key: key.to_string(), value, tags, scope, pin, hits: 0, created_at: now, updated_at: now };
            let entry = write_entry(mem, new, false)?;
            prune_entries(mem, now);
            persist(store, project, mem);
            Ok(entry)
        })
    }

    pub fn save_rule(
        &self,
        store: &Store,
        project: &str,
        namespace: &str,
        key: &str,
        rule: &str,
        replace: bool,
    ) -> Result<Option<Entry>, RuleError> {
        let ns = namespace.trim().to_lowercase();
        let Some(ns) = RULE_NAMESPACES.iter().copied().find(|n| *n == ns) else {
            return Err(RuleError::Invalid(format!("group must be one of: {}", RULE_NAMESPACES.join(", "))));
        };
        let key = key.trim();
        let rule = rule.trim();
        if key.is_empty() || key.chars().count() > MAX_KEY_LEN {
            return Err(RuleError::Invalid(format!("key must be 1 to {MAX_KEY_LEN} characters")));
        }
        if rule.is_empty() || rule.chars().count() > MAX_VALUE_CHARS {
            return Err(RuleError::Invalid(format!("rule must be 1 to {MAX_VALUE_CHARS} characters")));
        }
        if looks_secret(rule) || looks_secret(key) {
            return Err(RuleError::Secret);
        }
        let now = now_secs();
        self.with_project(store, project, |mem| {
            let previous = mem.entries.iter().find(|e| e.namespace == ns && e.key == key && e.scope.is_empty()).cloned();
            if let Some(existing) = &previous
                && !replace
                && existing.value != rule
            {
                return Err(RuleError::Conflict { existing: existing.value.clone() });
            }
            let tags = previous.as_ref().map(|e| e.tags.clone()).unwrap_or_default();
            let new = Entry { namespace: ns.to_string(), key: key.to_string(), value: rule.to_string(), tags, scope: String::new(), pin: true, hits: 0, created_at: now, updated_at: now };
            write_entry(mem, new, true).map_err(RuleError::Invalid)?;
            prune_entries(mem, now);
            persist(store, project, mem);
            Ok(previous)
        })
    }

    pub fn undo_rule(
        &self,
        store: &Store,
        project: &str,
        namespace: &str,
        key: &str,
        previous: Option<Entry>,
    ) -> Result<(), String> {
        let ns = RULE_NAMESPACES
            .iter()
            .copied()
            .find(|n| *n == namespace)
            .ok_or_else(|| format!("unknown rule group {namespace:?}"))?;
        let key = key.trim();
        self.with_project(store, project, |mem| {
            match previous {
                Some(prev) => {
                    if let Some(existing) = mem.entries.iter_mut().find(|e| e.namespace == ns && e.key == key && e.scope.is_empty()) {
                        *existing = prev;
                    } else {
                        mem.entries.push(prev);
                    }
                    persist(store, project, mem);
                }
                None => {
                    let before = mem.entries.len();
                    mem.entries.retain(|e| !(e.namespace == ns && e.key == key && e.scope.is_empty()));
                    if mem.entries.len() < before {
                        persist(store, project, mem);
                    }
                }
            }
            Ok(())
        })
    }

    /// Returns whether an existing entry in this slot is pinned (so agent calls cannot overwrite/delete user-pinned notes).
    pub fn is_pinned(&self, store: &Store, project: &str, namespace: Option<&str>, key: &str, scope: &str) -> bool {
        let Ok(ns) = normalize_namespace(namespace) else { return false };
        let scope_key = if ns == "swarm" { scope } else { "" };
        self.with_project(store, project, |mem| {
            mem.entries.iter().any(|e| e.namespace == ns && e.key == key && e.scope == scope_key && e.pin)
        })
    }

    pub fn get(&self, store: &Store, project: &str, namespace: Option<&str>, key: &str, scope: &str) -> Result<Option<Entry>, String> {
        let ns = normalize_namespace(namespace)?;
        let scope_key = if ns == "swarm" { scope } else { "" };
        Ok(self.with_project_and_dirty(store, project, |mem, dirty_hits| {
            let now = now_secs();
            prune_entries(mem, now);
            let e = mem.entries.iter_mut().find(|e| e.namespace == ns && e.key == key && e.scope == scope_key)?;
            e.hits = e.hits.saturating_add(1);
            let out = e.clone();
            dirty_hits.insert(project.to_string());
            Some(out)
        }))
    }

    pub fn delete(&self, store: &Store, project: &str, namespace: Option<&str>, key: &str, scope: &str) -> Result<bool, String> {
        let ns = normalize_namespace(namespace)?;
        let scope_key = if ns == "swarm" { scope } else { "" };
        Ok(self.with_project(store, project, |mem| {
            let before = mem.entries.len();
            mem.entries.retain(|e| !(e.namespace == ns && e.key == key && e.scope == scope_key));
            let removed = mem.entries.len() < before;
            if removed {
                persist(store, project, mem);
            }
            removed
        }))
    }

    pub fn set_pin(&self, store: &Store, project: &str, namespace: &str, key: &str, scope: &str, pin: bool) -> Result<bool, String> {
        let ns = normalize_namespace(Some(namespace))?;
        let scope_key = if ns == "swarm" { scope } else { "" };
        Ok(self.with_project(store, project, |mem| {
            let Some(entry) = mem.entries.iter_mut().find(|e| e.namespace == ns && e.key == key && e.scope == scope_key) else {
                return false;
            };
            entry.pin = pin;
            entry.updated_at = now_secs();
            persist(store, project, mem);
            true
        }))
    }

    /// Cross-project view for Settings → Agents → Project memory inspector (includes `swarm` entries).
    pub fn browse(&self, store: &Store, projects: &[(String, String)], query: &str, namespace: Option<&str>, limit: usize) -> Vec<InspectRow> {
        let filter = namespace.and_then(|ns| normalize_namespace(Some(ns)).ok());
        let q = query.trim().to_lowercase();
        let now = now_secs();
        let mut out = Vec::new();
        for (project_id, project_name) in projects {
            self.with_project(store, project_id, |mem| {
                prune_entries(mem, now);
                for e in &mem.entries {
                    if filter.is_some_and(|ns| e.namespace != ns) {
                        continue;
                    }
                    if !q.is_empty()
                        && !e.key.to_lowercase().contains(&q)
                        && !e.value.to_lowercase().contains(&q)
                        && !e.tags.iter().any(|t| t.to_lowercase().contains(&q))
                    {
                        continue;
                    }
                    out.push(InspectRow {
                        project_id: project_id.clone(),
                        project_name: project_name.clone(),
                        namespace: e.namespace.clone(),
                        key: e.key.clone(),
                        value: e.value.clone(),
                        scope: e.scope.clone(),
                        pin: e.pin,
                        hits: e.hits,
                        updated_at: e.updated_at,
                    });
                }
            });
        }
        out.sort_by_key(|r| (!r.pin, std::cmp::Reverse(r.updated_at)));
        out.truncate(limit.clamp(1, 200));
        out
    }

    pub fn list(&self, store: &Store, project: &str, namespace: Option<&str>, scope: &str, limit: usize) -> Result<Vec<Entry>, String> {
        let filter = match namespace {
            Some(ns) if !ns.trim().is_empty() => Some(normalize_namespace(Some(ns))?),
            _ => None,
        };
        let limit = limit.clamp(1, 100);
        Ok(self.with_project(store, project, |mem| {
            prune_entries(mem, now_secs());
            let mut rows: Vec<Entry> = mem
                .entries
                .iter()
                .filter(|e| scope_visible(e, filter, scope))
                .cloned()
                .collect();
            rows.sort_by_key(|e| (!e.pin, std::cmp::Reverse(e.updated_at)));
            rows.truncate(limit);
            rows
        }))
    }

    /// Hybrid IDF-weighted token + trigram similarity search with gentle recency decay.
    pub fn search(&self, store: &Store, project: &str, query: &str, namespace: Option<&str>, scope: &str, limit: usize) -> Result<Vec<Hit>, String> {
        let filter = match namespace {
            Some(ns) if !ns.trim().is_empty() => Some(normalize_namespace(Some(ns))?),
            _ => None,
        };
        let limit = limit.clamp(1, 50);
        let q = query.trim();
        if q.is_empty() {
            return self.list(store, project, filter, scope, limit).map(|rows| {
                rows.into_iter()
                    .map(|e| Hit { namespace: e.namespace, key: e.key, value: e.value, tags: e.tags, pin: e.pin, score: 1.0, updated_at: e.updated_at })
                    .collect()
            });
        }
        let now = now_secs();
        Ok(self.with_project_and_dirty(store, project, |mem, dirty_hits| {
            prune_entries(mem, now);
            let scored = rank(&mem.entries, q, now, limit, |e| scope_visible(e, filter, scope), |raw| raw > 0.15);
            let max_score = scored.first().map_or(1.0, |(_, s)| s.max(0.001));
            let hits: Vec<Hit> = scored
                .into_iter()
                .map(|(i, s)| {
                    let e = &mut mem.entries[i];
                    e.hits = e.hits.saturating_add(1);
                    Hit {
                        namespace: e.namespace.clone(),
                        key: e.key.clone(),
                        value: e.value.clone(),
                        tags: e.tags.clone(),
                        pin: e.pin,
                        score: ((s / max_score) * 100.0).round() / 100.0,
                        updated_at: e.updated_at,
                    }
                })
                .collect();
            if !hits.is_empty() {
                dirty_hits.insert(project.to_string());
            }
            hits
        }))
    }

    /// Raw (unnormalized) relevance search for internal `context_hints()` filtering.
    fn search_raw(&self, store: &Store, project: &str, query: &str, namespaces: &[&str], scope: &str, limit: usize) -> Vec<(f32, Entry)> {
        let q = query.trim();
        if q.is_empty() {
            return vec![];
        }
        let now = now_secs();
        self.with_project(store, project, |mem| {
            prune_entries(mem, now);
            let scored = rank(&mem.entries, q, now, limit, |e| namespaces.contains(&e.namespace.as_str()) && scope_visible(e, None, scope), |raw| raw >= 0.65);
            scored.into_iter().map(|(i, s)| (s, mem.entries[i].clone())).collect()
        })
    }

    pub fn record_trajectory(&self, store: &Store, project: &str, mut traj: Trajectory) {
        if project.is_empty() || traj.task.trim().is_empty() {
            return;
        }
        // Scan secrets before clipping so tokens straddling the truncation boundary are still caught.
        let task = traj.task.trim();
        let failure = traj.failure.trim();
        traj.task = if looks_secret(task) { "[redacted: secret pattern]".into() } else { clip_chars(task, 400) };
        traj.failure = if looks_secret(failure) { "[redacted: secret pattern]".into() } else { clip_chars(failure, 240) };
        traj.touched.truncate(12);
        if traj.ts == 0 {
            traj.ts = now_secs();
        }
        self.with_project(store, project, |mem| {
            mem.trajectories.push(traj);
            if mem.trajectories.len() > MAX_TRAJECTORIES {
                let drop_n = mem.trajectories.len() - MAX_TRAJECTORIES;
                mem.trajectories.drain(..drop_n);
            }
            persist(store, project, mem);
        });
    }

    /// A failed check stays failed, even if a later correction passes. False when `worker` has no recorded run.
    pub fn judge(&self, store: &Store, project: &str, worker: &str, passed: bool) -> bool {
        self.with_project(store, project, |mem| {
            let Some(run) = mem.trajectories.iter_mut().rev().find(|t| t.worker == worker) else { return false };
            run.passed = Some(passed && run.passed != Some(false));
            persist(store, project, mem);
            true
        })
    }

    /// Outcome-based routing hint (SONA-lite): recommends stepping up after similar failures/spikes,
    /// or stepping down when a cheaper tier repeatedly passed its checks on similar tasks.
    pub fn advise_tier(&self, store: &Store, project: &str, task: &str, baseline: &str) -> Option<Advice> {
        let base_idx = tier_index(baseline)?;
        let q_toks = tokenize(task);
        if q_toks.is_empty() {
            return None;
        }
        self.with_project(store, project, |mem| {
            let similar: Vec<&Trajectory> = mem
                .trajectories
                .iter()
                .filter(|t| overlap_ratio(&q_toks, &tokenize(&t.task)) >= 0.55)
                .collect();
            if similar.is_empty() {
                return None;
            }
            // Escalate when the baseline tier struggled on similar tasks.
            let at_base: Vec<&&Trajectory> = similar.iter().filter(|t| tier_index(&t.tier) == Some(base_idx)).collect();
            let base_bad = at_base.iter().filter(|t| t.failed()).count();
            // A run that only finished is no evidence either way; unjudged history needs two bad runs.
            let judged = base_bad + at_base.iter().filter(|t| !t.failed() && t.passed == Some(true)).count();
            let min_bad = if at_base.iter().any(|t| t.passed == Some(false)) { 1 } else { 2 };
            if base_idx + 1 < TIER_NAMES.len() && base_bad >= min_bad && base_bad * 2 >= judged {
                return Some(Advice {
                    tier: TIER_NAMES[base_idx + 1].to_string(),
                    direction: "up".into(),
                    reason: format!("{base_bad}/{judged} similar {baseline} runs failed or spiked"),
                    samples: judged,
                });
            }
            // Step down only with strong clean evidence on the cheaper tier.
            if base_idx > 0 {
                let lower = TIER_NAMES[base_idx - 1];
                let at_lower: Vec<&&Trajectory> = similar.iter().filter(|t| t.tier == lower).collect();
                let passed = at_lower.iter().filter(|t| t.passed == Some(true)).count();
                if passed >= 2 && at_lower.iter().all(|t| !t.failed() && t.confidence_last.is_none_or(|c| c >= 75)) {
                    return Some(Advice {
                        tier: lower.to_string(),
                        direction: "down".into(),
                        reason: format!("{passed} similar {lower} runs passed their checks and none failed"),
                        samples: passed,
                    });
                }
            }
            None
        })
    }

    /// Compact project memory snippet for prompts, bounded to `budget_chars`.
    pub fn context_hints(&self, store: &Store, project: &str, task: &str, scope: &str, budget_chars: usize) -> String {
        if project.is_empty() || budget_chars == 0 {
            return String::new();
        }
        let mut out = String::new();
        let mut seen: HashSet<(String, String)> = HashSet::new();
        let pinned: Vec<Entry> = self.with_project(store, project, |mem| {
            prune_entries(mem, now_secs());
            let mut rows: Vec<Entry> = mem
                .entries
                .iter()
                .filter(|e| {
                    e.pin
                        && e.scope.is_empty()
                        && RULE_NAMESPACES.contains(&e.namespace.as_str())
                        && !looks_secret(&e.key)
                        && !looks_secret(&e.value)
                })
                .cloned()
                .collect();
            rows.sort_by_key(|e| std::cmp::Reverse(e.updated_at));
            rows
        });
        for e in &pinned {
            let line = format!("- [{}] {}: {}\n", e.namespace, e.key, clip_chars(&e.value.replace('\n', " "), 180));
            if out.len() + line.len() > budget_chars {
                continue;
            }
            seen.insert((e.namespace.clone(), e.key.clone()));
            out.push_str(&line);
        }
        if !task.trim().is_empty() {
            let lasting = self.search_raw(store, project, task, &RULE_NAMESPACES, scope, 3);
            let shared = self.search_raw(store, project, task, &["swarm"], scope, 2);
            for (_, e) in lasting.iter().chain(&shared) {
                if seen.contains(&(e.namespace.clone(), e.key.clone())) {
                    continue;
                }
                let line = format!("- [{}] {}: {}\n", e.namespace, e.key, clip_chars(&e.value.replace('\n', " "), 180));
                if out.len() + line.len() > budget_chars {
                    break;
                }
                seen.insert((e.namespace.clone(), e.key.clone()));
                out.push_str(&line);
            }
            let q_toks = tokenize(task);
            let warning = self.with_project(store, project, |mem| {
                mem.trajectories
                    .iter()
                    .rev()
                    .find(|t| t.failed() && !t.failure.is_empty() && overlap_ratio(&q_toks, &tokenize(&t.task)) >= 0.55)
                    .map(|t| format!("- [past {}] {}\n", if t.spiked { "spike" } else { "failure" }, clip_chars(&t.failure.replace('\n', " "), 180)))
            });
            if let Some(w) = warning
                && out.len() + w.len() <= budget_chars
            {
                out.push_str(&w);
            }
        }
        out.trim_end().to_string()
    }

    pub fn stats(&self, store: &Store, project: &str) -> Stats {
        self.with_project(store, project, |mem| {
            prune_entries(mem, now_secs());
            let mut by_namespace = HashMap::new();
            let (mut pinned, mut swarm) = (0, 0);
            for e in &mem.entries {
                *by_namespace.entry(e.namespace.clone()).or_insert(0) += 1;
                if e.pin {
                    pinned += 1;
                }
                if e.namespace == "swarm" {
                    swarm += 1;
                }
            }
            let total = mem.trajectories.len();
            let ok_rate_pct = (total > 0).then(|| {
                let ok = mem.trajectories.iter().filter(|t| !t.failed()).count();
                ((ok * 100) / total) as u32
            });
            Stats { entries: mem.entries.len(), pinned, swarm, trajectories: total, ok_rate_pct, by_namespace }
        })
    }

    pub fn clear(&self, store: &Store, project: &str) {
        // Insert an empty entry instead of removing so reads racing with async `Job::Remove` cannot resurrect old data.
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        st.dirty_hits.remove(project);
        st.projects.insert(project.to_string(), ProjectMemory::default());
        store.remove_memory(project);
    }

    pub fn join(&self, store: &Store, from: &str, name: &str, into: &str) {
        let old = self.with_project(store, from, std::mem::take);
        if old.entries.is_empty() && old.trajectories.is_empty() {
            return;
        }
        self.merge(store, old, name, into);
        self.clear(store, from);
    }

    pub fn copy_into(&self, store: &Store, from: &str, into: &str) {
        let (entries, trajectories) = self.with_project(store, from, |mem| (mem.entries.clone(), mem.trajectories.clone()));
        if !entries.is_empty() || !trajectories.is_empty() {
            self.merge(store, ProjectMemory { entries, trajectories, ..Default::default() }, "shared", into);
        }
    }

    fn merge(&self, store: &Store, old: ProjectMemory, name: &str, into: &str) {
        self.with_project(store, into, |mem| {
            for mut e in old.entries {
                let (key, mut tries) = (e.key.clone(), 0);
                loop {
                    let Some(held) = mem.entries.iter().find(|m| m.namespace == e.namespace && m.key == e.key && m.scope == e.scope) else {
                        mem.entries.push(e);
                        break;
                    };
                    if held.value == e.value {
                        break;
                    }
                    tries += 1;
                    let from: String = name.chars().take(MAX_KEY_LEN / 2).collect();
                    let tail = if tries == 1 { format!("-{from}") } else { format!("-{from}-{tries}") };
                    e.key = key.chars().take(MAX_KEY_LEN - tail.chars().count()).chain(tail.chars()).collect();
                }
            }
            for t in old.trajectories {
                if !mem.trajectories.contains(&t) {
                    mem.trajectories.push(t);
                }
            }
            mem.trajectories.sort_by_key(|t| t.ts);
            let spare = mem.trajectories.len().saturating_sub(MAX_TRAJECTORIES);
            mem.trajectories.drain(..spare);
            prune_entries(mem, now_secs());
            persist(store, into, mem);
        });
    }

    /// Remove memory for a deleted project.
    pub fn forget(&self, store: &Store, project: &str) {
        self.clear(store, project);
    }

    pub fn aggregate_stats(&self, store: &Store, project_ids: &[String]) -> Stats {
        let mut out = Stats::default();
        let (mut ok_count, mut traj_total) = (0usize, 0usize);
        for id in project_ids {
            let s = self.stats(store, id);
            out.entries += s.entries;
            out.pinned += s.pinned;
            out.swarm += s.swarm;
            out.trajectories += s.trajectories;
            for (k, v) in s.by_namespace {
                *out.by_namespace.entry(k).or_insert(0) += v;
            }
            self.with_project(store, id, |mem| {
                traj_total += mem.trajectories.len();
                ok_count += mem.trajectories.iter().filter(|t| !t.failed()).count();
            });
        }
        out.ok_rate_pct = (traj_total > 0).then(|| ((ok_count * 100) / traj_total) as u32);
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::tests::TestDir;

    fn store(dir: &TestDir) -> Store {
        Store::open(std::path::PathBuf::from(dir.file("scratch", b"")).with_file_name("data"))
    }

    #[test]
    fn a_key_needs_its_start_and_enough_after_it() {
        let tail = "x7Qm2LpV9aTn4RkW8sYd";
        for start in SECRET_STARTS {
            let key = format!("{start}{tail}{tail}");
            let text = format!("é API_KEY={key}, then more");
            assert_eq!(find_secrets(&text).into_iter().map(|r| &text[r]).collect::<Vec<_>>(), [key.as_str()]);
            assert_eq!(hide_secrets(&text, "[key removed]", &|_| false), "é API_KEY=[key removed], then more");
        }
        let block = format!("-----BEGIN OPENSSH PRIVATE KEY-----\n{tail}\nghp_{tail}\n-----END OPENSSH PRIVATE KEY-----");
        assert_eq!(hide_secrets(&format!("a\n{block}\nb"), "-", &|_| false), "a\n-\nb");
        assert_eq!(hide_secrets(&format!("-----BEGIN PRIVATE KEY-----\n{tail}\n\nrest"), "-", &|_| false), "-\n\nrest");
        for plain in [
            "9f2c41d7be03a58c6614f0e2", "123e4567-e89b-12d3-a456-426614174000", "ghp_ tokens", "AKIA", "risk-management-plan-for-2026-and-later",
            "-----BEGIN PUBLIC KEY-----", "a -----BEGIN PRIVATE KEY----- line starts one", "",
        ] {
            assert!(find_secrets(plain).is_empty(), "{plain}");
        }
        assert_eq!(secret_label(&format!("sk_live_{tail}")), "sk-live-••••");
    }

    #[test]
    fn keys_leave_the_text_its_chips_and_their_names() {
        let key = "ghp_x7Qm2LpV9aTn4RkW8sYd";
        let pastes: HashMap<String, String> = [
            ("[Pasted 42 lines]".to_string(), format!("A={key}\nB=1")),
            ("\" T=ghp_x7Qm2LpV9a…".to_string(), format!("> T={key}")),
            ("[Pasted 9 lines]".to_string(), "plain".to_string()),
        ].into();
        let text = format!("[Pasted 42 lines] \" T=ghp_x7Qm2LpV9a… [Pasted 9 lines] {key}");
        let (clean, chips) = strip_secrets(&text, &pastes, "[gone]", |_| false);
        assert_eq!(clean, "[Pasted 42 lines #2] \" T=[gone]… #2 [Pasted 9 lines] [gone]");
        assert_eq!(chips["[Pasted 42 lines #2]"], "A=[gone]\nB=1");
        assert_eq!(chips["\" T=[gone]… #2"], "> T=[gone]");
        assert_eq!(chips["[Pasted 9 lines]"], "plain");
        assert_eq!(strip_secrets(&text, &pastes, "[gone]", |secret| secret == key), (text.clone(), pastes));
    }

    #[test]
    fn search_batches_hits_until_flush_dirty() {
        let dir = TestDir::new();
        let s = store(&dir);
        let mem = Memory::default();
        mem.put(&s, "p", Some("patterns"), "k1", "alpha bravo charlie", vec![], "", false).unwrap();
        s.flush();
        let hits = mem.search(&s, "p", "alpha bravo", None, "", 5).unwrap();
        assert_eq!(hits.len(), 1);
        assert!(mem.state.lock().unwrap().dirty_hits.contains("p"));
        mem.flush_dirty(&s);
        assert!(!mem.state.lock().unwrap().dirty_hits.contains("p"));
        s.flush();
        let reloaded = Memory::default();
        let got = reloaded.get(&s, "p", Some("patterns"), "k1", "").unwrap().unwrap();
        // 1 hit from search() persisted by flush_dirty(), +1 hit from get() above.
        assert_eq!(got.hits, 2);
    }

    #[test]
    fn put_get_search_and_persist_round_trip() {
        let dir = TestDir::new();
        let s = store(&dir);
        let mem = Memory::default();
        mem.put(&s, "proj-1", Some("patterns"), "test-cmd", "Run cargo test -- --test-threads=2 for unit tests", vec!["rust".into()], "", true).unwrap();
        mem.put(&s, "proj-1", Some("decisions"), "no-node", "Keep orchestration pure Rust in src/mcp.rs without Node.js", vec!["arch".into()], "", false).unwrap();
        s.flush();

        // Reload through a fresh Memory instance to prove disk persistence.
        let reloaded = Memory::default();
        let got = reloaded.get(&s, "proj-1", Some("patterns"), "test-cmd", "").unwrap().unwrap();
        assert!(got.pin);
        assert!(got.value.contains("cargo test"));
        let hits = reloaded.search(&s, "proj-1", "test threads rust", None, "", 5).unwrap();
        assert_eq!(hits[0].key, "test-cmd");
        assert!(reloaded.delete(&s, "proj-1", Some("decisions"), "no-node", "").unwrap());
        assert!(reloaded.get(&s, "proj-1", Some("decisions"), "no-node", "").unwrap().is_none());
    }

    #[test]
    fn swarm_namespace_is_scoped_by_lead_thread() {
        let dir = TestDir::new();
        let s = store(&dir);
        let mem = Memory::default();
        mem.put(&s, "p", Some("swarm"), "finding-1", "Auth token parsing lives in src/auth.rs", vec![], "lead-a", false).unwrap();
        assert!(mem.get(&s, "p", Some("swarm"), "finding-1", "lead-a").unwrap().is_some());
        assert!(mem.get(&s, "p", Some("swarm"), "finding-1", "lead-b").unwrap().is_none());
        assert_eq!(mem.search(&s, "p", "auth token", Some("swarm"), "lead-a", 5).unwrap().len(), 1);
        assert!(mem.search(&s, "p", "auth token", Some("swarm"), "lead-b", 5).unwrap().is_empty());
        assert!(mem.context_hints(&s, "p", "auth token", "lead-b", 500).is_empty());
        assert!(mem.context_hints(&s, "p", "auth token", "lead-a", 500).contains("- [swarm] finding-1: Auth token parsing"));
    }

    #[test]
    fn rejects_secrets_and_unknown_namespaces() {
        let dir = TestDir::new();
        let s = store(&dir);
        let mem = Memory::default();
        assert!(mem.put(&s, "p", Some("patterns"), "k", "ghp_1234567890abcdefghijklmnopqrstuv", vec![], "", false).is_err());
        assert!(mem.put(&s, "p", Some("patterns"), "k", "sk-abcdefghijklmnopqrstuvwxyz123456", vec![], "", false).is_err());
        assert!(mem.put(&s, "p", Some("patterns"), "k", "-----BEGIN PRIVATE KEY-----\n...", vec![], "", false).is_err());
        assert!(mem.put(&s, "p", Some("bogus"), "k", "hello", vec![], "", false).is_err());
        assert!(mem.put(&s, "p", Some("patterns"), "safe", "Use store.save_meta for state persistence", vec![], "", false).is_ok());
    }

    #[test]
    fn adaptive_routing_escalates_and_steps_down_from_trajectories() {
        let dir = TestDir::new();
        let s = store(&dir);
        let mem = Memory::default();
        let t = |tier: &str, ok: bool, spiked: bool, conf: Option<u32>, failure: &str| Trajectory {
            task: "Refactor codex rpc handshake timeout handling".into(),
            tier: tier.into(),
            provider: "claude".into(),
            ok,
            spiked,
            confidence_first: conf,
            confidence_last: conf,
            duration_ms: 1000,
            tokens_in: 100,
            tokens_cached: 0,
            tokens_out: 20,
            touched: vec!["src/codex.rs".into()],
            failure: failure.into(),
            ts: now_secs(),
            worker: String::new(),
            passed: None,
        };
        mem.record_trajectory(&s, "p", t("medium", false, false, Some(40), "deadlock on shutdown"));
        mem.record_trajectory(&s, "p", t("medium", true, false, Some(90), ""));
        assert!(mem.advise_tier(&s, "p", "Refactor codex rpc handshake timeout logic", "medium").is_none(), "one unjudged failure must not escalate");
        mem.record_trajectory(&s, "p", t("medium", false, true, Some(30), "spiked again"));
        let up = mem.advise_tier(&s, "p", "Refactor codex rpc handshake timeout logic", "medium").unwrap();
        assert_eq!(up.tier, "large");
        assert_eq!(up.direction, "up");
        let hints = mem.context_hints(&s, "p", "codex rpc handshake timeout", "", 400);
        assert!(hints.contains("spiked again"));

        // Separate task with clean small runs recommends stepping down from medium -> small.
        let small_ok = |conf: u32| Trajectory {
            task: "Update sidebar label copy in src/ui/sidebar.rs".into(),
            tier: "small".into(),
            provider: "codex".into(),
            ok: true,
            spiked: false,
            confidence_first: Some(conf),
            confidence_last: Some(conf),
            duration_ms: 500,
            tokens_in: 50,
            tokens_cached: 0,
            tokens_out: 10,
            touched: vec!["src/ui/sidebar.rs".into()],
            failure: String::new(),
            ts: now_secs(),
            worker: format!("w{conf}"),
            passed: None,
        };
        mem.record_trajectory(&s, "p", small_ok(90));
        mem.record_trajectory(&s, "p", small_ok(85));
        let advice = || mem.advise_tier(&s, "p", "Update sidebar label copy in src/ui/sidebar.rs", "medium");
        assert!(advice().is_none(), "finishing proves nothing");
        assert!(mem.judge(&s, "p", "w90", true) && mem.judge(&s, "p", "w85", true));
        assert!(!mem.judge(&s, "p", "nobody", true));
        let down = mem.advise_tier(&s, "p", "Update sidebar label copy in src/ui/sidebar.rs", "medium").unwrap();
        assert_eq!(down.tier, "small");
        assert_eq!(down.direction, "down");
        assert!(mem.judge(&s, "p", "w85", false) && mem.judge(&s, "p", "w85", true));
        assert!(advice().is_none(), "a failed check stays failed");
        let small = mem.advise_tier(&s, "p", "Update sidebar label copy in src/ui/sidebar.rs", "small").unwrap();
        assert_eq!((small.tier.as_str(), small.direction.as_str()), ("medium", "up"));
    }

    #[test]
    fn evicts_unpinned_entries_past_cap() {
        let dir = TestDir::new();
        let s = store(&dir);
        let mem = Memory::default();
        mem.put(&s, "p", Some("patterns"), "pinned", "keep me forever", vec![], "", true).unwrap();
        for i in 0..MAX_ENTRIES + 10 {
            mem.put(&s, "p", Some("tasks"), &format!("task-{i}"), "some completed summary", vec![], "", false).unwrap();
        }
        let stats = mem.stats(&s, "p");
        assert_eq!(stats.entries, MAX_ENTRIES);
        assert!(mem.get(&s, "p", Some("patterns"), "pinned", "").unwrap().is_some());
    }

    #[test]
    fn a_memory_full_of_pins_refuses_new_entries_and_keeps_every_pin() {
        let dir = TestDir::new();
        let s = store(&dir);
        let mem = Memory::default();
        for i in 0..MAX_ENTRIES {
            mem.put(&s, "p", Some("patterns"), &format!("pin-{i}"), "keep me", vec![], "", true).unwrap();
        }
        let added = [true, false].map(|pin| mem.put(&s, "p", Some("tasks"), "new", "summary", vec![], "", pin).is_ok());
        assert!(mem.get(&s, "p", Some("patterns"), "pin-0", "").unwrap().is_some(), "a pinned entry was evicted");
        assert_eq!(added, [false, false]);
        mem.set_pin(&s, "p", "patterns", "pin-0", "", false).unwrap();
        mem.put(&s, "p", Some("tasks"), "new", "summary", vec![], "", true).unwrap();
        assert_eq!(mem.stats(&s, "p").entries, MAX_ENTRIES);
    }

    #[test]
    fn trigram_fallback_matches_partial_or_typoed_queries() {
        let dir = TestDir::new();
        let s = store(&dir);
        let mem = Memory::default();
        mem.put(&s, "p", Some("patterns"), "worktree-cleanup", "Prune stale worktrees safely before deleting", vec![], "", false).unwrap();
        let hits = mem.search(&s, "p", "worktre clenup", None, "", 5).unwrap();
        assert_eq!(hits[0].key, "worktree-cleanup");
    }

    #[test]
    fn browse_and_set_pin_work_across_projects() {
        let dir = TestDir::new();
        let s = store(&dir);
        let mem = Memory::default();
        mem.put(&s, "p1", Some("patterns"), "k1", "Alpha convention", vec!["ui".into()], "", false).unwrap();
        mem.put(&s, "p2", Some("swarm"), "k2", "Beta finding", vec![], "lead-1", false).unwrap();
        assert!(mem.set_pin(&s, "p1", "patterns", "k1", "", true).unwrap());
        let rows = mem.browse(&s, &[("p1".into(), "One".into()), ("p2".into(), "Two".into())], "", None, 10);
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].key, "k1");
        assert!(rows[0].pin);
        let filtered = mem.browse(&s, &[("p1".into(), "One".into()), ("p2".into(), "Two".into())], "beta", Some("swarm"), 10);
        assert_eq!(filtered.len(), 1);
        assert_eq!(filtered[0].key, "k2");
    }

    #[test]
    fn secret_filter_catches_punctuation_tags_and_truncation_boundary() {
        let dir = TestDir::new();
        let s = store(&dir);
        let mem = Memory::default();
        assert!(looks_secret("bad key sk-abcdefghijklmnopqrstuvwxyz123456."));
        assert!(mem.put(&s, "p", Some("patterns"), "k", "safe value", vec!["ghp_1234567890abcdef".into()], "", false).is_err());
        let long_task = format!("{} sk-abcdefghijklmnopqrstuvwxyz123456", "a".repeat(385));
        mem.record_trajectory(
            &s,
            "p",
            Trajectory {
                task: long_task,
                tier: "medium".into(),
                provider: "claude".into(),
                ok: true,
                spiked: false,
                confidence_first: None,
                confidence_last: None,
                duration_ms: 1,
                tokens_in: 1,
                tokens_cached: 0,
                tokens_out: 1,
                touched: vec![],
                failure: String::new(),
                ts: now_secs(),
                worker: String::new(),
                passed: None,
            },
        );
        mem.with_project(&s, "p", |pm| {
            assert_eq!(pm.trajectories[0].task, "[redacted: secret pattern]");
        });
    }

    #[test]
    fn clear_does_not_resurrect_before_async_remove() {
        let dir = TestDir::new();
        let s = store(&dir);
        let mem = Memory::default();
        mem.put(&s, "p", Some("patterns"), "k", "keep value", vec![], "", false).unwrap();
        s.flush();
        mem.clear(&s, "p");
        // Immediately reading before flush must still see empty memory.
        assert_eq!(mem.stats(&s, "p").entries, 0);
    }

    #[test]
    fn detect_correction_catches_rules_and_skips_ordinary_messages() {
        let hit = detect_correction("No, run cargo test -- --test-threads=2, never bare cargo test.").unwrap();
        assert_eq!(hit.namespace, "patterns");
        assert_eq!(hit.rule, "Run cargo test -- --test-threads=2, never bare cargo test.");
        assert!(!hit.key.is_empty());

        for yes in [
            "don't use unwrap in production code",
            "Do not call git push --force",
            "Never commit .env files",
            "Always run cargo check before replying",
            "Use pnpm instead of npm",
            "Not bare cargo test, use --test-threads=2",
            "Actually, always format imports alphabetically",
            "Always pass ghp_1234567890abcdefghijklmnopqrstuv for the staging GitHub API.",
        ] {
            assert!(detect_correction(yes).is_some(), "expected match for {yes:?}");
        }
        let secret = detect_correction("Always pass ghp_1234567890abcdefghijklmnopqrstuv for staging.").unwrap();
        assert!(looks_secret(&secret.rule));

        let long_task = format!(
            "Please refactor the upload handler so retries use exponential backoff, add unit tests for transient 503 errors, update the metrics counter, and make sure we don't drop the request body when replaying a POST request. {}",
            "Keep the existing public API unchanged."
        );
        for no in [
            "",
            "no problem",
            "No, that's wrong, revert it",
            "no, I meant the other file",
            "No, thanks",
            "no, worries!",
            "can you fix the bug",
            "Can you fix the bug in sidebar.rs?",
            "Don't we need a test for this?",
            "not sure",
            "Not yet, still checking",
            "/leo:review",
            "Please fix this\nline 2\nline 3\nline 4\nline 5\ndon't forget",
            long_task.as_str(),
        ] {
            assert!(detect_correction(no).is_none(), "unexpected match for {no:?}");
        }
    }

    #[test]
    fn save_rule_handles_secrets_conflicts_replace_undo_and_unrelated_hints() {
        let dir = TestDir::new();
        let s = store(&dir);
        let mem = Memory::default();
        assert_eq!(
            mem.save_rule(&s, "p", "patterns", "token", "Always pass ghp_1234567890abcdefghijklmnopqrstuv", false),
            Err(RuleError::Secret)
        );
        assert!(matches!(mem.save_rule(&s, "p", "swarm", "k", "nope", false), Err(RuleError::Invalid(_))));
        assert!(matches!(mem.save_rule(&s, "p", "tasks", "k", "nope", false), Err(RuleError::Invalid(_))));

        let prev = mem.save_rule(&s, "p", "patterns", "test-command", "Run cargo test -- --test-threads=2.", false).unwrap();
        assert!(prev.is_none());
        let conflict = mem.save_rule(&s, "p", "patterns", "test-command", "Run nextest instead.", false);
        assert_eq!(conflict, Err(RuleError::Conflict { existing: "Run cargo test -- --test-threads=2.".into() }));

        let hints = mem.context_hints(&s, "p", "add retry button to settings", "", 700);
        assert!(hints.contains("test-command: Run cargo test -- --test-threads=2."), "{hints}");

        let old = mem.save_rule(&s, "p", "patterns", "test-command", "Run nextest instead.", true).unwrap();
        assert_eq!(old.as_ref().map(|e| e.value.as_str()), Some("Run cargo test -- --test-threads=2."));
        assert_eq!(mem.get(&s, "p", Some("patterns"), "test-command", "").unwrap().unwrap().value, "Run nextest instead.");

        mem.undo_rule(&s, "p", "patterns", "test-command", old).unwrap();
        let restored = mem.get(&s, "p", Some("patterns"), "test-command", "").unwrap().unwrap();
        assert_eq!(restored.value, "Run cargo test -- --test-threads=2.");
        assert!(restored.pin);

        mem.save_rule(&s, "p", "decisions", "pkg-mgr", "Use pnpm.", false).unwrap();
        mem.undo_rule(&s, "p", "decisions", "pkg-mgr", None).unwrap();
        assert!(mem.get(&s, "p", Some("decisions"), "pkg-mgr", "").unwrap().is_none());
    }
}
