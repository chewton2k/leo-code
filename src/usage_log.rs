use crate::chats::Homes;
use crate::env::run_capped;
use crate::github::parse_iso_utc;
use crate::state::Provider;
use crate::store::Store;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::{self, BufRead, BufReader, Read};
use std::ops::AddAssign;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant, UNIX_EPOCH};

const CACHE_VERSION: u32 = 4;
const SAVE_EVERY: Duration = Duration::from_secs(10);
const SQLITE_BIN: &str = "/usr/bin/sqlite3";
const SQLITE_TIMEOUT: Duration = Duration::from_secs(10);
const SQLITE_MAX_BYTES: usize = 64 * 1024 * 1024;
const SQLITE_PAGE: usize = 200;
const MAX_LINE_BYTES: u64 = 32 * 1024 * 1024;
const MIN_TIMESTAMP: i64 = 1_577_836_800;
const MAX_TIMESTAMP: i64 = 2_524_608_000;

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Tokens {
    pub input: u64,
    pub cache_read: u64,
    pub cache_write: u64,
    pub cache_write_1h: u64,
    pub output: u64,
    pub thinking: u64,
}

impl Tokens {
    pub fn total(&self) -> u64 {
        self.prompt().saturating_add(self.output)
    }

    fn prompt(&self) -> u64 {
        self.input.saturating_add(self.cache_read).saturating_add(self.cache_write)
    }

    fn merge_snapshot(&mut self, other: Self) {
        self.input = self.input.max(other.input);
        self.cache_read = self.cache_read.max(other.cache_read);
        self.cache_write = self.cache_write.max(other.cache_write);
        self.cache_write_1h = self.cache_write_1h.max(other.cache_write_1h);
        self.output = self.output.max(other.output);
        self.thinking = self.thinking.max(other.thinking);
    }

    fn is_empty(&self) -> bool {
        self.input == 0
            && self.cache_read == 0
            && self.cache_write == 0
            && self.cache_write_1h == 0
            && self.output == 0
            && self.thinking == 0
    }
}

impl AddAssign for Tokens {
    fn add_assign(&mut self, rhs: Self) {
        self.input = self.input.saturating_add(rhs.input);
        self.cache_read = self.cache_read.saturating_add(rhs.cache_read);
        self.cache_write = self.cache_write.saturating_add(rhs.cache_write);
        self.cache_write_1h = self.cache_write_1h.saturating_add(rhs.cache_write_1h);
        self.output = self.output.saturating_add(rhs.output);
        self.thinking = self.thinking.saturating_add(rhs.thinking);
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Row {
    pub provider: Provider,
    pub session: String,
    pub at: i64,
    pub model: String,
    pub tokens: Tokens,
    pub pricing: Pricing,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Pricing {
    tier: Tier,
    us: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
enum Tier {
    #[default]
    Standard,
    Fast,
    Ultrafast,
    Unpriced,
}

impl Tier {
    fn codex(value: &Value) -> Self {
        match value.as_str() {
            None | Some("auto" | "default" | "standard") => Self::Standard,
            Some("fast" | "priority") => Self::Fast,
            Some("ultrafast") => Self::Ultrafast,
            Some(_) => Self::Unpriced,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Cost {
    pub input: f64,
    pub cache_read: f64,
    pub cache_write: f64,
    pub output: f64,
}

impl Cost {
    pub fn total(&self) -> f64 {
        self.input + self.cache_read + self.cache_write + self.output
    }
}

impl AddAssign for Cost {
    fn add_assign(&mut self, rhs: Self) {
        self.input += rhs.input;
        self.cache_read += rhs.cache_read;
        self.cache_write += rhs.cache_write;
        self.output += rhs.output;
    }
}

#[derive(Clone, Copy)]
struct Price {
    input: f64,
    cache_read: f64,
    cache_write_5m: f64,
    cache_write_1h: f64,
    output: f64,
}

const OPUS_4: Price = Price { input: 15.0, cache_read: 1.5, cache_write_5m: 18.75, cache_write_1h: 30.0, output: 75.0 };
const OPUS_4_LATER: Price = Price { input: 5.0, cache_read: 0.5, cache_write_5m: 6.25, cache_write_1h: 10.0, output: 25.0 };
const SONNET_4: Price = Price { input: 3.0, cache_read: 0.3, cache_write_5m: 3.75, cache_write_1h: 6.0, output: 15.0 };
const FABLE_51: Price = Price { input: 10.0, cache_read: 0.25, cache_write_5m: 12.5, cache_write_1h: 20.0, output: 50.0 };
const GEMINI_38_FLASH_2027: i64 = 1_798_761_600;
const GEMINI_4_CACHE_WRITES: i64 = 1_799_712_000;
const CODEX_ULTRAFAST_PROMO_END: i64 = 1_803_888_000;

const PRICES: &[(&str, Price)] = &[
    ("gemini-3.5-flash", Price { input: 1.5, cache_read: 0.15, cache_write_5m: 1.5, cache_write_1h: 1.5, output: 9.0 }),
    ("gemini-4-carbon", Price { input: 4.0, cache_read: 0.2, cache_write_5m: 4.0, cache_write_1h: 4.0, output: 20.0 }),
    ("gemini-4-neon", Price { input: 3.0, cache_read: 0.15, cache_write_5m: 3.0, cache_write_1h: 3.0, output: 15.0 }),
    ("gemini-4-hydrogen", Price { input: 1.5, cache_read: 0.075, cache_write_5m: 1.5, cache_write_1h: 1.5, output: 7.5 }),
    ("gemini-helium", Price { input: 1.5, cache_read: 0.075, cache_write_5m: 1.5, cache_write_1h: 1.5, output: 7.5 }),
    ("gemini-3.6-flash", Price { input: 1.5, cache_read: 0.15, cache_write_5m: 1.5, cache_write_1h: 1.5, output: 7.5 }),
    ("gemini-3.1-pro-preview", Price { input: 2.0, cache_read: 0.2, cache_write_5m: 2.0, cache_write_1h: 2.0, output: 12.0 }),
    ("gemini-3.1-flash-lite", Price { input: 0.25, cache_read: 0.025, cache_write_5m: 0.25, cache_write_1h: 0.25, output: 1.5 }),
    ("gemini-3.8-flash", Price { input: 1.5, cache_read: 0.15, cache_write_5m: 1.5, cache_write_1h: 1.5, output: 7.5 }),
    ("claude-fable-5-1", FABLE_51),
    ("claude-mythos-5-1", FABLE_51),
    ("claude-opus-4-1", OPUS_4),
    ("claude-opus-4-5", OPUS_4_LATER),
    ("claude-opus-4-6", OPUS_4_LATER),
    ("claude-opus-4-7", OPUS_4_LATER),
    ("claude-opus-4-8", OPUS_4_LATER),
    ("claude-sonnet-4-5", SONNET_4),
    ("claude-sonnet-4-6", SONNET_4),
    ("gemini-3.5-flash-lite", Price { input: 0.3, cache_read: 0.03, cache_write_5m: 0.3, cache_write_1h: 0.3, output: 2.5 }),
    ("claude-sonnet-5-6", Price { input: 2.0, cache_read: 0.1, cache_write_5m: 2.5, cache_write_1h: 4.0, output: 10.0 }),
    ("claude-sonnet-5-5", Price { input: 2.0, cache_read: 0.1, cache_write_5m: 2.5, cache_write_1h: 4.0, output: 10.0 }),
    ("claude-mythos-5-2", Price { input: 8.0, cache_read: 0.2, cache_write_5m: 10.0, cache_write_1h: 16.0, output: 40.0 }),
    ("claude-fable-5-2", Price { input: 8.0, cache_read: 0.2, cache_write_5m: 10.0, cache_write_1h: 16.0, output: 40.0 }),
    ("claude-haiku-5-5", Price { input: 0.1, cache_read: 0.01, cache_write_5m: 0.125, cache_write_1h: 0.2, output: 0.5 }),
    ("claude-mythos-5", Price { input: 10.0, cache_read: 1.0, cache_write_5m: 12.5, cache_write_1h: 20.0, output: 50.0 }),
    ("claude-opus-5-6", Price { input: 4.0, cache_read: 0.2, cache_write_5m: 5.0, cache_write_1h: 8.0, output: 20.0 }),
    ("claude-opus-5-5", Price { input: 4.0, cache_read: 0.2, cache_write_5m: 5.0, cache_write_1h: 8.0, output: 20.0 }),
    ("claude-sonnet-5", Price { input: 2.0, cache_read: 0.2, cache_write_5m: 2.5, cache_write_1h: 4.0, output: 10.0 }),
    ("claude-sonnet-4", SONNET_4),
    ("claude-fable-5", Price { input: 10.0, cache_read: 1.0, cache_write_5m: 12.5, cache_write_1h: 20.0, output: 50.0 }),
    ("claude-opus-5", Price { input: 5.0, cache_read: 0.5, cache_write_5m: 6.25, cache_write_1h: 10.0, output: 25.0 }),
    ("claude-opus-4", OPUS_4),
    ("claude-haiku-4-5", Price { input: 1.0, cache_read: 0.1, cache_write_5m: 1.25, cache_write_1h: 2.0, output: 5.0 }),
    ("gpt-6.3-astra", Price { input: 8.0, cache_read: 0.4, cache_write_5m: 10.0, cache_write_1h: 10.0, output: 40.0 }),
    ("gpt-6.2-astra", Price { input: 8.0, cache_read: 0.4, cache_write_5m: 10.0, cache_write_1h: 10.0, output: 40.0 }),
    ("gpt-6.1-terra", Price { input: 1.0, cache_read: 0.05, cache_write_5m: 1.25, cache_write_1h: 1.25, output: 5.0 }),
    ("gpt-6.2-sol", Price { input: 2.0, cache_read: 0.1, cache_write_5m: 2.5, cache_write_1h: 2.5, output: 10.0 }),
    ("gpt-6.1-sol", Price { input: 2.0, cache_read: 0.1, cache_write_5m: 2.5, cache_write_1h: 2.5, output: 10.0 }),
    ("gpt-6-astra", Price { input: 10.0, cache_read: 1.0, cache_write_5m: 12.5, cache_write_1h: 12.5, output: 50.0 }),
    ("gpt-6-luna", Price { input: 0.1, cache_read: 0.01, cache_write_5m: 0.125, cache_write_1h: 0.125, output: 0.5 }),
    ("gpt-6-sol", Price { input: 2.0, cache_read: 0.2, cache_write_5m: 2.5, cache_write_1h: 2.5, output: 10.0 }),
];

fn price_model(model: &str) -> &str {
    let date_digits = |s: &str| s.bytes().all(|b| b.is_ascii_digit());
    for (base, suffix) in model.char_indices().filter(|&(_, ch)| ch == '-').map(|(i, _)| (&model[..i], &model[i + 1..])) {
        let date = (suffix.len() == 8 && date_digits(suffix)) ||
            matches!(suffix.as_bytes(), [a, b, c, d, b'-', e, f, b'-', g, h]
                if [a, b, c, d, e, f, g, h].into_iter().all(u8::is_ascii_digit));
        if date {
            return base;
        }
    }
    let model = if model.starts_with("gemini-") {
        let family = crate::agy::family(model);
        family.strip_suffix("-tiered").unwrap_or(family)
    } else {
        model
    };
    match model {
        "gemini-4-helium" => "gemini-helium",
        "gemini-carbon" => "gemini-4-carbon",
        "gemini-3.5-flash-lite-preview" => "gemini-3.5-flash-lite",
        "gemini-3.5-flash-001" => "gemini-3.5-flash",
        _ => model,
    }
}

impl Row {
    fn price(&self) -> Option<Price> {
        let mut model = price_model(&self.model);
        let normalized;
        if self.provider == Provider::Copilot && model.starts_with("claude-") {
            normalized = model.replace('.', "-");
            model = &normalized;
        }
        let (_, base) = PRICES.iter().find(|(name, _)| *name == model)?;
        let written = if self.at >= GEMINI_4_CACHE_WRITES && matches!(model, "gemini-4-carbon" | "gemini-4-neon" | "gemini-4-hydrogen" | "gemini-helium") { 1.25 } else { 1.0 };
        let mut prompt = 1.0;
        let mut output = 1.0;
        let multiplier = match self.provider {
            Provider::Claude => {
                if model == "claude-haiku-5-5" && self.tokens.prompt() > 100_000 {
                    prompt = 5.0;
                    output = 5.0;
                }
                if self.pricing.us && matches!(model,
                    "claude-opus-4-6" | "claude-opus-4-7" | "claude-opus-4-8" | "claude-sonnet-4-6"
                    | "claude-opus-5" | "claude-opus-5-5" | "claude-opus-5-6"
                    | "claude-sonnet-5" | "claude-sonnet-5-5" | "claude-sonnet-5-6" | "claude-haiku-5-5"
                    | "claude-fable-5" | "claude-fable-5-1" | "claude-fable-5-2"
                    | "claude-mythos-5" | "claude-mythos-5-1" | "claude-mythos-5-2")
                {
                    prompt *= 1.1;
                    output *= 1.1;
                }
                match self.pricing.tier {
                    Tier::Standard => 1.0,
                    Tier::Fast if matches!(model, "claude-fable-5-2" | "claude-mythos-5-2" | "claude-opus-5" | "claude-opus-5-5" | "claude-opus-5-6") => 2.0,
                    _ => return None,
                }
            }
            Provider::Codex => {
                if self.tokens.prompt() > 272_000 {
                    prompt = 2.0;
                    output = 1.5;
                }
                match self.pricing.tier {
                    Tier::Standard => 1.0,
                    Tier::Fast => 2.0,
                    Tier::Ultrafast if matches!(model, "gpt-6.2-astra" | "gpt-6.2-sol") => {
                        if self.at < CODEX_ULTRAFAST_PROMO_END { 3.0 } else { 6.0 }
                    }
                    Tier::Ultrafast if matches!(model, "gpt-6-astra" | "gpt-6.1-sol") => 6.0,
                    _ => return None,
                }
            }
            Provider::Agy if matches!(model, "gemini-3.8-flash" | "gemini-3.6-flash") && self.at < GEMINI_38_FLASH_2027 => 0.5,
            Provider::Agy if model == "gemini-3.1-pro-preview" && self.tokens.prompt() > 200_000 => {
                prompt = 2.0;
                output = 1.5;
                1.0
            }
            Provider::Agy | Provider::Copilot => 1.0,
        };
        Some(Price {
            input: base.input * prompt * multiplier,
            cache_read: base.cache_read * prompt * multiplier,
            cache_write_5m: base.cache_write_5m * prompt * multiplier * written,
            cache_write_1h: base.cache_write_1h * prompt * multiplier * written,
            output: base.output * output * multiplier,
        })
    }

    pub fn cost(&self) -> Option<Cost> {
        let p = self.price()?;
        let tokens = &self.tokens;
        let w1h = tokens.cache_write_1h.min(tokens.cache_write);
        let w5m = tokens.cache_write.saturating_sub(w1h);
        Some(Cost {
            input: tokens.input as f64 * p.input / 1_000_000.0,
            cache_read: tokens.cache_read as f64 * p.cache_read / 1_000_000.0,
            cache_write: (w5m as f64 * p.cache_write_5m + w1h as f64 * p.cache_write_1h) / 1_000_000.0,
            output: tokens.output as f64 * p.output / 1_000_000.0,
        })
    }

    pub fn cache_savings(&self) -> Option<f64> {
        let p = self.price()?;
        Some(self.tokens.cache_read as f64 * (p.input - p.cache_read) / 1_000_000.0)
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct Cache {
    version: u32,
    files: HashMap<String, CachedFile>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct CachedFile {
    stamp: FileStamp,
    wal: Option<FileStamp>,
    data: CachedData,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
enum CachedData {
    Claude {
        sessions: Vec<String>,
        models: Vec<String>,
        entries: Vec<ClaudeEntry>,
    },
    Codex(CodexRollout),
    Rows(Vec<Row>),
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct ClaudeEntry {
    k: u64,
    s: u32,
    m: u16,
    at: i64,
    t: Tokens,
    pricing: Pricing,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct FileStamp {
    size: u64,
    mtime_secs: i64,
    mtime_nanos: u32,
}

impl FileStamp {
    fn from_meta(meta: &fs::Metadata) -> Self {
        let dur = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .unwrap_or_default();
        Self {
            size: meta.len(),
            mtime_secs: dur.as_secs() as i64,
            mtime_nanos: dur.subsec_nanos(),
        }
    }

}

impl Cache {
    fn read(&mut self, path: &Path, stamp: FileStamp, wal: Option<FileStamp>, dirty: &mut bool, parse: impl FnOnce() -> io::Result<CachedData>) -> Option<&CachedData> {
        let key = path.to_string_lossy().into_owned();
        let fresh = self.files.get(&key).is_some_and(|file| file.stamp == stamp && file.wal == wal);
        if !fresh && let Ok(data) = parse() {
            *dirty = true;
            self.files.insert(key.clone(), CachedFile { stamp, wal, data });
        }
        self.files.get(&key).map(|file| &file.data)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Used {
    pub tokens: [u64; 2],
    pub priced: [Option<(u64, f64)>; 2],
}

pub fn session_cost(rows: &[Row], sessions: &[(String, i64)], used: u64) -> Option<(u64, f64)> {
    let since: HashMap<&str, i64> = sessions.iter().map(|(id, at)| (id.as_str(), *at)).collect();
    let (mut tokens, mut dollars) = (0u64, 0.0);
    for row in rows.iter().filter(|row| row.tokens.total() > 0 && since.get(row.session.as_str()).is_some_and(|at| row.at >= *at)) {
        tokens = tokens.saturating_add(row.tokens.total());
        let cost = row.cost()?;
        dollars += cost.input + cost.cache_read + cost.cache_write + cost.output;
    }
    (used > 0 && tokens as f64 >= used as f64 * 0.95).then_some((tokens, dollars))
}

pub fn scan(home: &Path, homes: &Homes, store: &Store, since_unix: i64) -> io::Result<Vec<Row>> {
    let mut cache = load_cache(store);
    let (mut dirty, mut saved) = (false, Instant::now());

    let mut claude_files = Vec::new();
    let claude_root = homes.claude.join("projects");
    collect_files(&claude_root, "jsonl", true, &mut claude_files)?;
    claude_files.sort();

    let mut codex_files = Vec::new();
    collect_files(&homes.codex.join("sessions"), "jsonl", true, &mut codex_files)?;
    collect_files(&homes.codex.join("archived_sessions"), "jsonl", false, &mut codex_files)?;
    codex_files.sort();

    let mut agy_files = Vec::new();
    collect_files(&home.join(".gemini/antigravity-cli/conversations"), "db", false, &mut agy_files)?;
    let mut confined = Vec::new();
    for thread in fs::read_dir(store.dir().join("agy")).into_iter().flatten().flatten() {
        collect_files(&thread.path().join("gemini/antigravity-cli/conversations"), "db", false, &mut confined)?;
    }
    confined.sort();
    agy_files.extend(confined);
    let seen: HashSet<_> = claude_files.iter().chain(&codex_files).chain(&agy_files).map(|path| path.to_string_lossy()).collect();

    let mut claude: HashMap<u64, Row> = HashMap::new();
    for path in &claude_files {
        keep_scan(store, &cache, &mut dirty, &mut saved);
        let Ok(meta) = fs::metadata(path) else { continue };
        let stamp = FileStamp::from_meta(&meta);
        if stamp.mtime_secs < since_unix {
            continue;
        }
        let data = cache.read(path, stamp, None, &mut dirty, || {
            let parent = claude_parent_session(path, &claude_root);
            parse_claude_file(path, parent.as_deref())
        });
        let Some(CachedData::Claude { sessions, models, entries }) = data else { continue };
        for entry in entries {
            let row = claude.entry(entry.k).or_insert_with(|| Row {
                provider: Provider::Claude,
                session: sessions.get(entry.s as usize).cloned().unwrap_or_default(),
                model: models.get(entry.m as usize).cloned().unwrap_or_default(),
                at: entry.at,
                tokens: entry.t,
                pricing: entry.pricing,
            });
            if entry.t.output > row.tokens.output {
                row.session = sessions.get(entry.s as usize).cloned().unwrap_or_default();
                row.model = models.get(entry.m as usize).cloned().unwrap_or_default();
                row.at = entry.at;
            }
            row.tokens.merge_snapshot(entry.t);
            row.pricing.merge_claude(entry.pricing);
        }
    }
    let mut rows: Vec<Row> = claude.into_values().collect();

    let mut codex = HashMap::new();
    let mut read_paths = Vec::new();
    for path in &codex_files {
        keep_scan(store, &cache, &mut dirty, &mut saved);
        let Ok(meta) = fs::metadata(path) else { continue };
        let stamp = FileStamp::from_meta(&meta);
        if stamp.mtime_secs < since_unix {
            continue;
        }
        let data = cache.read(path, stamp, None, &mut dirty, || parse_codex_file(path, stamp.mtime_secs).map(CachedData::Codex));
        if let Some(CachedData::Codex(rollout)) = data {
            let rank = (stamp.size, stamp.mtime_secs, stamp.mtime_nanos);
            let chosen = codex.entry(rollout.session.clone()).or_insert((rank, path));
            if rank > chosen.0 {
                *chosen = (rank, path);
            }
            read_paths.push(path);
        }
    }
    let older_parents: Vec<&PathBuf> = read_paths.iter().filter_map(|path| match &cache.files[&*path.to_string_lossy()].data {
        CachedData::Codex(fork) if fork.inherited_counts.is_none() => fork.parent.as_deref().filter(|id| !codex.contains_key(*id)),
        _ => None,
    }).filter_map(|id| codex_files.iter().find(|p| p.file_name().is_some_and(|name| name.to_string_lossy().contains(id)))).collect();
    let mut older = HashMap::new();
    for path in older_parents {
        let Ok(meta) = fs::metadata(path) else { continue };
        let stamp = FileStamp::from_meta(&meta);
        if let Some(CachedData::Codex(rollout)) = cache.read(path, stamp, None, &mut dirty, || parse_codex_file(path, stamp.mtime_secs).map(CachedData::Codex)) {
            older.insert(rollout.session.clone(), path);
        }
    }
    let rollout_at = |path: &Path| match &cache.files[&*path.to_string_lossy()].data {
        CachedData::Codex(rollout) => rollout,
        _ => unreachable!(),
    };
    let mut responses: HashMap<&str, (&Row, bool)> = HashMap::new();
    for path in read_paths {
        let rollout = rollout_at(path);
        for record in &rollout.records {
            let original = record.row.session == rollout.session;
            if !original && rollout.parent.is_some() {
                continue;
            }
            let chosen = responses.entry(&record.id).or_insert((&record.row, original));
            if original && !chosen.1 {
                *chosen = (&record.row, true);
            }
        }
    }
    rows.extend(responses.into_values().map(|(row, _)| row.clone()));
    for (_, path) in codex.values() {
        let rollout = rollout_at(path);
        let parent = rollout.parent.as_ref().and_then(|id| codex.get(id).map(|(_, path)| *path).or_else(|| older.get(id).copied())).map(|path| rollout_at(path));
        let inherited = rollout.inherited_counts.unwrap_or_else(|| parent.map_or(0, |parent| {
            rollout.counts.iter().zip(&parent.counts)
                .take_while(|(a, b)| a.total == b.total && a.last == b.last)
                .count()
        }));
        rows.extend(rollout.counts[inherited..].iter().map(|count| count.row.clone()));
    }

    let mut counted = HashSet::new();
    for path in &agy_files {
        keep_scan(store, &cache, &mut dirty, &mut saved);
        let Ok((stamp, wal)) = sqlite_stamp(path) else { continue };
        let modified = wal.map_or(stamp.mtime_secs, |wal| wal.mtime_secs.max(stamp.mtime_secs));
        if modified < since_unix {
            continue;
        }
        let data = cache.read(path, stamp, wal, &mut dirty, || {
            let immutable = wal.is_none() && sqlite_uses_wal(path)?;
            let rows = parse_agy_file(path, modified, immutable).ok_or_else(|| io::Error::other("Could not read an Antigravity database"))?;
            if immutable && sqlite_stamp(path)? != (stamp, wal) {
                return Err(io::Error::other("An Antigravity database changed during the scan. Try again."));
            }
            Ok(CachedData::Rows(rows))
        });
        if let Some(CachedData::Rows(parsed)) = data {
            let reply = |row: &Row| (row.session.clone(), row.at, row.model.clone());
            let fresh: Vec<_> = parsed.iter().filter(|row| !counted.contains(&reply(row))).cloned().collect();
            counted.extend(fresh.iter().map(reply));
            rows.extend(fresh);
        }
    }

    let before = cache.files.len();
    cache.files.retain(|path, _| seen.contains(path.as_str()));
    if dirty || cache.files.len() != before {
        save_cache(store, &cache);
    }

    let copilot = store.copilot_usage_path();
    if copilot.try_exists()? {
        for_each_line(&copilot, |line| {
            if let Ok(row) = serde_json::from_slice::<Row>(line)
                && row.provider == Provider::Copilot && row.at >= since_unix
            {
                rows.push(row);
            }
        })?;
    }

    rows.retain(|row| row.at >= since_unix && !row.tokens.is_empty());
    rows.sort_by(|a, b| a.at.cmp(&b.at)
        .then_with(|| provider_order(a.provider).cmp(&provider_order(b.provider)))
        .then_with(|| a.session.cmp(&b.session))
        .then_with(|| a.model.cmp(&b.model)));
    Ok(rows)
}

fn provider_order(p: Provider) -> u8 {
    match p {
        Provider::Claude => 0,
        Provider::Codex => 1,
        Provider::Agy => 2,
        Provider::Copilot => 3,
    }
}

fn load_cache(store: &Store) -> Cache {
    store
        .load_usage_cache()
        .and_then(|bytes| serde_json::from_slice::<Cache>(&bytes).ok())
        .filter(|c| c.version == CACHE_VERSION)
        .unwrap_or_else(|| Cache { version: CACHE_VERSION, files: HashMap::new() })
}

fn keep_scan(store: &Store, cache: &Cache, dirty: &mut bool, saved: &mut Instant) {
    if *dirty && saved.elapsed() >= SAVE_EVERY {
        save_cache(store, cache);
        (*dirty, *saved) = (false, Instant::now());
    }
}

fn save_cache(store: &Store, cache: &Cache) {
    if let Ok(bytes) = serde_json::to_vec(cache) {
        store.save_usage_cache(bytes);
    }
}

fn collect_files(dir: &Path, ext: &str, recursive: bool, out: &mut Vec<PathBuf>) -> io::Result<()> {
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error),
    };
    for entry in entries {
        let Ok(entry) = entry else { continue };
        let Ok(ft) = entry.file_type() else { continue };
        let path = entry.path();
        if ft.is_dir() {
            if recursive {
                let _ = collect_files(&path, ext, true, out);
            }
        } else if ft.is_file() && path.extension().and_then(|e| e.to_str()) == Some(ext) {
            out.push(path);
        }
    }
    Ok(())
}

fn for_each_line<F: FnMut(&[u8])>(path: &Path, mut on_line: F) -> std::io::Result<()> {
    let file = fs::File::open(path)?;
    let mut reader = BufReader::with_capacity(64 * 1024, file);
    let mut buf = Vec::new();
    loop {
        buf.clear();
        let n = (&mut reader).take(MAX_LINE_BYTES).read_until(b'\n', &mut buf)?;
        if n == 0 {
            break;
        }
        if n as u64 == MAX_LINE_BYTES && !buf.ends_with(b"\n") {
            reader.skip_until(b'\n')?;
            buf.clear();
        }
        if buf.ends_with(b"\n") {
            buf.pop();
        }
        if buf.ends_with(b"\r") {
            buf.pop();
        }
        if !buf.is_empty() {
            on_line(&buf);
        }
        if buf.capacity() > 1024 * 1024 {
            buf.shrink_to(64 * 1024);
        }
    }
    Ok(())
}

fn contains_bytes(haystack: &[u8], needle: &[u8]) -> bool {
    let Some((&first, rest)) = needle.split_first() else { return true };
    let mut start = 0;
    while let Some(pos) = haystack[start..].iter().position(|&b| b == first) {
        let idx = start + pos;
        let tail = &haystack[idx + 1..];
        if tail.len() < rest.len() {
            return false;
        }
        if tail[..rest.len()] == *rest {
            return true;
        }
        start = idx + 1;
    }
    false
}

fn parse_json_line(line: &[u8]) -> Option<Value> {
    if let Ok(v) = serde_json::from_slice::<Value>(line) {
        return Some(v);
    }
    let lossy = String::from_utf8_lossy(line);
    serde_json::from_str::<Value>(&lossy).ok()
}

fn fnv1a_pair(a: &str, b: &str) -> u64 {
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    for byte in a.bytes().chain(std::iter::once(0)).chain(b.bytes()) {
        h ^= u64::from(byte);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    h
}

fn intern_u32(list: &mut Vec<String>, map: &mut HashMap<String, u32>, val: &str) -> u32 {
    if let Some(&idx) = map.get(val) {
        return idx;
    }
    let idx = list.len() as u32;
    list.push(val.to_string());
    map.insert(val.to_string(), idx);
    idx
}

fn intern_u16(list: &mut Vec<String>, map: &mut HashMap<String, u16>, val: &str) -> u16 {
    if let Some(&idx) = map.get(val) {
        return idx;
    }
    let idx = list.len().min(u16::MAX as usize) as u16;
    if list.len() <= u16::MAX as usize {
        list.push(val.to_string());
        map.insert(val.to_string(), idx);
    }
    idx
}

fn claude_parent_session(path: &Path, projects_root: &Path) -> Option<String> {
    let rel = path.strip_prefix(projects_root).ok()?;
    let comps: Vec<&str> = rel.components().filter_map(|c| c.as_os_str().to_str()).collect();
    for (i, part) in comps.iter().enumerate() {
        if *part == "subagents" && i >= 2 {
            return Some(comps[i - 1].to_string());
        }
    }
    None
}

fn parse_claude_file(path: &Path, parent_session: Option<&str>) -> std::io::Result<CachedData> {
    let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or_default().to_string();
    let mut sessions = Vec::new();
    let mut session_map = HashMap::new();
    let mut models = Vec::new();
    let mut model_map = HashMap::new();
    let mut by_key: HashMap<u64, ClaudeEntry> = HashMap::new();
    let mut line_no = 0u64;

    for_each_line(path, |line| {
        line_no += 1;
        if !contains_bytes(line, b"\"assistant\"") || !contains_bytes(line, b"\"usage\"") {
            return;
        }
        let Some(v) = parse_json_line(line) else { return };
        if v.get("type").and_then(Value::as_str) != Some("assistant") {
            return;
        }
        let Some(msg) = v.get("message") else { return };
        let Some(model) = msg.get("model").and_then(Value::as_str) else { return };
        if model.is_empty() || model == "<synthetic>" {
            return;
        }
        let Some(usage) = msg.get("usage").and_then(Value::as_object) else { return };
        let Some(ts) = v.get("timestamp").and_then(Value::as_str).and_then(parse_iso_utc) else {
            return;
        };

        let tokens = Tokens {
            input: usage.get("input_tokens").and_then(Value::as_u64).unwrap_or(0),
            cache_read: usage.get("cache_read_input_tokens").and_then(Value::as_u64).unwrap_or(0),
            cache_write: usage.get("cache_creation_input_tokens").and_then(Value::as_u64).unwrap_or(0),
            cache_write_1h: usage
                .get("cache_creation")
                .and_then(|c| c.get("ephemeral_1h_input_tokens"))
                .and_then(Value::as_u64)
                .unwrap_or(0),
            output: usage.get("output_tokens").and_then(Value::as_u64).unwrap_or(0),
            thinking: usage
                .get("output_tokens_details")
                .and_then(|d| d.get("thinking_tokens"))
                .and_then(Value::as_u64)
                .unwrap_or(0),
        };
        if tokens.is_empty() {
            return;
        }

        let session = parent_session
            .or_else(|| v.get("sessionId").and_then(Value::as_str).filter(|s| !s.is_empty()))
            .unwrap_or(&stem);
        let msg_id = msg.get("id").and_then(Value::as_str).unwrap_or("");
        let req_id = v.get("requestId").and_then(Value::as_str).unwrap_or("");
        let key = if !msg_id.is_empty() {
            fnv1a_pair("message", msg_id)
        } else if !req_id.is_empty() {
            fnv1a_pair("request", req_id)
        } else {
            fnv1a_pair(&format!("{}:{line_no}", path.display()), model)
        };
        let pricing = Pricing {
            tier: if usage.get("speed").and_then(Value::as_str) == Some("fast") { Tier::Fast } else { Tier::Standard },
            us: usage.get("inference_geo").and_then(Value::as_str) == Some("us"),
        };

        let entry = by_key.entry(key).or_insert_with(|| ClaudeEntry {
            k: key,
            s: intern_u32(&mut sessions, &mut session_map, session),
            m: intern_u16(&mut models, &mut model_map, model),
            at: ts,
            t: tokens,
            pricing,
        });
        if tokens.output > entry.t.output {
            entry.s = intern_u32(&mut sessions, &mut session_map, session);
            entry.m = intern_u16(&mut models, &mut model_map, model);
            entry.at = ts;
        }
        entry.t.merge_snapshot(tokens);
        entry.pricing.merge_claude(pricing);
    })?;

    let mut entries: Vec<ClaudeEntry> = by_key.into_values().collect();
    entries.sort_by_key(|e| (e.at, e.k));
    Ok(CachedData::Claude { sessions, models, entries })
}

impl Pricing {
    fn merge_claude(&mut self, other: Self) {
        if other.tier == Tier::Fast {
            self.tier = Tier::Fast;
        }
        self.us |= other.us;
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
struct CodexUsage {
    input: u64,
    cached: u64,
    cache_write: u64,
    output: u64,
    reasoning: u64,
}

impl CodexUsage {
    fn from_value(v: &Value) -> Option<Self> {
        let obj = v.as_object()?;
        Some(Self {
            input: obj.get("input_tokens").and_then(Value::as_u64).unwrap_or(0),
            cached: obj.get("cached_input_tokens").and_then(Value::as_u64).unwrap_or(0),
            cache_write: obj.get("cache_write_input_tokens").and_then(Value::as_u64).unwrap_or(0),
            output: obj.get("output_tokens").and_then(Value::as_u64).unwrap_or(0),
            reasoning: obj.get("reasoning_output_tokens").and_then(Value::as_u64).unwrap_or(0),
        })
    }

    fn went_down_from(&self, prev: &Self) -> bool {
        self.input < prev.input
            || self.cached < prev.cached
            || self.cache_write < prev.cache_write
            || self.output < prev.output
            || self.reasoning < prev.reasoning
    }

    fn plus(&self, more: &Self) -> Self {
        Self {
            input: self.input.saturating_add(more.input),
            cached: self.cached.saturating_add(more.cached),
            cache_write: self.cache_write.saturating_add(more.cache_write),
            output: self.output.saturating_add(more.output),
            reasoning: self.reasoning.saturating_add(more.reasoning),
        }
    }

    fn delta_from(&self, prev: &Self) -> Self {
        Self {
            input: self.input.saturating_sub(prev.input),
            cached: self.cached.saturating_sub(prev.cached),
            cache_write: self.cache_write.saturating_sub(prev.cache_write),
            output: self.output.saturating_sub(prev.output),
            reasoning: self.reasoning.saturating_sub(prev.reasoning),
        }
    }

    fn into_tokens(self) -> Tokens {
        Tokens {
            input: self.input.saturating_sub(self.cached.saturating_add(self.cache_write)),
            cache_read: self.cached,
            cache_write: self.cache_write,
            cache_write_1h: 0,
            output: self.output,
            thinking: self.reasoning,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct CodexRollout {
    session: String,
    parent: Option<String>,
    inherited_counts: Option<usize>,
    counts: Vec<CodexCount>,
    records: Vec<CodexRecord>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct CodexCount {
    total: Option<CodexUsage>,
    last: Option<CodexUsage>,
    row: Row,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct CodexRecord {
    id: String,
    row: Row,
}

fn parse_codex_file(path: &Path, fallback_ts: i64) -> io::Result<CodexRollout> {
    let mut rollout = CodexRollout {
        session: path.file_stem().and_then(|s| s.to_str()).unwrap_or_default().to_string(),
        parent: None,
        inherited_counts: None,
        counts: Vec::new(),
        records: Vec::new(),
    };
    let mut session_meta = false;
    let mut model = String::new();
    let mut tier = Tier::Standard;
    let mut prev_total: Option<CodexUsage> = None;
    let mut pending_records = CodexUsage::default();
    let mut response_ids = HashSet::new();

    for_each_line(path, |line| {
        if ![b"\"session_meta\"".as_slice(), b"\"turn_context\"", b"\"token_count\"", b"\"token_usage_record\"", b"\"thread_settings_applied\"", b"\"session_configured\""]
            .iter().any(|needle| contains_bytes(line, needle))
        {
            return;
        }
        let Some(v) = parse_json_line(line) else { return };
        let payload = &v["payload"];
        let at = v["timestamp"].as_str().and_then(parse_iso_utc).unwrap_or(fallback_ts);
        let kind = v["type"].as_str();
        match kind {
            Some("session_meta") if !session_meta => {
                if let Some(id) = payload["id"].as_str().filter(|s| !s.is_empty()) {
                    rollout.session = id.into();
                    session_meta = true;
                }
                rollout.parent = payload["forked_from_id"].as_str().filter(|id| !id.is_empty()).map(str::to_owned);
            }
            Some("turn_context") => {
                if let Some(m) = payload["model"].as_str().filter(|s| !s.is_empty()) {
                    model = m.into();
                }
                if let Some(service_tier) = payload.get("service_tier") {
                    tier = Tier::codex(service_tier);
                }
            }
            Some("token_usage_record") => {
                let Some(id) = payload["response_id"].as_str().filter(|id| !id.is_empty()) else { return };
                let Some(usage) = CodexUsage::from_value(&payload["usage"]) else { return };
                if !response_ids.insert(id.to_string()) {
                    return;
                }
                let session = payload["thread_id"].as_str().filter(|id| !id.is_empty()).unwrap_or(&rollout.session);
                let model = payload["model"].as_str().filter(|m| !m.is_empty()).unwrap_or(&model);
                pending_records = pending_records.plus(&usage);
                rollout.records.push(CodexRecord {
                    id: id.into(),
                    row: Row {
                        provider: Provider::Codex, session: session.into(), at, model: model.into(),
                        tokens: usage.into_tokens(), pricing: Pricing { tier, us: false },
                    },
                });
            }
            Some("event_msg") => match payload["type"].as_str() {
                Some("thread_settings_applied") => {
                    if rollout.parent.is_some() && payload["thread_id"].as_str() == Some(rollout.session.as_str()) {
                        rollout.inherited_counts.get_or_insert(rollout.counts.len());
                    }
                    let settings = &payload["thread_settings"];
                    if let Some(m) = settings["model"].as_str().filter(|s| !s.is_empty()) {
                        model = m.into();
                    }
                    tier = Tier::codex(&settings["service_tier"]);
                }
                Some("session_configured") => tier = Tier::codex(&payload["service_tier"]),
                Some("token_count") => {
                    let info = &payload["info"];
                    let total = CodexUsage::from_value(&info["total_token_usage"]);
                    let last = CodexUsage::from_value(&info["last_token_usage"]);
                    let delta = match (total, last) {
                        (Some(t), _) => {
                            let delta = match prev_total {
                                Some(prev) if !t.went_down_from(&prev) => t.delta_from(&prev),
                                _ => last.unwrap_or(t),
                            };
                            prev_total = Some(t);
                            delta
                        }
                        (None, Some(last)) => {
                            prev_total = Some(prev_total.unwrap_or_default().plus(&last));
                            last
                        }
                        (None, None) => return,
                    };
                    let tokens = delta.delta_from(&pending_records).into_tokens();
                    pending_records = pending_records.delta_from(&delta);
                    rollout.counts.push(CodexCount {
                        total, last,
                        row: Row {
                            provider: Provider::Codex, session: rollout.session.clone(), at, model: model.clone(),
                            tokens, pricing: Pricing { tier, us: false },
                        },
                    });
                }
                _ => {}
            },
            _ => {}
        }
    })?;
    Ok(rollout)
}

fn sqlite_stamp(path: &Path) -> io::Result<(FileStamp, Option<FileStamp>)> {
    let stamp = FileStamp::from_meta(&fs::metadata(path)?);
    let mut wal = path.as_os_str().to_os_string();
    wal.push("-wal");
    let wal = match fs::metadata(wal) {
        Ok(meta) => Some(FileStamp::from_meta(&meta)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => None,
        Err(error) => return Err(error),
    };
    Ok((stamp, wal))
}

fn sqlite_uses_wal(path: &Path) -> io::Result<bool> {
    let mut header = [0; 20];
    let mut file = fs::File::open(path)?;
    match file.read_exact(&mut header) {
        Ok(()) => Ok(&header[..16] == b"SQLite format 3\0" && header[18..] == [2, 2]),
        Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => Ok(false),
        Err(error) => Err(error),
    }
}

fn sqlite_ro_uri(path: &Path, immutable: bool) -> String {
    let raw = path.to_string_lossy();
    let mut out = String::with_capacity(raw.len() + 16);
    out.push_str("file:");
    for ch in raw.chars() {
        match ch {
            '%' => out.push_str("%25"),
            '?' => out.push_str("%3f"),
            '#' => out.push_str("%23"),
            ' ' => out.push_str("%20"),
            _ => out.push(ch),
        }
    }
    out.push_str(if immutable { "?mode=ro&immutable=1" } else { "?mode=ro" });
    out
}

fn run_sqlite(uri: &str, sql: &str) -> Option<String> {
    let mut cmd = Command::new(SQLITE_BIN);
    cmd.args(["-readonly", "-separator", "|", uri, sql]);
    let (status, out, _) = run_capped(&mut cmd, SQLITE_TIMEOUT, SQLITE_MAX_BYTES).ok()?;
    if !status.success() || out.len() >= SQLITE_MAX_BYTES {
        return None;
    }
    String::from_utf8(out).ok()
}

fn sqlite_rows(uri: &str, query: &str, mut on_row: impl FnMut(&str)) -> Option<()> {
    let mut offset = 0;
    loop {
        let out = run_sqlite(uri, &format!("{query} LIMIT {SQLITE_PAGE} OFFSET {offset};"))?;
        out.lines().for_each(&mut on_row);
        if out.lines().count() < SQLITE_PAGE {
            return Some(());
        }
        offset += SQLITE_PAGE;
    }
}

fn decode_hex(s: &str) -> Option<Vec<u8>> {
    let s = s.trim();
    if !s.len().is_multiple_of(2) {
        return None;
    }
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len() / 2);
    let hex_val = |b: u8| -> Option<u8> {
        match b {
            b'0'..=b'9' => Some(b - b'0'),
            b'a'..=b'f' => Some(b - b'a' + 10),
            b'A'..=b'F' => Some(b - b'A' + 10),
            _ => None,
        }
    };
    for pair in bytes.as_chunks::<2>().0 {
        out.push((hex_val(pair[0])? << 4) | hex_val(pair[1])?);
    }
    Some(out)
}

fn read_varint(data: &[u8], pos: &mut usize) -> Option<u64> {
    let mut val = 0u64;
    let mut shift = 0u32;
    loop {
        let byte = *data.get(*pos)?;
        *pos += 1;
        val |= u64::from(byte & 0x7f) << shift;
        if byte & 0x80 == 0 {
            return Some(val);
        }
        shift += 7;
        if shift >= 64 {
            return None;
        }
    }
}

enum ProtoVal<'a> {
    Varint(u64),
    Bytes(&'a [u8]),
    Other,
}

fn for_each_proto_field(data: &[u8], mut f: impl FnMut(u64, ProtoVal<'_>)) {
    let mut pos = 0;
    while pos < data.len() {
        let Some(tag) = read_varint(data, &mut pos) else { break };
        let field = tag >> 3;
        let wire = tag & 0x07;
        if field == 0 {
            break;
        }
        match wire {
            0 => {
                let Some(v) = read_varint(data, &mut pos) else { break };
                f(field, ProtoVal::Varint(v));
            }
            1 => {
                if data.len().saturating_sub(pos) < 8 {
                    break;
                }
                pos += 8;
                f(field, ProtoVal::Other);
            }
            2 => {
                let Some(len) = read_varint(data, &mut pos) else { break };
                let Ok(len) = usize::try_from(len) else { break };
                if data.len().saturating_sub(pos) < len {
                    break;
                }
                let slice = &data[pos..pos + len];
                pos += len;
                f(field, ProtoVal::Bytes(slice));
            }
            5 => {
                if data.len().saturating_sub(pos) < 4 {
                    break;
                }
                pos += 4;
                f(field, ProtoVal::Other);
            }
            _ => break,
        }
    }
}

fn parse_agy_usage(blob: &[u8]) -> (String, Tokens) {
    let mut model = String::new();
    let mut tokens = Tokens::default();
    for_each_proto_field(blob, |field, val| {
        if field == 1
            && let ProtoVal::Bytes(outer) = val
        {
            for_each_proto_field(outer, |inner_field, inner_val| match (inner_field, inner_val) {
                (4, ProtoVal::Bytes(usage)) => {
                    for_each_proto_field(usage, |uf, uv| {
                        if let ProtoVal::Varint(n) = uv {
                            match uf {
                                2 => tokens.input = n,
                                3 => tokens.output = n,
                                4 => tokens.cache_write = n,
                                5 => tokens.cache_read = n,
                                9 => tokens.thinking = n,
                                _ => {}
                            }
                        }
                    });
                }
                (19, ProtoVal::Bytes(m)) => {
                    model = String::from_utf8_lossy(m).into_owned();
                }
                _ => {}
            });
        }
    });
    (model, tokens)
}

fn as_proto_timestamp(data: &[u8]) -> Option<i64> {
    if data.is_empty() {
        return None;
    }
    let mut pos = 0;
    let mut seconds = None;
    let mut nanos_ok = true;
    while pos < data.len() {
        let tag = read_varint(data, &mut pos)?;
        let field = tag >> 3;
        let wire = tag & 0x07;
        match (field, wire) {
            (1, 0) => {
                let v = read_varint(data, &mut pos)? as i64;
                if !(MIN_TIMESTAMP..=MAX_TIMESTAMP).contains(&v) {
                    return None;
                }
                seconds = Some(v);
            }
            (2, 0) => {
                let v = read_varint(data, &mut pos)?;
                if v >= 1_000_000_000 {
                    nanos_ok = false;
                }
            }
            _ => return None,
        }
    }
    if nanos_ok { seconds } else { None }
}

fn find_proto_timestamp(data: &[u8], depth: u8) -> Option<i64> {
    if depth > 6 {
        return None;
    }
    if let Some(ts) = as_proto_timestamp(data) {
        return Some(ts);
    }
    let mut found = None;
    for_each_proto_field(data, |_, val| {
        if found.is_none()
            && let ProtoVal::Bytes(sub) = val
        {
            found = find_proto_timestamp(sub, depth + 1);
        }
    });
    found
}

fn query_step_timestamps(uri: &str) -> Option<(HashMap<i64, i64>, Option<i64>)> {
    let mut by_idx = HashMap::new();
    let mut first = None;
    let columns = run_sqlite(uri, "SELECT name FROM pragma_table_info('steps');")?;
    if columns.lines().any(|name| name == "idx") {
        sqlite_rows(uri, "SELECT idx, hex(metadata) FROM steps WHERE metadata IS NOT NULL ORDER BY idx", |line| {
            let Some((idx, hex)) = line.trim_end().split_once('|') else { return };
            let Ok(idx) = idx.parse::<i64>() else { return };
            if let Some(ts) = decode_hex(hex).and_then(|bytes| find_proto_timestamp(&bytes, 0)) {
                first.get_or_insert(ts);
                by_idx.insert(idx, ts);
            }
        })?;
    } else if columns.lines().any(|name| name == "metadata") {
        sqlite_rows(uri, "SELECT hex(metadata) FROM steps WHERE metadata IS NOT NULL", |line| {
            if first.is_none() {
                first = decode_hex(line).and_then(|bytes| find_proto_timestamp(&bytes, 0));
            }
        })?;
    }
    Some((by_idx, first))
}

fn parse_agy_file(path: &Path, fallback_ts: i64, immutable: bool) -> Option<Vec<Row>> {
    let uri = sqlite_ro_uri(path, immutable);
    let (step_ts, first_ts) = query_step_timestamps(&uri)?;
    let session = path.file_stem().and_then(|s| s.to_str()).unwrap_or_default().to_string();
    let mut rows = Vec::new();

    sqlite_rows(&uri, "SELECT idx, hex(data) FROM gen_metadata ORDER BY idx", |line| {
        let Some((idx_s, hex)) = line.trim_end().split_once('|') else { return };
        let Ok(idx) = idx_s.parse::<i64>() else { return };
        let Some(blob) = decode_hex(hex) else { return };
        let (model, tokens) = parse_agy_usage(&blob);
        if tokens.is_empty() {
            return;
        }
        let at = step_ts.get(&idx).copied().or(first_ts).unwrap_or(fallback_ts);
        rows.push(Row { provider: Provider::Agy, session: session.clone(), at, model, tokens, pricing: Pricing::default() });
    })?;
    rows.sort_by_key(|row| row.at);
    Some(rows)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    static NEXT_ID: AtomicU64 = AtomicU64::new(0);

    #[test]
    fn copilot_model_names_get_the_api_price() {
        let cost = |model: &str| {
            let tokens = Tokens { input: 1_000, output: 1_000, ..Default::default() };
            Row { provider: Provider::Copilot, session: "s".into(), at: 0, model: model.into(), tokens, pricing: Default::default() }.cost()
        };
        assert!(cost("claude-sonnet-4.6").is_some());
        assert!(cost("unknown").is_none());
    }

    struct TempDir(PathBuf);

    impl TempDir {
        fn new() -> Self {
            let n = NEXT_ID.fetch_add(1, Ordering::Relaxed);
            let dir = std::env::temp_dir().join(format!("leo-usage-log-test-{}-{n}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }

        fn write(&self, rel: &str, bytes: &[u8]) -> PathBuf {
            let path = self.0.join(rel);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(&path, bytes).unwrap();
            path
        }

        fn store(&self) -> Store {
            Store::open(self.0.join("store"))
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn scan_fixture(home: &Path, store: &Store, since: i64) -> Vec<Row> {
        scan(home, &Homes::resolve(home, |_| None), store, since).unwrap()
    }

    fn encode_varint(mut v: u64, out: &mut Vec<u8>) {
        loop {
            let mut b = (v & 0x7f) as u8;
            v >>= 7;
            if v != 0 {
                b |= 0x80;
            }
            out.push(b);
            if v == 0 {
                break;
            }
        }
    }

    fn pb_varint(field: u64, v: u64, out: &mut Vec<u8>) {
        encode_varint(field << 3, out);
        encode_varint(v, out);
    }

    fn pb_bytes(field: u64, bytes: &[u8], out: &mut Vec<u8>) {
        encode_varint((field << 3) | 2, out);
        encode_varint(bytes.len() as u64, out);
        out.extend_from_slice(bytes);
    }

    fn to_hex(bytes: &[u8]) -> String {
        bytes.iter().map(|b| format!("{b:02X}")).collect()
    }

    fn build_sqlite_fixture(path: &Path, sql: &str) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let status = Command::new(SQLITE_BIN).arg(path).arg(sql).status().unwrap();
        assert!(status.success());
    }

    fn price_fixture(model: &str, tokens: &Tokens) -> Row {
        let provider = if model.starts_with("gpt-") { Provider::Codex } else if model.starts_with("gemini-") { Provider::Agy } else { Provider::Claude };
        Row { provider, session: String::new(), at: GEMINI_38_FLASH_2027, model: model.into(), tokens: *tokens, pricing: Pricing::default() }
    }

    fn cost(model: &str, tokens: &Tokens) -> Option<Cost> {
        price_fixture(model, tokens).cost()
    }

    fn cache_savings(model: &str, tokens: &Tokens) -> Option<f64> {
        price_fixture(model, tokens).cache_savings()
    }

    #[test]
    fn tokens_and_cost_math() {
        let mut t = Tokens {
            input: 1_000_000,
            cache_read: 2_000_000,
            cache_write: 500_000,
            cache_write_1h: 200_000,
            output: 100_000,
            thinking: 40_000,
        };
        assert_eq!(t.total(), 3_600_000);
        t += Tokens { input: 500_000, cache_read: 0, cache_write: 0, cache_write_1h: 0, output: 50_000, thinking: 10_000 };
        assert_eq!(t.input, 1_500_000);
        assert_eq!(t.output, 150_000);
        assert_eq!(t.thinking, 50_000);

        let sample = Tokens {
            input: 1_000_000,
            cache_read: 1_000_000,
            cache_write: 1_000_000,
            cache_write_1h: 400_000,
            output: 1_000_000,
            thinking: 0,
        };
        let c = cost("claude-opus-5-6-20260701", &sample).unwrap();
        assert!((c.input - 4.0).abs() < 1e-9);
        assert!((c.cache_read - 0.2).abs() < 1e-9);
        assert!((c.cache_write - (0.6 * 5.0 + 0.4 * 8.0)).abs() < 1e-9);
        assert!((c.output - 20.0).abs() < 1e-9);
        assert!((c.total() - 30.4).abs() < 1e-9);

        let savings = cache_savings("claude-opus-5-6-20260701", &sample).unwrap();
        assert!((savings - 3.8).abs() < 1e-9);

        let flash_lite = cost("gemini-3.5-flash-lite-preview", &sample).unwrap();
        assert!((flash_lite.input - 0.3).abs() < 1e-9);
        let flash = cost("gemini-3.5-flash-001", &sample).unwrap();
        assert!((flash.input - 1.5).abs() < 1e-9);
        let fable52 = cost("claude-fable-5-2-20260901", &sample).unwrap();
        assert!((fable52.input - 8.0).abs() < 1e-9);
        let fable5 = cost("claude-fable-5-20260101", &sample).unwrap();
        assert!((fable5.input - 10.0).abs() < 1e-9);
        assert!(cost("claude-opus-5-20260101", &sample).is_some());
        assert!(cost("gpt-6.3-astra", &sample).is_some());
        assert!(cost("unknown-model", &sample).is_none());
        assert!(cache_savings("unknown-model", &sample).is_none());
    }

    #[test]
    fn claude_price_ids_do_not_fall_through_to_other_models() {
        let tokens = Tokens { input: 1_000_000, cache_read: 1_000_000, output: 1_000_000, ..Default::default() };
        for model in ["claude-opus-4", "claude-opus-4-1-20250805"] {
            let price = cost(model, &tokens).unwrap();
            assert_eq!((price.input, price.cache_read, price.output), (15.0, 1.5, 75.0));
        }
        for model in ["claude-fable-5-1", "claude-mythos-5-1"] {
            assert_eq!(cost(model, &tokens).unwrap().cache_read, 0.25);
        }
        assert!(cost("claude-opus-4-99", &tokens).is_none());
        assert!(cost("gemini-3.5-flash-tts", &tokens).is_none());
    }

    #[test]
    fn claude_prices_haiku_requests_individually_at_the_prompt_boundary() {
        let tmp = TempDir::new();
        let mut lines = Vec::new();
        for (id, input) in [("short", 50_000), ("long", 50_001)] {
            lines.push(serde_json::json!({
                "type": "assistant", "timestamp": "2026-12-23T00:00:00Z",
                "message": {"id": id, "model": "claude-haiku-5-5", "usage": {
                    "input_tokens": input, "cache_read_input_tokens": 30_000,
                    "cache_creation_input_tokens": 20_000, "output_tokens": 1000,
                    "cache_creation": {"ephemeral_1h_input_tokens": 10_000}
                }}
            }).to_string());
        }
        tmp.write(".claude/projects/p/haiku.jsonl", lines.join("\n").as_bytes());
        let rows = scan_fixture(&tmp.0, &tmp.store(), 0);
        let total: f64 = rows.iter().map(|row| row.cost().unwrap().total()).sum();
        assert!((total - 0.0543005).abs() < 1e-9, "{total}");
        assert_eq!(rows.len(), 2);
    }

    #[test]
    fn claude_fast_us_requests_apply_both_modifiers_to_all_categories() {
        let tmp = TempDir::new();
        tmp.write(".claude/projects/p/opus.jsonl", br#"{"type":"assistant","timestamp":"2026-12-23T00:00:00Z","message":{"id":"m","model":"claude-opus-5-5","usage":{"input_tokens":1000000,"cache_read_input_tokens":1000000,"cache_creation_input_tokens":1000000,"output_tokens":1000000,"speed":"fast","inference_geo":"us"}}}"#);
        let rows = scan_fixture(&tmp.0, &tmp.store(), 0);
        let row = &rows[0];
        let price = row.cost().unwrap();
        for (actual, expected) in [(price.input, 8.8), (price.cache_read, 0.44), (price.cache_write, 11.0), (price.output, 44.0)] {
            assert!((actual - expected).abs() < 1e-9, "{actual} vs {expected}");
        }
    }

    #[test]
    fn codex_prices_long_priority_requests_as_a_whole() {
        let tmp = TempDir::new();
        tmp.write(".codex/sessions/rollout.jsonl", br#"{"type":"event_msg","timestamp":"2026-12-21T08:00:00Z","payload":{"type":"thread_settings_applied","thread_id":"s","thread_settings":{"model":"gpt-6.2-sol","service_tier":"priority"}}}
{"type":"turn_context","timestamp":"2026-12-21T08:00:01Z","payload":{"model":"gpt-6.2-sol"}}
{"type":"event_msg","timestamp":"2026-12-21T08:00:02Z","payload":{"type":"token_count","info":{"total_token_usage":{"input_tokens":272000,"cached_input_tokens":270000,"output_tokens":10000}}}}
{"type":"event_msg","timestamp":"2026-12-21T08:00:03Z","payload":{"type":"token_count","info":{"total_token_usage":{"input_tokens":544001,"cached_input_tokens":540000,"output_tokens":20000}}}}"#);
        let rows = scan_fixture(&tmp.0, &tmp.store(), 0);
        let prices: Vec<_> = rows.iter().map(|row| row.cost().unwrap().total()).collect();
        assert!((prices[0] - 0.262).abs() < 1e-9, "{prices:?}");
        assert!((prices[1] - 0.424008).abs() < 1e-9, "{prices:?}");
    }

    #[test]
    fn antigravity_model_names_find_their_published_price() {
        let tokens = Tokens { input: 1_000_000, cache_read: 1_000_000, cache_write: 1_000_000, output: 1_000_000, ..Default::default() };
        for name in ["gemini-4-helium", "gemini-helium-tiered-xhigh", "gemini-helium-low", "gemini-4-hydrogen-tiered-high", "gemini-4-hydrogen-medium", "gemini-4-hydrogen"] {
            let price = cost(name, &tokens).unwrap_or_else(|| panic!("{name} has no price"));
            assert_eq!((price.input, price.cache_read, price.output), (1.5, 0.075, 7.5), "{name}");
        }
        assert!(cost("gemini-4-unknown-high", &tokens).is_none());
        let mut row = price_fixture("gemini-4-hydrogen-high", &tokens);
        row.at = GEMINI_4_CACHE_WRITES - 1;
        assert_eq!(row.cost().unwrap().cache_write, 1.5);
        row.at = GEMINI_4_CACHE_WRITES;
        assert_eq!(row.cost().unwrap().cache_write, 1.875);
        let price = cost("gemini-3.1-pro-preview", &tokens).unwrap();
        assert_eq!((price.input, price.cache_read, price.output), (4.0, 0.4, 18.0));
    }

    #[test]
    fn every_antigravity_model_leo_offers_has_a_price() {
        let tokens = Tokens { input: 1_000, output: 1_000, ..Default::default() };
        for (model, _) in crate::state::AGY_MODELS {
            for level in ["", "-none", "-low", "-medium", "-high", "-xhigh", "-max"] {
                assert!(cost(&format!("{model}{level}"), &tokens).is_some(), "{model}{level}");
            }
        }
        let input = |tokens: u64| cost("gemini-3.1-pro-preview", &Tokens { input: tokens, ..Default::default() }).unwrap().input;
        assert!((input(200_000) - 0.4).abs() < 1e-9);
        assert!((input(200_001) - 0.800_004).abs() < 1e-9);
    }

    #[test]
    fn two_antigravity_replies_at_the_same_second_are_priced_apart() {
        let tmp = TempDir::new();
        let (mut usage, mut outer, mut root) = (Vec::new(), Vec::new(), Vec::new());
        pb_varint(2, 150_000, &mut usage);
        pb_bytes(4, &usage, &mut outer);
        pb_bytes(19, b"gemini-3.1-pro-preview", &mut outer);
        pb_bytes(1, &outer, &mut root);
        let blob = to_hex(&root);
        let db = tmp.0.join("conv.db");
        build_sqlite_fixture(&db, &format!("CREATE TABLE gen_metadata(idx INTEGER, data BLOB); CREATE TABLE steps(idx INTEGER, metadata BLOB); INSERT INTO gen_metadata VALUES(0, X'{blob}'), (1, X'{blob}');"));
        let rows = parse_agy_file(&db, GEMINI_38_FLASH_2027, false).unwrap();
        assert_eq!(rows.len(), 2);
        let input: f64 = rows.iter().map(|row| row.cost().unwrap().input).sum();
        assert!((input - 0.6).abs() < 1e-9);
    }

    #[test]
    fn gemini_38_flash_has_published_token_rates() {
        let tokens = Tokens { input: 1_000_000, cache_read: 1_000_000, output: 1_000_000, ..Default::default() };
        let price = cost("gemini-3.8-flash", &tokens).unwrap();
        assert_eq!((price.input, price.cache_read, price.output), (1.5, 0.15, 7.5));
        let mut row = price_fixture("gemini-3.8-flash", &tokens);
        row.at -= 1;
        let price = row.cost().unwrap();
        assert_eq!((price.input, price.cache_read, price.output), (0.75, 0.075, 3.75));
    }

    #[test]
    fn codex_ultrafast_promotion_ends_at_the_published_time() {
        let tokens = Tokens { input: 100_000, ..Default::default() };
        let mut row = price_fixture("gpt-6.2-sol", &tokens);
        row.pricing.tier = Tier::Ultrafast;
        row.at = CODEX_ULTRAFAST_PROMO_END - 1;
        assert!((row.cost().unwrap().input - 0.6).abs() < 1e-9);
        row.at = CODEX_ULTRAFAST_PROMO_END;
        assert!((row.cost().unwrap().input - 1.2).abs() < 1e-9);
    }

    #[test]
    fn claude_copies_combine_each_usage_field_even_without_a_request_id() {
        let tmp = TempDir::new();
        tmp.write(".claude/projects/p/a.jsonl", br#"{"type":"assistant","timestamp":"2026-12-23T00:00:00Z","message":{"id":"m","model":"claude-opus-5-5","usage":{"input_tokens":10,"output_tokens":30}}}
{"type":"assistant","timestamp":"2026-12-23T00:00:01Z","message":{"id":"m","model":"claude-opus-5-5","usage":{"output_tokens_details":{"thinking_tokens":9}}}}"#);
        tmp.write(".claude/projects/p/b.jsonl", br#"{"type":"assistant","timestamp":"2026-12-23T00:00:02Z","requestId":"req","message":{"id":"m","model":"claude-opus-5-5","usage":{"cache_read_input_tokens":20,"output_tokens":5}}}"#);
        let rows = scan_fixture(&tmp.0, &tmp.store(), 0);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].tokens, Tokens { input: 10, cache_read: 20, output: 30, thinking: 9, ..Default::default() });
    }

    fn codex_record(owner: &str, response: &str, input: u64, total: u64, model: &str) -> String {
        serde_json::json!({
            "type": "token_usage_record", "timestamp": "2026-12-21T08:00:05Z", "payload": {
                "thread_id": owner, "turn_id": "turn", "session_id": owner, "root_turn_id": "turn",
                "response_id": response, "model": model,
                "usage": {"input_tokens": input}, "turn_token_usage": {"input_tokens": input},
                "thread_token_usage": {"input_tokens": total}
            }
        }).to_string()
    }

    fn codex_count(total: u64, last: u64) -> String {
        serde_json::json!({
            "type": "event_msg", "timestamp": "2026-12-21T08:00:05Z", "payload": {
                "type": "token_count", "info": {
                    "total_token_usage": {"input_tokens": total}, "last_token_usage": {"input_tokens": last}
                }
            }
        }).to_string()
    }

    #[test]
    fn codex_prefers_response_records_and_keeps_uncovered_usage() {
        let tmp = TempDir::new();
        let record = codex_record("original", "response", 20, 20, "gpt-6.1-terra");
        let original = [
            r#"{"type":"session_meta","payload":{"id":"original"}}"#.into(),
            r#"{"type":"turn_context","payload":{"model":"gpt-6.2-sol"}}"#.into(),
            codex_count(100, 100),
            record.clone(),
            codex_count(120, 20),
            codex_count(140, 20),
        ];
        tmp.write(".codex/sessions/rollout.jsonl", original.join("\n").as_bytes());
        tmp.write(".codex/archived_sessions/copy.jsonl", [
            r#"{"type":"session_meta","payload":{"id":"copy"}}"#, &record,
        ].join("\n").as_bytes());
        let store = tmp.store();
        let rows = scan_fixture(&tmp.0, &store, 0);
        assert_eq!(rows.iter().map(|row| row.tokens.input).sum::<u64>(), 140);
        assert_eq!(rows.iter().filter(|row| row.model == "gpt-6.1-terra").map(|row| (row.session.as_str(), row.tokens.input)).collect::<Vec<_>>(), [("original", 20)]);
        assert_eq!(scan_fixture(&tmp.0, &store, 0), rows);
    }

    #[test]
    fn codex_forks_only_add_their_own_usage_and_sessions() {
        let tmp = TempDir::new();
        let count = codex_count(100, 100);
        tmp.write(".codex/sessions/rollout-parent.jsonl", [
            r#"{"type":"session_meta","payload":{"id":"parent"}}"#, &count,
        ].join("\n").as_bytes());
        tmp.write(".codex/sessions/b.jsonl", [
            r#"{"type":"session_meta","payload":{"id":"empty-fork","forked_from_id":"parent"}}"#, &count,
        ].join("\n").as_bytes());
        tmp.write(".codex/sessions/c.jsonl", [
            r#"{"type":"session_meta","payload":{"id":"active-fork","forked_from_id":"parent"}}"#, &count, &codex_count(110, 10),
        ].join("\n").as_bytes());
        let rows = scan_fixture(&tmp.0, &tmp.store(), 0);
        assert_eq!(rows.iter().map(|row| (row.session.as_str(), row.tokens.input)).collect::<Vec<_>>(), [("active-fork", 10), ("parent", 100)]);
        fs::File::options().write(true).open(tmp.0.join(".codex/sessions/rollout-parent.jsonl")).unwrap().set_modified(std::time::UNIX_EPOCH).unwrap();
        let recent = scan_fixture(&tmp.0, &tmp.store(), 1);
        assert_eq!(recent.iter().map(|row| (row.session.as_str(), row.tokens.input)).collect::<Vec<_>>(), [("active-fork", 10)]);
    }

    #[test]
    fn codex_initial_last_only_increment_is_included_in_the_total() {
        let tmp = TempDir::new();
        tmp.write(".codex/sessions/rollout.jsonl", br#"{"type":"event_msg","timestamp":"2026-12-21T08:00:02Z","payload":{"type":"token_count","info":{"last_token_usage":{"input_tokens":20}}}}
{"type":"event_msg","timestamp":"2026-12-21T08:00:03Z","payload":{"type":"token_count","info":{"total_token_usage":{"input_tokens":130}}}}"#);
        let rows = scan_fixture(&tmp.0, &tmp.store(), 0);
        assert_eq!(rows.iter().map(|row| row.tokens.input).sum::<u64>(), 130);
    }

    #[test]
    fn claude_parser_dedups_across_files_and_maps_subagents() {
        let tmp = TempDir::new();
        let store = tmp.store();
        let home = &tmp.0;

        let line_low = r#"{"type":"assistant","timestamp":"2026-12-20T10:15:00Z","requestId":"req-1","sessionId":"sess-a","message":{"id":"msg-1","model":"claude-sonnet-5-6","usage":{"input_tokens":100,"cache_creation_input_tokens":50,"cache_read_input_tokens":200,"output_tokens":40,"output_tokens_details":{"thinking_tokens":10},"cache_creation":{"ephemeral_1h_input_tokens":20}}}}"#;
        let line_high = r#"{"type":"assistant","timestamp":"2026-12-20T10:15:05Z","requestId":"req-1","sessionId":"sess-a","message":{"id":"msg-1","model":"claude-sonnet-5-6","usage":{"input_tokens":100,"cache_creation_input_tokens":50,"cache_read_input_tokens":200,"output_tokens":120,"output_tokens_details":{"thinking_tokens":30},"cache_creation":{"ephemeral_1h_input_tokens":20}}}}"#;
        let synthetic = r#"{"type":"assistant","timestamp":"2026-12-20T10:16:00Z","requestId":"req-s","sessionId":"sess-a","message":{"id":"msg-s","model":"<synthetic>","usage":{"input_tokens":999,"output_tokens":999}}}"#;
        let mut f1 = format!("{line_low}\n{synthetic}\n").into_bytes();
        f1.extend_from_slice(b"{\"type\":\"assistant\",\"timestamp\":\"2026-12-20T10:20:00Z\",\"requestId\":\"req-bad\",\"sessionId\":\"sess-a\",\"note\":\"");
        f1.extend_from_slice(&[0xff, 0xfe]);
        f1.extend_from_slice(b"\",\"message\":{\"id\":\"msg-bad\",\"model\":\"claude-sonnet-5-6\",\"usage\":{\"input_tokens\":5,\"output_tokens\":7}}}\n");
        tmp.write(".claude/projects/proj/sess-a.jsonl", &f1);

        let sub_line = r#"{"type":"assistant","timestamp":"2026-12-20T10:30:00Z","requestId":"req-sub","sessionId":"child-id","message":{"id":"msg-sub","model":"claude-haiku-5-5","usage":{"input_tokens":20,"output_tokens":10}}}"#;
        tmp.write(
            ".claude/projects/proj/sess-a/subagents/agent-1.jsonl",
            format!("{line_high}\n{sub_line}\n").as_bytes(),
        );

        let since = parse_iso_utc("2026-12-20T00:00:00Z").unwrap();
        let rows = scan_fixture(home, &store, since);
        assert_eq!(rows.len(), 3);

        let mut sonnet = Tokens::default();
        for row in rows.iter().filter(|r| r.model == "claude-sonnet-5-6") {
            assert_eq!(row.provider, Provider::Claude);
            assert_eq!(row.session, "sess-a");
            sonnet += row.tokens;
        }
        assert_eq!(sonnet.input, 105);
        assert_eq!(sonnet.cache_read, 200);
        assert_eq!(sonnet.cache_write, 50);
        assert_eq!(sonnet.cache_write_1h, 20);
        assert_eq!(sonnet.output, 127);
        assert_eq!(sonnet.thinking, 30);

        let haiku = rows.iter().find(|r| r.model == "claude-haiku-5-5").unwrap();
        assert_eq!(haiku.session, "sess-a");
        assert_eq!(haiku.tokens.input, 20);
        assert_eq!(haiku.tokens.output, 10);
    }

    #[test]
    fn codex_parser_counts_growth_ignores_repeats_and_handles_restart() {
        let tmp = TempDir::new();
        let store = tmp.store();
        let home = &tmp.0;

        let lines = [
            r#"{"type":"session_meta","timestamp":"2026-12-21T08:00:00Z","payload":{"id":"codex-s1"}}"#,
            r#"{"type":"turn_context","timestamp":"2026-12-21T08:00:01Z","payload":{"model":"gpt-6.2-sol"}}"#,
            r#"{"type":"event_msg","timestamp":"2026-12-21T08:05:00Z","payload":{"type":"token_count","info":{"total_token_usage":{"input_tokens":1000,"cached_input_tokens":400,"cache_write_input_tokens":100,"output_tokens":200,"reasoning_output_tokens":50},"last_token_usage":{"input_tokens":1000,"cached_input_tokens":400,"cache_write_input_tokens":100,"output_tokens":200,"reasoning_output_tokens":50}}}}"#,
            r#"{"type":"event_msg","timestamp":"2026-12-21T08:05:10Z","payload":{"type":"token_count","info":{"total_token_usage":{"input_tokens":1000,"cached_input_tokens":400,"cache_write_input_tokens":100,"output_tokens":200,"reasoning_output_tokens":50},"last_token_usage":{"input_tokens":1000,"cached_input_tokens":400,"cache_write_input_tokens":100,"output_tokens":200,"reasoning_output_tokens":50}}}}"#,
            r#"{"type":"event_msg","timestamp":"2026-12-21T08:10:00Z","payload":{"type":"token_count","info":{"total_token_usage":{"input_tokens":1500,"cached_input_tokens":700,"cache_write_input_tokens":100,"output_tokens":350,"reasoning_output_tokens":90},"last_token_usage":{"input_tokens":500,"cached_input_tokens":300,"cache_write_input_tokens":0,"output_tokens":150,"reasoning_output_tokens":40}}}}"#,
            r#"{"type":"event_msg","timestamp":"2026-12-21T08:20:00Z","payload":{"type":"token_count","info":{"total_token_usage":{"input_tokens":300,"cached_input_tokens":100,"cache_write_input_tokens":0,"output_tokens":50,"reasoning_output_tokens":10}}}}"#,
        ];
        tmp.write(".codex/sessions/2026/12/21/rollout.jsonl", format!("{}\n", lines.join("\n")).as_bytes());
        tmp.write(".codex/archived_sessions/rollout.jsonl", format!("{}\n", lines.join("\n")).as_bytes());

        let archived = [
            r#"{"type":"session_meta","timestamp":"2026-12-21T09:00:00Z","payload":{"id":"codex-arch"}}"#,
            r#"{"type":"turn_context","timestamp":"2026-12-21T09:00:01Z","payload":{"model":"gpt-6-luna"}}"#,
            r#"{"type":"event_msg","timestamp":"2026-12-21T14:31:00+05:30","payload":{"type":"token_count","info":{"total_token_usage":{"input_tokens":200,"cached_input_tokens":50,"cache_write_input_tokens":0,"output_tokens":40,"reasoning_output_tokens":5}}}}"#,
        ];
        tmp.write(".codex/archived_sessions/arch.jsonl", format!("{}\n", archived.join("\n")).as_bytes());

        let mixed = [
            r#"{"type":"session_meta","timestamp":"2026-12-21T10:00:00Z","payload":{"id":"codex-mixed"}}"#,
            r#"{"type":"event_msg","timestamp":"2026-12-21T10:01:00Z","payload":{"type":"token_count","info":{"total_token_usage":{"input_tokens":100}}}}"#,
            r#"{"type":"event_msg","timestamp":"2026-12-21T10:02:00Z","payload":{"type":"token_count","info":{"last_token_usage":{"input_tokens":20}}}}"#,
            r#"{"type":"event_msg","timestamp":"2026-12-21T10:03:00Z","payload":{"type":"token_count","info":{"total_token_usage":{"input_tokens":130}}}}"#,
        ];
        tmp.write(".codex/sessions/2026/12/21/mixed.jsonl", format!("{}\n", mixed.join("\n")).as_bytes());

        let since = parse_iso_utc("2026-12-21T00:00:00Z").unwrap();
        let rows = scan_fixture(home, &store, since);
        assert_eq!(rows.len(), 7);
        assert_eq!(rows.iter().filter(|r| r.session == "codex-mixed").map(|r| r.tokens.input).sum::<u64>(), 130);

        let mut s1 = Tokens::default();
        for row in rows.iter().filter(|r| r.session == "codex-s1") {
            assert_eq!(row.provider, Provider::Codex);
            assert_eq!(row.model, "gpt-6.2-sol");
            s1 += row.tokens;
        }
        assert_eq!(s1.input, 900);
        assert_eq!(s1.cache_read, 800);
        assert_eq!(s1.cache_write, 100);
        assert_eq!(s1.output, 400);
        assert_eq!(s1.thinking, 100);

        let arch = rows.iter().find(|r| r.session == "codex-arch").unwrap();
        assert_eq!(arch.at, parse_iso_utc("2026-12-21T09:01:00Z").unwrap());
        assert_eq!(arch.tokens.input, 150);
        assert_eq!(arch.tokens.cache_read, 50);
        assert_eq!(arch.tokens.output, 40);
    }

    #[test]
    fn agy_parser_reads_sqlite_protobuf_and_ignores_field_17() {
        let tmp = TempDir::new();
        let store = tmp.store();
        let home = &tmp.0;

        let mut usage = Vec::new();
        pb_varint(2, 120, &mut usage);
        pb_varint(3, 80, &mut usage);
        pb_varint(4, 30, &mut usage);
        pb_varint(5, 400, &mut usage);
        pb_varint(9, 25, &mut usage);

        let mut outer = Vec::new();
        pb_bytes(4, &usage, &mut outer);
        pb_bytes(17, &usage, &mut outer);
        pb_bytes(19, b"gemini-3.5-flash", &mut outer);

        let mut root = Vec::new();
        pb_bytes(1, &outer, &mut root);

        let ts_secs = parse_iso_utc("2026-12-22T14:30:00Z").unwrap();
        let mut ts_msg = Vec::new();
        pb_varint(1, ts_secs as u64, &mut ts_msg);
        pb_varint(2, 500_000, &mut ts_msg);
        let mut step_meta = Vec::new();
        pb_bytes(3, &ts_msg, &mut step_meta);

        let db_path = home.join(".gemini/antigravity-cli/conversations/conv-42.db");
        let sql = format!(
            "CREATE TABLE gen_metadata(idx INTEGER, data BLOB); \
             CREATE TABLE steps(idx INTEGER, metadata BLOB); \
             INSERT INTO gen_metadata(idx, data) VALUES(0, X'{}'); \
             INSERT INTO steps(idx, metadata) VALUES(0, X'{}');",
            to_hex(&root),
            to_hex(&step_meta)
        );
        build_sqlite_fixture(&db_path, &sql);

        let since = parse_iso_utc("2026-12-22T00:00:00Z").unwrap();
        let rows = scan_fixture(home, &store, since);
        assert_eq!(rows.len(), 1);
        let r = &rows[0];
        assert_eq!(r.provider, Provider::Agy);
        assert_eq!(r.session, "conv-42");
        assert_eq!(r.at, ts_secs);
        assert_eq!(r.model, "gemini-3.5-flash");
        assert_eq!(r.tokens.input, 120);
        assert_eq!(r.tokens.output, 80);
        assert_eq!(r.tokens.cache_write, 30);
        assert_eq!(r.tokens.cache_read, 400);
        assert_eq!(r.tokens.thinking, 25);

        let private = store.dir().join("agy/thread/gemini/antigravity-cli/conversations");
        fs::create_dir_all(&private).unwrap();
        fs::copy(&db_path, private.join("conv-42.db")).unwrap();
        assert_eq!(scan_fixture(home, &store, since).len(), 1);
        fs::copy(&db_path, private.join("conv-7.db")).unwrap();
        assert_eq!(scan_fixture(home, &store, since).len(), 2);
        fs::remove_dir_all(store.dir().join("agy")).unwrap();

        build_sqlite_fixture(&db_path, "PRAGMA journal_mode=WAL;");
        let before = scan_fixture(home, &store, since);
        let original = FileStamp::from_meta(&fs::metadata(&db_path).unwrap());
        let changed = Command::new(SQLITE_BIN).arg(&db_path).arg(".dbconfig no_ckpt_on_close on")
            .arg("INSERT INTO gen_metadata SELECT idx + 1, data FROM gen_metadata;")
            .output().unwrap();
        assert!(changed.status.success());
        assert_eq!(FileStamp::from_meta(&fs::metadata(&db_path).unwrap()), original);
        let after = scan_fixture(home, &store, since);
        assert_eq!(before[0].tokens.total(), 630);
        assert_eq!(after.iter().map(|row| row.tokens.total()).collect::<Vec<_>>(), [630, 630]);
    }

    #[test]
    fn one_broken_database_keeps_its_last_good_rows_and_the_rest_of_the_scan() {
        let tmp = TempDir::new();
        let store = tmp.store();
        let homes = Homes::resolve(&tmp.0, |_| None);
        let path = tmp.0.join(".gemini/antigravity-cli/conversations/conv.db");
        build_sqlite_fixture(&path, "CREATE TABLE gen_metadata(idx INTEGER, data BLOB);");
        build_sqlite_fixture(&tmp.0.join(".gemini/antigravity-cli/conversations/never-read.db"), "CREATE TABLE unrelated(x);");
        tmp.write(".claude/projects/p/chat.jsonl", br#"{"type":"assistant","timestamp":"2026-12-23T12:00:00Z","message":{"id":"m1","model":"claude-haiku-5-5","usage":{"output_tokens":5}}}"#);
        let healthy = scan(&tmp.0, &homes, &store, 0).unwrap();
        assert_eq!(healthy.iter().map(|r| r.tokens.output).collect::<Vec<_>>(), [5]);
        let cached = store.load_usage_cache().unwrap();
        build_sqlite_fixture(&path, "ALTER TABLE gen_metadata RENAME TO broken;");
        assert_eq!(scan(&tmp.0, &homes, &store, 0).unwrap(), healthy);
        assert_eq!(store.load_usage_cache(), Some(cached));
    }

    #[test]
    fn configured_log_homes_are_used_for_both_providers() {
        let tmp = TempDir::new();
        let homes = Homes::resolve(&tmp.0, |name| match name {
            "CLAUDE_CONFIG_DIR" => Some(tmp.0.join("anthropic").into_os_string()),
            "CODEX_HOME" => Some(tmp.0.join("openai").into_os_string()),
            _ => None,
        });
        tmp.write("anthropic/projects/p/chat.jsonl", br#"{"type":"assistant","timestamp":"2026-12-23T12:00:00Z","message":{"id":"m1","model":"claude-haiku-5-5","usage":{"output_tokens":5}}}"#);
        tmp.write("openai/sessions/rollout.jsonl", br#"{"type":"event_msg","timestamp":"2026-12-23T12:01:00Z","payload":{"type":"token_count","info":{"total_token_usage":{"output_tokens":7}}}}"#);
        let rows = scan(&tmp.0, &homes, &tmp.store(), 0).unwrap();
        assert_eq!(rows.iter().map(|r| (r.provider, r.tokens.output)).collect::<Vec<_>>(), [(Provider::Claude, 5), (Provider::Codex, 7)]);
    }

    #[test]
    fn cache_skips_unchanged_file_and_rereads_grown_file() {
        let tmp = TempDir::new();
        let store = tmp.store();
        let home = &tmp.0;

        let line1 = r#"{"type":"assistant","timestamp":"2026-12-23T12:00:00Z","requestId":"r1","sessionId":"sc","message":{"id":"m1","model":"claude-haiku-5-5","usage":{"input_tokens":10,"output_tokens":5}}}"#;
        let path = tmp.write(".claude/projects/p/sc.jsonl", format!("{line1}\n").as_bytes());
        let since = parse_iso_utc("2026-12-23T00:00:00Z").unwrap();

        let rows1 = scan_fixture(home, &store, since);
        assert_eq!(rows1.len(), 1);
        assert_eq!(rows1[0].tokens.input, 10);

        let mut cache = load_cache(&store);
        let key = path.to_string_lossy().into_owned();
        if let Some(CachedFile { data: CachedData::Claude { entries, .. }, .. }) = cache.files.get_mut(&key) {
            entries[0].t.input = 77;
        }
        save_cache(&store, &cache);

        let rows_cached = scan_fixture(home, &store, since);
        assert_eq!(rows_cached[0].tokens.input, 77);

        let line2 = r#"{"type":"assistant","timestamp":"2026-12-23T12:05:00Z","requestId":"r2","sessionId":"sc","message":{"id":"m2","model":"claude-haiku-5-5","usage":{"input_tokens":20,"output_tokens":8}}}"#;
        tmp.write(".claude/projects/p/sc.jsonl", format!("{line1}\n{line2}\n").as_bytes());

        let rows_grown = scan_fixture(home, &store, since);
        assert_eq!(rows_grown.len(), 2);
        assert_eq!((rows_grown[0].tokens.input, rows_grown[0].tokens.output), (10, 5));
        assert_eq!((rows_grown[1].tokens.input, rows_grown[1].tokens.output), (20, 8));
    }
}
