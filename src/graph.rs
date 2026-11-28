// Blocking file scans: never call from the UI thread.
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::path::{Component, Path};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant, SystemTime};

const MAX_BYTES: u64 = 1 << 20;
const MAX_FILES: usize = 50_000;
const MAX_ROOTS: usize = 6;
const RELIST: Duration = Duration::from_secs(30);
const SCAN_BYTES: u64 = 256 << 20;
const SKIP: [&str; 15] = [".git", "node_modules", "target", "dist", "build", ".leo", "vendor", ".venv", "venv", "__pycache__", ".next", "Pods", ".build", "out", "coverage"];
const SKIP_EXT: &[&str] = &["png", "jpg", "jpeg", "gif", "ico", "svg", "pdf", "woff", "woff2", "ttf", "eot", "lock", "map", "csv", "jsonl", "zip", "gz", "tar", "wasm", "bin", "exe", "dylib", "so", "a", "o", "rlib", "class", "jar"];
const MODS: &[&str] = &[
    "pub", "export", "async", "static", "public", "private", "protected", "abstract", "final", "open", "override", "default", "inline", "extern", "unsafe", "internal", "data", "sealed", "suspend", "declare", "partial", "mutating",
    "fileprivate", "companion", "virtual", "case", "operator", "infix", "tailrec", "inner", "value", "lateinit", "typedef",
];
const KW: &[(&str, &str)] = &[
    ("fn", "fn"), ("fun", "fn"), ("function", "fn"), ("func", "fn"), ("def", "fn"), ("defp", "fn"), ("defn", "fn"), ("sub", "fn"), ("proc", "fn"),
    ("method", "method"), ("class", "class"), ("actor", "class"), ("struct", "struct"), ("interface", "interface"), ("type", "type"), ("typealias", "type"),
    ("enum", "enum"), ("trait", "trait"), ("impl", "impl"), ("protocol", "protocol"), ("extension", "extension"), ("module", "module"), ("defmodule", "module"),
    ("mod", "mod"), ("namespace", "namespace"), ("record", "record"), ("object", "object"), ("macro", "macro"), ("macro_rules", "macro"),
    ("defmacro", "macro"), ("let", "const"), ("const", "const"),
];
// Control flow and call-like words that the block fallback must never report as a definition.
const CTRL: &[&str] = &[
    "if", "else", "elif", "for", "while", "switch", "case", "match", "try", "catch", "finally", "return", "var", "use", "import", "from", "with", "do", "loop", "unless", "until", "when", "guard", "select", "defer", "throw", "yield",
    "await", "default", "end", "Some", "Ok", "Err", "None", "Self", "new", "describe", "it", "test", "useEffect", "func", "Args", "Returns", "Example", "Raises", "Yields", "using", "foreach", "lock", "synchronized", "super", "this",
    "typeof", "sizeof",
];
const STOP: &[&str] = &[
    "the", "and", "for", "with", "that", "this", "from", "into", "are", "was", "were", "have", "has", "had", "you", "your", "not", "but", "can", "will", "would", "should", "could", "what", "when", "where", "which", "how", "why", "who",
    "then", "than", "them", "they", "its", "our", "also", "just", "like", "need", "want", "please", "make", "use", "using", "used", "add", "fix", "get", "set", "all", "any", "out", "via", "per", "file", "code", "function", "update",
    "change", "implement",
];

#[derive(Clone, Debug)]
pub struct Symbol {
    pub name: String,
    pub kind: &'static str,
    pub path: String,
    pub line: usize,
    pub signature: String,
}

#[derive(Clone, Debug)]
pub struct Hit {
    pub path: String,
    pub line: usize,
    pub text: String,
}

// The path is the map key and the signature is re-read from the file on return, so a symbol stays small.
struct Sym {
    name: Box<str>,
    kind: &'static str,
    line: u32,
    top: bool,
}

struct Entry {
    mtime: SystemTime,
    len: u64,
    text: bool,
    syms: Vec<Sym>,
    links: Vec<String>,
}

#[derive(Default)]
struct Index {
    files: BTreeMap<String, Entry>,
    listed: Option<Instant>,
    truncated: bool,
}

// `touch` only ever takes `dirty`, so provider reader threads never wait on a scan holding `index`.
#[derive(Default)]
struct Root {
    index: Mutex<Index>,
    dirty: Mutex<HashSet<String>>,
    used: AtomicU64,
}

static REG: Mutex<BTreeMap<String, Arc<Root>>> = Mutex::new(BTreeMap::new());
static TICK: AtomicU64 = AtomicU64::new(0);

fn lk<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

fn is_id(c: char) -> bool {
    c.is_alphanumeric() || c == '_' || c == '$'
}

fn ident(s: &str) -> &str {
    &s[..s.find(|c| !is_id(c)).unwrap_or(s.len())]
}

// `A::B`, `A.B.C` and `A\B` stay whole.
fn qident(s: &str) -> &str {
    let mut n = ident(s).len();
    while let Some(sep) = ["::", ".", "\\"].iter().find(|p| s[n..].starts_with(**p)) {
        let m = ident(&s[n + sep.len()..]).len();
        if m == 0 {
            break;
        }
        n += sep.len() + m;
    }
    &s[..n]
}

fn indent_of(line: &str) -> usize {
    line.chars().take_while(|c| c.is_whitespace()).map(|c| if c == '\t' { 4 } else { 1 }).sum()
}

fn skip_generic(s: &str) -> &str {
    if !s.starts_with('<') {
        return s;
    }
    let (mut depth, mut prev) = (0, ' ');
    for (i, c) in s.char_indices() {
        match c {
            '<' => depth += 1,
            '>' if prev != '-' => {
                depth -= 1;
                if depth == 0 {
                    return s[i + 1..].trim_start();
                }
            }
            _ => {}
        }
        prev = c;
    }
    s
}

// A name must be followed by something definition-like; this keeps prose ("class of problems") out.
fn tail_ok(s: &str) -> bool {
    s.is_empty() || s.starts_with(['(', '<', '{', ':', '=', ';', ',', '[', '.', '/', '#', '@']) || ["do", "extends", "implements", "where", "struct", "interface", "with", "inherits"].contains(&ident(s))
}

fn keyword(mut t: &str, indent: usize) -> Option<(&'static str, &str)> {
    loop {
        if t.starts_with("pub(") {
            t = t[t.find(')')? + 1..].trim_start();
        } else if t.starts_with('@') {
            t = t[t.find(char::is_whitespace)?..].trim_start();
        } else if let Some(m) = MODS.iter().find(|m| t.strip_prefix(**m).is_some_and(|r| r.starts_with(' '))) {
            t = t[m.len()..].trim_start();
        } else {
            break;
        }
    }
    let w = ident(t);
    let mut kind = KW.iter().find(|k| k.0 == w)?.1;
    let rest = &t[w.len()..];
    if !rest.starts_with([' ', '<', '!', '*']) {
        return None;
    }
    let mut r = skip_generic(rest.trim_start_matches(['!', '*']).trim_start());
    if kind == "fn" && r.starts_with('(') {
        r = r[r.find(')')? + 1..].trim_start();
        kind = "method";
    }
    if kind == "impl" {
        if let Some(i) = r.find(" for ") {
            r = &r[i + 5..];
        }
        r = r.trim_start_matches(['&', ' ']);
    } else if kind == "fn" {
        let head = r.split('(').next().unwrap_or(r);
        if let Some(i) = head.rfind('.') {
            r = &head[i + 1..];
        }
    }
    let mut name = ident(r);
    if name.is_empty() {
        return None;
    }
    if KW.iter().any(|k| k.0 == name) || MODS.contains(&name) {
        return keyword(r, indent);
    }
    if matches!(kind, "module" | "class" | "namespace") {
        name = qident(r);
    } else if kind == "fn" && r[name.len()..].starts_with(['?', '!']) {
        name = &r[..name.len() + 1];
    }
    if !tail_ok(r[name.len()..].trim_start()) {
        return None;
    }
    if kind == "const" {
        let rhs = t.split_once('=').map_or("", |x| x.1).trim_start();
        if indent > 0 || ["require(", "import("].iter().any(|p| rhs.starts_with(p)) {
            return None;
        }
        if rhs.contains("=>") || rhs.trim_start_matches("async ").starts_with("function") {
            kind = "fn";
        }
    }
    Some((kind, name))
}

// 0: keywords cover the language. 1: JS family and shell, only `name(..) {`. 2: C family and JVM, only `type name(..) {`. 3: unknown, indentation guesses.
fn mode(ext: &str) -> u8 {
    match ext {
        "rs" | "py" | "go" | "rb" | "ex" | "exs" | "kt" | "kts" | "swift" | "php" | "lua" | "scala" | "dart" | "zig" => 0,
        "js" | "jsx" | "ts" | "tsx" | "mjs" | "cjs" | "sh" | "bash" | "zsh" => 1,
        "c" | "h" | "cc" | "cpp" | "cxx" | "hpp" | "hh" | "hxx" | "m" | "mm" | "java" | "cs" => 2,
        _ => 3,
    }
}

fn block<'a>(t: &'a str, indent: usize, after: &[&str], mode: u8) -> Option<(&'static str, &'a str)> {
    let first = ident(t);
    let nl = after.iter().find(|l| !l.trim().is_empty());
    let (next, nind) = (nl.map_or("", |l| l.trim()), nl.map_or(0, |l| indent_of(l)));
    let strict = mode < 3;
    if mode == 0 || indent > if strict { 8 } else { 4 } || first.is_empty() || CTRL.contains(&first) || t.contains("=>") || has_word(t, "function") || next.starts_with('.') || t.matches('(').count() != t.matches(')').count() {
        return None;
    }
    let proto = mode == 2 && indent == 0 && t.ends_with(");");
    let open = t.ends_with('{') || next.starts_with('{') || proto || (!strict && (t.ends_with(':') || (nind > indent && !t.ends_with([',', '(', '[', '\\', '.', '+', '&', '|']))));
    if !open {
        return None;
    }
    if let Some(i) = t.find('(') {
        let head = t[..i].trim_end();
        if head.ends_with(is_id) && !head.contains(['=', '.', '"', '\'']) {
            let name = head.rsplit(|c| !is_id(c)).next()?;
            if CTRL.contains(&name) || (mode == 2 && !head[..head.len() - name.len()].trim_end().ends_with(|c: char| is_id(c) || "*&>]".contains(c))) {
                return None;
            }
            return Some((if strict { "fn" } else { "block" }, name));
        }
    }
    (!strict && first.len() > 1 && first.starts_with(char::is_uppercase)).then_some(("block", first))
}

fn heading<'a>(ext: &str, t: &'a str, next: &str) -> Option<&'a str> {
    if ext == "rst" {
        let (c, u) = (next.chars().next()?, next.trim());
        return ("=-~^#*".contains(c) && u.chars().all(|x| x == c) && u.len() >= t.len().max(3) && t.chars().any(char::is_alphanumeric)).then_some(t);
    }
    let m = if ext == "adoc" || ext == "asciidoc" { '=' } else { '#' };
    let n = t.chars().take_while(|&c| c == m).count();
    (1..=6).contains(&n).then(|| t[n..].strip_prefix(' ')).flatten().map(str::trim).filter(|s| !s.is_empty())
}

fn key<'a>(ext: &str, t: &'a str) -> Option<&'a str> {
    let ok = |k: &str| !k.is_empty() && k.chars().all(|c| is_id(c) || c == '-' || c == '.');
    match ext {
        "json" => {
            let (k, rest) = t.strip_prefix('"')?.split_once('"')?;
            rest.trim_start().starts_with(':').then_some(k)
        }
        "toml" if t.starts_with('[') => Some(t.trim_matches(['[', ']', ' '])).filter(|k| t.ends_with(']') && ok(k)),
        "toml" => t.split_once('=').map(|(k, _)| k.trim()).filter(|k| ok(k)),
        _ => {
            let (k, rest) = t.split_once(':')?;
            (ok(k) && (rest.is_empty() || rest.starts_with(' '))).then_some(k)
        }
    }
}

fn extract(ext: &str, text: &str) -> Vec<Sym> {
    let lines: Vec<&str> = text.lines().collect();
    let doc = matches!(ext, "md" | "markdown" | "mdx" | "adoc" | "asciidoc" | "rst");
    let data = matches!(ext, "json" | "yaml" | "yml" | "toml");
    let (m, docstrings) = (mode(ext), matches!(ext, "py" | "ex" | "exs"));
    let (mut found, mut block_c, mut fence, mut quoted) = (Vec::new(), false, false, false);
    for (i, line) in lines.iter().enumerate() {
        let (t, ind, after) = (line.trim(), indent_of(line), &lines[i + 1..]);
        if t.is_empty() || t.len() > 300 {
            continue;
        }
        if doc {
            if t.starts_with("```") || t.starts_with("~~~") {
                fence = !fence;
            } else if let (false, Some(n)) = (fence, heading(ext, t, after.first().unwrap_or(&""))) {
                found.push((i, ind, "heading", n));
            }
        } else if data {
            if let Some(n) = key(ext, t) {
                found.push((i, ind, "key", n));
            }
        } else if docstrings && (t.matches("\"\"\"").count() + t.matches("'''").count()) % 2 == 1 {
            quoted = !quoted;
        } else if quoted {
        } else if block_c || t.starts_with("/*") {
            block_c = !t.contains("*/");
        } else if !["//", "#", "--", ";", "*", "<!--", "\"", "'", "`"].iter().any(|p| t.starts_with(p)) {
            if let Some((k, n)) = keyword(t.trim_start_matches('('), ind).or_else(|| block(t, ind, after, m)) {
                found.push((i, ind, k, n));
            }
        }
    }
    if data {
        let m = found.iter().map(|f| f.1).min().unwrap_or(0);
        found.retain(|f| f.1 == m);
        found.truncate(50);
    }
    found.into_iter().map(|(i, ind, kind, name)| Sym { name: name.into(), kind, line: i as u32 + 1, top: ind == 0 }).collect()
}

fn admit(p: &str) -> bool {
    !p.split('/').any(|c| SKIP.contains(&c)) && !p.rsplit_once('.').is_some_and(|(_, e)| SKIP_EXT.iter().any(|x| x.eq_ignore_ascii_case(e))) && !p.ends_with(".min.js")
}

fn walk(base: &Path, dir: &Path, out: &mut Vec<String>) {
    let Ok(rd) = fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let name = e.file_name();
        let (Some(n), Ok(ft)) = (name.to_str(), e.file_type()) else { continue };
        if out.len() > MAX_FILES {
            return;
        }
        if ft.is_dir() {
            if !SKIP.contains(&n) {
                walk(base, &e.path(), out);
            }
        } else if let (true, Ok(r)) = (ft.is_file(), e.path().strip_prefix(base)) {
            out.push(r.to_string_lossy().into_owned());
        }
    }
}

fn list(base: &Path) -> (Vec<String>, bool) {
    let mut v: Vec<String> = match Command::new("git").arg("-C").arg(base).args(["ls-files", "-z", "--cached", "--others", "--exclude-standard"]).output() {
        Ok(o) if o.status.success() => String::from_utf8_lossy(&o.stdout).split('\0').filter(|s| !s.is_empty()).map(String::from).collect(),
        _ => {
            let mut v = Vec::new();
            walk(base, base, &mut v);
            v.sort();
            v
        }
    };
    v.retain(|p| admit(p));
    let cut = v.len() > MAX_FILES;
    v.truncate(MAX_FILES);
    (v, cut)
}

// Regular files only: a symlink is never indexed, so the host never reads outside the project through one.
fn stat(base: &Path, p: &str) -> Option<(SystemTime, u64)> {
    let m = fs::symlink_metadata(base.join(p)).ok()?;
    (m.is_file() && m.len() <= MAX_BYTES).then(|| m.modified().ok().map(|t| (t, m.len()))).flatten()
}

// A touched path can pass through a symlinked directory, which `symlink_metadata` follows.
fn inside(base: &Path, p: &str) -> bool {
    fs::canonicalize(base.join(p)).is_ok_and(|c| c.starts_with(base))
}

fn load(base: &Path, p: &str, (mtime, len): (SystemTime, u64)) -> Entry {
    let mut e = Entry { mtime, len, text: false, syms: vec![], links: vec![] };
    let Ok(text) = fs::read_to_string(base.join(p)) else { return e };
    if text.contains('\0') {
        return e;
    }
    e.text = true;
    let text = text.trim_start_matches('\u{feff}');
    let name = p.rsplit('/').next().unwrap_or(p).to_lowercase();
    e.syms = extract(name.rsplit_once('.').map_or("", |x| x.1), text);
    if name.starts_with("readme") {
        let seps = |c: char| c.is_whitespace() || "`()[]<>,\"'".contains(c);
        e.links = text.split(seps).map(|w| w.trim_end_matches(['.', ':', ';'])).filter(|w| w.contains(['/', '.'])).map(|w| w.strip_prefix("./").unwrap_or(w).to_string()).collect();
    }
    e
}

impl Index {
    // List once; afterwards only the touched paths are re-read, plus a full re-list every RELIST.
    fn refresh(&mut self, base: &Path, dirty: &HashSet<String>) {
        let full = self.listed.is_none_or(|t| t.elapsed() > RELIST);
        let cands: Vec<String> = if full {
            let (v, cut) = list(base);
            (self.truncated, self.listed) = (cut, Some(Instant::now()));
            v
        } else {
            dirty.iter().filter(|p| admit(p)).cloned().collect()
        };
        let (mut stale, mut live) = (Vec::new(), HashSet::new());
        for p in &cands {
            match stat(base, p) {
                None if !full => drop(self.files.remove(p)),
                Some(k) if full || inside(base, p) => {
                    live.insert(p.as_str());
                    if dirty.contains(p) || self.files.get(p).map(|e| (e.mtime, e.len)) != Some(k) {
                        stale.push((p.clone(), k));
                    }
                }
                _ => {}
            }
        }
        if full {
            self.files.retain(|p, _| live.contains(p.as_str()));
        }
        let chunk = stale.len().div_ceil(4).max(1);
        let fresh: Vec<(String, Entry)> = std::thread::scope(|s| {
            let hs: Vec<_> = stale.chunks(chunk).map(|c| s.spawn(move || c.iter().map(|(p, k)| (p.clone(), load(base, p, *k))).collect::<Vec<_>>())).collect();
            hs.into_iter().flat_map(|h| h.join().unwrap_or_default()).collect()
        });
        self.files.extend(fresh);
    }
}

fn canon(root: &str) -> Option<String> {
    fs::canonicalize(root).ok()?.to_str().map(String::from)
}

fn evict(reg: &mut BTreeMap<String, Arc<Root>>, cap: usize) {
    while reg.len() > cap {
        let Some(old) = reg.iter().min_by_key(|(_, r)| r.used.load(Relaxed)).map(|(k, _)| k.clone()) else { return };
        reg.remove(&old);
    }
}

// The registry lock covers only the lookup, never a scan.
fn with_index<R>(root: &str, f: impl FnOnce(&Index, &Path) -> R) -> R {
    let Some(key) = canon(root) else { return f(&Index::default(), Path::new(root)) };
    let r = {
        let mut reg = lk(&REG);
        let r = reg.entry(key.clone()).or_default().clone();
        r.used.store(TICK.fetch_add(1, Relaxed) + 1, Relaxed);
        evict(&mut reg, MAX_ROOTS);
        r
    };
    let mut ix = lk(&r.index);
    let dirty = std::mem::take(&mut *lk(&r.dirty));
    ix.refresh(Path::new(&key), &dirty);
    f(&ix, Path::new(&key))
}

// Reads a signature back from the file; a line that no longer holds the name (the file moved on) gives none.
fn make(base: &Path, items: Vec<(&str, &Sym)>) -> Vec<Symbol> {
    let mut text: HashMap<&str, String> = HashMap::new();
    items
        .into_iter()
        .map(|(p, s)| {
            let t = text.entry(p).or_insert_with(|| fs::read_to_string(base.join(p)).unwrap_or_default().trim_start_matches('\u{feff}').to_string());
            let signature = t.lines().nth(s.line as usize - 1).map(str::trim).filter(|l| l.contains(&*s.name)).map_or(String::new(), |l| l.chars().take(160).collect());
            Symbol { name: s.name.to_string(), kind: s.kind, path: p.to_string(), line: s.line as usize, signature }
        })
        .collect()
}

pub fn outline(root: &str, path: &str) -> Result<Vec<Symbol>, String> {
    let mut parts: Vec<String> = Vec::new();
    for c in Path::new(path).components() {
        match c {
            Component::Normal(s) => parts.push(s.to_string_lossy().into_owned()),
            Component::ParentDir if parts.pop().is_some() => {}
            Component::CurDir => {}
            _ => return Err(format!("{path}: must be a relative path inside the project")),
        }
    }
    let rel = parts.join("/");
    with_index(root, |ix, base| {
        let e = ix.files.get(&rel).ok_or_else(|| format!("{path}: not an indexed file (missing, ignored, symlink, binary or over 1 MB)"))?;
        Ok(make(base, e.syms.iter().map(|s| (rel.as_str(), s)).collect()))
    })
}

fn subseq(hay: &str, needle: &str) -> bool {
    let mut it = hay.chars();
    needle.chars().all(|c| it.any(|x| x == c))
}

pub fn symbols(root: &str, query: &str, limit: usize) -> Vec<Symbol> {
    let q = query.to_lowercase();
    if q.is_empty() || limit == 0 {
        return vec![];
    }
    with_index(root, |ix, base| {
        let mut v: Vec<(u8, bool, &str, &Sym)> = Vec::new();
        for (p, e) in &ix.files {
            for s in &e.syms {
                let n = s.name.to_lowercase();
                let rank = if n == q { 0 } else if n.starts_with(&q) { 1 } else if n.contains(&q) { 2 } else if subseq(&n, &q) { 3 } else { continue };
                v.push((rank, matches!(s.kind, "key" | "heading"), p, s));
            }
        }
        let k = |a: &(u8, bool, &str, &Sym)| (a.0, a.1, a.3.name.len(), a.2.len(), a.2.to_string(), a.3.line);
        v.sort_by_cached_key(k);
        make(base, v.into_iter().take(limit).map(|(_, _, p, s)| (p, s)).collect())
    })
}

fn has_word(line: &str, w: &str) -> bool {
    line.match_indices(w).any(|(i, _)| !line[..i].chars().next_back().is_some_and(is_id) && !line[i + w.len()..].chars().next().is_some_and(is_id))
}

fn scan(base: &Path, c: &[(&String, &Entry)], name: &str, limit: usize) -> Vec<Hit> {
    let mut out = Vec::new();
    for (p, e) in c {
        let Ok(text) = fs::read_to_string(base.join(p)) else { continue };
        if !text.contains(name) {
            continue;
        }
        for (i, line) in text.lines().enumerate() {
            if has_word(line, name) && !e.syms.iter().any(|s| s.line as usize == i + 1 && &*s.name == name && s.kind != "impl") {
                out.push(Hit { path: p.to_string(), line: i + 1, text: line.trim().chars().take(160).collect() });
                if out.len() >= limit {
                    return out;
                }
            }
        }
    }
    out
}

/// Hits plus whether the per-call byte cap stopped the scan before every text file was read.
pub fn refs_truncated(root: &str, name: &str, limit: usize) -> (Vec<Hit>, bool) {
    if name.is_empty() || limit == 0 {
        return (vec![], false);
    }
    with_index(root, |ix, base| {
        let (mut left, mut cut) = (SCAN_BYTES, false);
        let cands: Vec<(&String, &Entry)> = ix.files.iter().filter(|(_, e)| e.text && e.len > 0).take_while(|(_, e)| if e.len > left { cut = true; false } else { left -= e.len; true }).collect();
        let chunk = cands.len().div_ceil(4).max(1);
        let mut out: Vec<Hit> = std::thread::scope(|s| {
            let hs: Vec<_> = cands.chunks(chunk).map(|c| s.spawn(move || scan(base, c, name, limit))).collect();
            hs.into_iter().flat_map(|h| h.join().unwrap_or_default()).collect()
        });
        out.truncate(limit);
        (out, cut)
    })
}

pub fn refs(root: &str, name: &str, limit: usize) -> Vec<Hit> {
    refs_truncated(root, name, limit).0
}

pub fn touch(root: &str, paths: &[String]) {
    let Some(key) = canon(root) else { return };
    let Some(r) = lk(&REG).get(&key).cloned() else { return };
    let mut dirty = lk(&r.dirty);
    for p in paths {
        let p = Path::new(p);
        let rel = p.strip_prefix(root).or_else(|_| p.strip_prefix(&key)).unwrap_or(p);
        if !rel.is_absolute() {
            dirty.insert(rel.to_string_lossy().trim_start_matches("./").to_string());
        }
    }
}

// Light stemming so `parsers`, `parsing` and `parse` meet; every stem is a prefix of the word.
fn stem(w: &mut String) {
    for suf in ["ing", "ed", "es", "s"] {
        if w.len() >= suf.len() + 4 && w.ends_with(suf) && !(suf == "s" && w.ends_with("ss")) {
            w.truncate(w.len() - suf.len());
            break;
        }
    }
    if w.len() >= 6 && w.ends_with("er") {
        w.truncate(w.len() - 2);
    }
    if w.len() >= 5 && w.ends_with('e') {
        w.pop();
    }
}

fn words(s: &str) -> Vec<String> {
    let cs: Vec<char> = s.chars().collect();
    let (mut out, mut cur) = (Vec::new(), String::new());
    for (i, &c) in cs.iter().enumerate() {
        let prev = i.checked_sub(1).map(|j| cs[j]);
        let camel = c.is_uppercase() && prev.is_some_and(|p| p.is_lowercase() || p.is_ascii_digit() || (p.is_uppercase() && cs.get(i + 1).is_some_and(|n| n.is_lowercase())));
        if camel || !c.is_alphanumeric() {
            out.push(std::mem::take(&mut cur));
        }
        if c.is_alphanumeric() {
            cur.extend(c.to_lowercase());
        }
    }
    out.push(cur);
    out.retain(|w| w.chars().count() >= 3 && !STOP.contains(&w.as_str()));
    out.iter_mut().for_each(stem);
    out
}

// Files the task names as a whole path or a unique path suffix, matched on path boundaries.
fn named_in(files: &BTreeMap<String, Entry>, base: &Path, task: &str) -> Vec<String> {
    let t = task.replace(&format!("{}/", base.display()), "").replace("./", " ");
    let mut out = Vec::new();
    for tok in t.split(|c: char| !(is_id(c) || "/.-".contains(c))) {
        let tok = tok.trim_end_matches('.').trim_start_matches('/');
        if !tok.contains(['.', '/']) {
            continue;
        }
        if files.contains_key(tok) {
            out.push(tok.to_string());
        } else {
            let suf = format!("/{tok}");
            let mut m = files.keys().filter(|p| p.ends_with(&suf));
            if let (Some(p), None) = (m.next(), m.next()) {
                out.push(p.clone());
            }
        }
    }
    out.sort();
    out.dedup();
    out
}

pub fn named_files(root: &str, task: &str) -> Vec<String> {
    with_index(root, |ix, base| named_in(&ix.files, base, task))
}

fn is_doc(p: &str) -> bool {
    matches!(p.rsplit_once('.').map(|x| x.1), Some("md" | "txt" | "rst" | "markdown" | "mdx" | "adoc"))
}

pub fn relevant(root: &str, task: &str, limit: usize) -> Vec<(String, f32, Vec<Symbol>)> {
    let mut tw = words(task);
    tw.sort();
    tw.dedup();
    if limit == 0 {
        return vec![];
    }
    // Whole identifiers in the task, to reward the file that defines exactly the symbol named.
    let idents: HashSet<String> = task
        .split(|c: char| !(c.is_alphanumeric() || c == '_'))
        .filter(|t| t.len() >= 3)
        .map(str::to_lowercase)
        .collect();
    with_index(root, |ix, base| {
        let named = named_in(&ix.files, base, task);
        let mut exact_df: HashMap<String, f32> = HashMap::new();
        for e in ix.files.values() {
            let mut seen = HashSet::new();
            for y in &e.syms {
                let l = y.name.to_lowercase();
                if idents.contains(&l) && seen.insert(l.clone()) {
                    *exact_df.entry(l).or_default() += 1.0;
                }
            }
        }
        // Every stem is a prefix of its word, so a plain substring test skips the costly `words` for most names.
        let hit = |s: &str| {
            let l = s.to_lowercase();
            tw.iter().any(|w| l.contains(w.as_str()))
        };
        let (tot, nf) = ix.files.values().filter(|e| !e.syms.is_empty()).fold((0, 0), |a, e| (a.0 + e.syms.len(), a.1 + 1));
        let avg = (tot as f32 / nf.max(1) as f32).max(1.0);
        let rows: Vec<(&String, &Entry, HashSet<String>, HashMap<String, u32>)> = ix
            .files
            .iter()
            .map(|(p, e)| {
                let mut sc = HashMap::new();
                for s in e.syms.iter().filter(|s| hit(&s.name)) {
                    for w in words(&s.name).into_iter().filter(|w| tw.contains(w)) {
                        *sc.entry(w).or_default() += 1;
                    }
                }
                let pw = if hit(p) { words(p).into_iter().filter(|w| tw.contains(w)).collect() } else { HashSet::new() };
                (p, e, pw, sc)
            })
            .collect();
        let mut df: HashMap<&str, f32> = HashMap::new();
        for (_, _, pw, sc) in &rows {
            for w in tw.iter().filter(|w| pw.contains(*w) || sc.contains_key(*w)) {
                *df.entry(w.as_str()).or_default() += 1.0;
            }
        }
        let n = ix.files.len() as f32;
        let mut scored: Vec<(&String, &Entry, f32)> = rows
            .iter()
            .filter_map(|(p, e, pw, sc)| {
                // BM25 length normalisation by symbol count (b = 1) so a hub file does not win by size.
                let norm = e.syms.len().max(1) as f32 / avg;
                let mut s: f32 = tw
                    .iter()
                    .map(|w| {
                        let tf = if pw.contains(w) { 2.0 } else { 0.0 } + sc.get(w).map_or(0.0, |&c| c.min(3) as f32);
                        let d = df.get(w.as_str()).copied().unwrap_or(1.0);
                        (1.0 + (n - d + 0.5) / (d + 0.5)).ln() * tf * 2.2 / (tf + 1.2 * norm)
                    })
                    .sum();
                // Outside the length norm: defining the named symbol is the strongest signal, scaled by its rarity.
                let mut exact: Vec<String> = e.syms.iter().map(|y| y.name.to_lowercase()).filter(|l| exact_df.contains_key(l)).collect();
                exact.sort();
                exact.dedup();
                s += exact.iter().map(|l| 6.0 * (1.0 + n / exact_df[l]).ln()).sum::<f32>();
                if named.contains(p) {
                    s += 100.0;
                } else if is_doc(p) {
                    s *= 0.5;
                }
                (s > 0.0).then_some((*p, *e, s))
            })
            .collect();
        scored.sort_by(|a, b| b.2.total_cmp(&a.2).then_with(|| a.0.cmp(b.0)));
        scored.truncate(limit);
        scored
            .into_iter()
            .map(|(p, e, s)| {
                // Best coverage of the task words first, tests last, then the shorter name.
                let mut m: Vec<(bool, f32, usize, &Sym)> = e
                    .syms
                    .iter()
                    .filter(|y| hit(&y.name))
                    .filter_map(|y| {
                        let w = words(&y.name);
                        let k = w.iter().filter(|x| tw.contains(x)).count();
                        (k > 0).then(|| (w.iter().any(|x| x == "test"), k as f32 / w.len() as f32, w.len(), y))
                    })
                    .collect();
                m.sort_by(|a, b| a.0.cmp(&b.0).then(b.1.total_cmp(&a.1)).then(a.2.cmp(&b.2)).then(a.3.line.cmp(&b.3.line)));
                (p.clone(), s, make(base, m.into_iter().take(5).map(|m| (p.as_str(), m.3)).collect()))
            })
            .collect()
    })
}

pub fn repo_map(root: &str, budget_chars: usize) -> String {
    fn add(out: &mut String, line: &str, budget: usize) -> bool {
        let ok = out.len() + line.len() + 1 + 24 <= budget; // 24 reserves the "… N more files" trailer
        if ok {
            out.push_str(line);
            out.push('\n');
        }
        ok
    }
    with_index(root, |ix, _| {
        let mut dirs: BTreeMap<String, usize> = BTreeMap::new();
        for p in ix.files.keys() {
            let parts: Vec<&str> = p.split('/').collect();
            let depth = parts.len() - 1;
            if depth == 0 {
                *dirs.entry("./".into()).or_default() += 1;
            }
            for d in 1..=depth.min(2) {
                *dirs.entry(parts[..d].join("/") + "/").or_default() += 1;
            }
        }
        let links: HashSet<&str> = ix.files.values().flat_map(|e| e.links.iter().map(String::as_str)).collect();
        let mut central: Vec<(&String, &Entry, usize)> = ix
            .files
            .iter()
            .filter(|(_, e)| e.syms.iter().any(|s| s.top))
            .map(|(p, e)| (p, e, e.syms.len() + if links.contains(p.as_str()) || links.contains(p.rsplit('/').next().unwrap_or(p)) { 1000 } else { 0 }))
            .collect();
        central.sort_by(|a, b| b.2.cmp(&a.2).then_with(|| a.0.cmp(b.0)));
        let mut out = String::new();
        if ix.truncated {
            add(&mut out, &format!("(index capped at {MAX_FILES} files)"), budget_chars);
        }
        // The directory section takes at most half the budget, biggest directories first, so symbols always fit.
        let mut ds: Vec<_> = dirs.into_iter().collect();
        ds.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        let (mut used, mut shown) = (0, Vec::new());
        for (d, n) in ds {
            let line = format!("{d} ({n} files)");
            if used + line.len() + 1 > budget_chars / 2 {
                break;
            }
            used += line.len() + 1;
            shown.push(line);
        }
        shown.sort();
        for l in &shown {
            add(&mut out, l, budget_chars);
        }
        let mut started = 0;
        'files: for (p, e, _) in &central {
            let mut shown = false;
            for s in e.syms.iter().filter(|s| s.top).take(12) {
                if !add(&mut out, &format!("{p}:{} {} {}", s.line, s.kind, s.name), budget_chars) {
                    started += shown as usize;
                    break 'files;
                }
                shown = true;
            }
            started += 1;
        }
        let more = format!("… {} more files", central.len() - started.min(central.len()));
        if started < central.len() && out.len() + more.len() <= budget_chars {
            out.push_str(&more);
        }
        out
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;

    struct Tmp(std::path::PathBuf);
    impl Tmp {
        fn new(files: &[(&str, &str)]) -> Tmp {
            static N: AtomicUsize = AtomicUsize::new(0);
            let t = Tmp(std::env::temp_dir().join(format!("leo-graph-{}-{}", std::process::id(), N.fetch_add(1, Relaxed))));
            for (p, s) in files {
                t.put(p, s);
            }
            t
        }
        fn put(&self, p: &str, s: &str) {
            let f = self.0.join(p);
            fs::create_dir_all(f.parent().unwrap()).unwrap();
            fs::write(f, s).unwrap();
        }
        fn root(&self) -> &str {
            self.0.to_str().unwrap()
        }
        fn mtime(&self, p: &str, t: Option<SystemTime>) -> SystemTime {
            let f = fs::File::options().write(true).open(self.0.join(p)).unwrap();
            if let Some(t) = t {
                f.set_modified(t).unwrap();
            }
            f.metadata().unwrap().modified().unwrap()
        }
        fn age(&self, secs: u64) {
            let r = lk(&REG).get(&canon(self.root()).unwrap()).cloned().unwrap();
            lk(&r.index).listed = Instant::now().checked_sub(Duration::from_secs(secs));
        }
    }
    impl Drop for Tmp {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn outl(t: &Tmp, p: &str) -> Vec<String> {
        outline(t.root(), p).unwrap().iter().map(|s| format!("{} {}@{}", s.kind, s.name, s.line)).collect()
    }

    #[test]
    fn extracts_through_one_code_path() {
        let t = Tmp::new(&[
            ("a.rs", "/* block\nfn hidden() {}\n*/\npub struct Foo;\nimpl<T> Foo<T> {\n    pub async fn go(&self) {}\n}\npub(crate) enum E {}\nconst MAX: usize = 1;\nmacro_rules! m { () => {} }\n// fn commented() {}\npub const fn k() {}\n"),
            ("a.ts", "export function foo(a) {}\nexport const bar = (x) => x;\nconst baz = async () => {};\nexport const LIMIT = 5;\nexport interface Opts {}\nclass Widget extends B {\n  inner = () => 1;\n}\ntype Id = string;\nfunction* gen() {}\n"),
            ("a.py", "class A:\n    def m(self): pass\nasync def top(): pass\n# def c\n"),
            ("a.go", "type T struct {\n}\nfunc (t *T) Run() {}\nfunc Free() {\n\tx := 1\n}\n"),
            ("a.rb", "module Shop\n  class Cart < Base\n    def add(item)\n    end\n    def self.build\n  end\nend\n"),
            ("a.ex", "defmodule MyApp.Cart do\n  def add(item) do\n    item\n  end\n  defp helper, do: 1\nend\n"),
            ("a.md", "# Title\nintro\n```\n# not-heading\n```\n## Usage\n"),
            ("a.yml", "name: demo\n# comment\nversion: 1\ndeps:\n  foo: 1\n  bar: 2\n"),
            ("a.zz", "pub fn main() void {\nPoint :: struct {\n    x: i32,\n}\n\ncompute(a, b) {\ncall.foo(x) {\n"),
            ("a.txt", "class of problems\ntype foo bar\n"),
        ]);
        assert_eq!(outl(&t, "a.rs"), ["struct Foo@4", "impl Foo@5", "fn go@6", "enum E@8", "const MAX@9", "macro m@10", "fn k@12"]);
        assert_eq!(outl(&t, "a.ts"), ["fn foo@1", "fn bar@2", "fn baz@3", "const LIMIT@4", "interface Opts@5", "class Widget@6", "type Id@9", "fn gen@10"]);
        assert_eq!(outl(&t, "a.py"), ["class A@1", "fn m@2", "fn top@3"]);
        assert_eq!(outl(&t, "a.go"), ["type T@1", "method Run@3", "fn Free@4"]);
        assert_eq!(outl(&t, "a.rb"), ["module Shop@1", "class Cart@2", "fn add@3", "fn build@5"]);
        assert_eq!(outl(&t, "a.ex"), ["module MyApp.Cart@1", "fn add@2", "fn helper@5"]);
        assert_eq!(outl(&t, "a.md"), ["heading Title@1", "heading Usage@6"]);
        assert_eq!(outl(&t, "a.yml"), ["key name@1", "key version@3", "key deps@4"]);
        assert_eq!(outl(&t, "a.zz"), ["fn main@1", "block Point@2", "block compute@6"]);
        assert!(outl(&t, "a.txt").is_empty());
        assert_eq!(outline(t.root(), "a.rs").unwrap()[2].signature, "pub async fn go(&self) {}");
    }

    #[test]
    fn false_symbols_and_recall_regressions_from_the_review() {
        let t = Tmp::new(&[
            ("a.rs", "pub fn run() {\n    let c = Command::new(\"git\")\n        .args([\"x\"]);\n    Self {\n        a: 1,\n    }\n    Ok(Self {\n        a: 1,\n    })\n    Some(x) => {\n    }\n}\n"),
            ("a.js", "describe('x', () => {\n  it('y', () => {\n    useEffect(() => {\n    foo(bar, () => {\n    test('z', function () {\n  });\n});\nclass A {\n  run(a) {\n  }\n  get value() {\n  }\n}\nconst fs = require('fs');\n"),
            ("a.go", "func main() {\n    go func() {\n    }()\n}\n"),
            ("a.py", "\"\"\"Doc.\n\n    Args:\n        x: 1\n    Returns:\n        y\n    Example:\n        class Foo:\n\"\"\"\ndef real(): pass\n"),
            ("a.sh", "run() {\ncat <<'JSON'\n{}\nJSON\npython <<'PY'\nprint(1)\nPY\n}\n"),
            ("a.ex", "defmodule MyApp.Accounts.User do\n  def valid?(u), do: true\n  def save!(u) do\n  end\nend\n"),
            ("a.rb", "class Admin::UsersController < ApplicationController\n  def valid?\n  end\nend\n"),
            ("a.scala", "case class Point(x: Int)\nobject Main {\n}\ntrait T {\n}\n"),
            ("a.c", "int main(int argc, char **argv) {\n    if (argc) {\n        return foo(1);\n    }\n}\nstatic int add(int a)\n{\n    return a;\n}\ntypedef struct Foo {\n} Foo;\nint proto(int);\nconst char *name(void) {\n}\n"),
            ("A.java", "package com.x.y;\npublic class A {\n    Map<String,Integer> counts() {\n    }\n    public void go(int a) {\n        if (a) {\n        }\n        foo(a);\n        new Thread() {\n        }\n    }\n}\n"),
            ("a.cs", "namespace X.Y\n{\n    public class A\n    {\n        public void Go()\n        {\n        }\n    }\n}\n"),
            ("b.md", "\u{feff}# Title\n~~~\n# in-tilde\n~~~\n"),
        ]);
        assert_eq!(outl(&t, "a.rs"), ["fn run@1"]);
        assert_eq!(outl(&t, "a.js"), ["class A@8", "fn run@9", "fn value@11"]);
        assert_eq!(outl(&t, "a.go"), ["fn main@1"]);
        assert_eq!(outl(&t, "a.py"), ["fn real@10"]);
        assert_eq!(outl(&t, "a.sh"), ["fn run@1"]);
        assert_eq!(outl(&t, "a.ex"), ["module MyApp.Accounts.User@1", "fn valid?@2", "fn save!@3"]);
        assert_eq!(outl(&t, "a.rb"), ["class Admin::UsersController@1", "fn valid?@2"]);
        assert_eq!(outl(&t, "a.scala"), ["class Point@1", "object Main@2", "trait T@4"]);
        assert_eq!(outl(&t, "a.c"), ["fn main@1", "fn add@6", "struct Foo@10", "fn proto@12", "fn name@13"]);
        assert_eq!(outl(&t, "A.java"), ["class A@2", "fn counts@3", "fn go@5"]);
        assert_eq!(outl(&t, "a.cs"), ["namespace X.Y@1", "class A@3", "fn Go@5"]);
        assert_eq!(outl(&t, "b.md"), ["heading Title@1"]);
        assert_eq!(symbols(t.root(), "UsersController", 3)[0].name, "Admin::UsersController");
    }

    #[test]
    fn ranks_exact_prefix_substring_subsequence() {
        let t = Tmp::new(&[("a.rs", "fn parse() {}\nfn parser() {}\nfn reparse() {}\nfn pa_rse() {}\nfn other() {}\n"), ("zz/q.rs", "fn parse() {}\n")]);
        let got: Vec<_> = symbols(t.root(), "PARSE", 10).iter().map(|s| format!("{}:{}", s.path, s.name)).collect();
        assert_eq!(got, ["a.rs:parse", "zz/q.rs:parse", "a.rs:parser", "a.rs:reparse", "a.rs:pa_rse"]);
        assert_eq!(symbols(t.root(), "parse", 2).len(), 2);
        let t = Tmp::new(&[("a.yml", "name: x\n"), ("z/b.rs", "fn name() {}\nfn parse_everything_in_the_world() {}\nfn parser() {}\n")]);
        assert_eq!(symbols(t.root(), "name", 2).iter().map(|s| s.kind).collect::<Vec<_>>(), ["fn", "key"]);
        assert_eq!(symbols(t.root(), "pars", 3)[0].name, "parser");
    }

    #[test]
    fn refs_match_whole_words_and_skip_definitions() {
        let t = Tmp::new(&[("a.rs", "fn foo() {}\nfoo_bar(); xfoo();\nfoo();\nimpl T for foo {}\n"), ("notes.txt", "call foo here\n"), ("node_modules/x.txt", "foo\n"), ("b.bin", "foo\0")]);
        let mut hits: Vec<_> = refs(t.root(), "foo", 10).iter().map(|h| format!("{}:{}:{}", h.path, h.line, h.text)).collect();
        hits.sort();
        assert_eq!(hits, ["a.rs:3:foo();", "a.rs:4:impl T for foo {}", "notes.txt:1:call foo here"]);
        assert_eq!(refs(t.root(), "foo", 1).len(), 1);
        assert!(!refs_truncated(t.root(), "foo", 5).1);
    }

    #[test]
    fn cache_follows_touch_and_the_relist_interval() {
        let t = Tmp::new(&[("a.rs", "fn one() {}\n"), ("b.rs", "fn keep() {}\n")]);
        let r = t.root();
        let m1 = t.mtime("a.rs", None);
        assert_eq!(symbols(r, "one", 5).len(), 1);
        t.put("a.rs", "fn two() {}\n");
        t.mtime("a.rs", Some(m1));
        assert!(symbols(r, "two", 5).is_empty(), "same mtime and size, no touch");
        t.put("a.rs", "fn three() {}\n");
        assert!(symbols(r, "three", 5).is_empty(), "no re-list inside the interval");
        touch(r, &[format!("{r}/a.rs")]);
        assert_eq!((symbols(r, "three", 5).len(), symbols(r, "one", 5).len()), (1, 0));
        t.put("c.rs", "fn fresh() {}\n");
        fs::remove_file(t.0.join("b.rs")).unwrap();
        touch(r, &["./c.rs".into(), "b.rs".into(), "/elsewhere/x.rs".into()]);
        assert_eq!((symbols(r, "fresh", 5).len(), symbols(r, "keep", 5).len()), (1, 0));
        t.put("a.rs", "fn four_four() {}\n");
        t.age(31);
        assert_eq!(symbols(r, "four", 5).len(), 1, "a full re-list sees size changes");
    }

    #[test]
    fn touch_never_waits_for_an_index_lock() {
        let t = Tmp::new(&[("a.rs", "fn one() {}\n")]);
        assert_eq!(symbols(t.root(), "one", 5).len(), 1);
        let r = lk(&REG).get(&canon(t.root()).unwrap()).cloned().unwrap();
        let held = lk(&r.index);
        touch(t.root(), &["a.rs".into()]);
        assert_eq!(lk(&r.dirty).len(), 1);
        drop(held);
        let (u, v) = (Tmp::new(&[("a.rs", "fn other() {}\n")]), Tmp::new(&[]));
        assert_eq!(symbols(u.root(), "other", 5).len(), 1);
        assert!(symbols("/no/such/root", "x", 5).is_empty() && refs(v.root(), "x", 5).is_empty());
    }

    #[test]
    fn registry_keeps_the_most_recent_roots() {
        let mut reg = BTreeMap::new();
        for i in 0..9u64 {
            let r = Arc::<Root>::default();
            r.used.store(i, Relaxed);
            reg.insert(format!("/r{i}"), r);
            evict(&mut reg, MAX_ROOTS);
        }
        assert_eq!(reg.keys().map(String::as_str).collect::<Vec<_>>(), ["/r3", "/r4", "/r5", "/r6", "/r7", "/r8"]);
    }

    #[test]
    #[cfg(unix)]
    fn symlinks_are_never_followed() {
        let out = Tmp::new(&[("secret.txt", "TOKEN=abc\nfn leaked_symbol() {}\n"), ("dir/in.rs", "fn leaked_dir() {}\n")]);
        let t = Tmp::new(&[("a.rs", "fn real() {}\n")]);
        std::os::unix::fs::symlink(out.0.join("secret.txt"), t.0.join("link.rs")).unwrap();
        std::os::unix::fs::symlink(out.0.join("dir"), t.0.join("ld")).unwrap();
        assert!(outline(t.root(), "link.rs").is_err());
        assert!(refs(t.root(), "TOKEN", 5).is_empty() && symbols(t.root(), "leaked", 5).is_empty());
        touch(t.root(), &["link.rs".into(), "ld/in.rs".into()]);
        assert!(outline(t.root(), "ld/in.rs").is_err() && symbols(t.root(), "leaked", 5).is_empty());
        assert_eq!(outline(t.root(), "a.rs").unwrap().len(), 1);
    }

    #[test]
    fn outline_rejects_escapes() {
        let t = Tmp::new(&[("a.rs", "fn one() {}\n"), ("d/b.rs", "fn two() {}\n")]);
        for bad in ["../x.rs", "/etc/passwd", "d/../../x.rs", "missing.rs"] {
            assert!(outline(t.root(), bad).is_err(), "{bad}");
        }
        assert_eq!(outline(t.root(), "./d/../a.rs").unwrap()[0].name, "one");
    }

    #[test]
    fn named_files_match_on_path_boundaries() {
        let t = Tmp::new(&[("main.rs", "fn a() {}\n"), ("src/bin/main.rs", "fn b() {}\n"), ("README.md", "# R\n"), ("docs/README.md", "# D\n"), ("src/a/mod.rs", "fn c() {}\n"), ("src/b/mod.rs", "fn d() {}\n"), ("src/ui.rs", "fn e() {}\n")]);
        let (r, abs) = (t.root(), format!("see {}/src/a/mod.rs", fs::canonicalize(t.root()).unwrap().display()));
        let n = |task: &str| named_files(r, task);
        assert_eq!(n("change src/bin/main.rs"), ["src/bin/main.rs"]);
        assert_eq!(n("update docs/README.md."), ["docs/README.md"]);
        assert_eq!(n("edit src/a/mod.rs"), ["src/a/mod.rs"]);
        assert_eq!(n(&abs), ["src/a/mod.rs"]);
        assert_eq!(n("fix ui.rs"), ["src/ui.rs"]);
        assert_eq!(n("check `./main.rs`, then docs"), ["main.rs"]);
        assert!(n("edit mod.rs and xsrc/ui.rs and v1.2").is_empty());
    }

    #[test]
    fn relevant_ranks_named_symbols_and_literal_paths() {
        let t = Tmp::new(&[("src/net/http_client.rs", "fn send_request() {}\n"), ("src/db/store.rs", "fn save_record() {}\nfn load_record() {}\n"), ("src/ui/panel.rs", "fn draw_panel() {}\n")]);
        let got = relevant(t.root(), "make saveRecord retry on failure", 3);
        assert_eq!((got[0].0.as_str(), got[0].2[0].name.as_str()), ("src/db/store.rs", "save_record"));
        assert_eq!(got[0].2[0].signature, "fn save_record() {}");
        let got = relevant(t.root(), "look at src/ui/panel.rs and saveRecord", 3);
        assert_eq!(got[0].0, "src/ui/panel.rs");
    }

    #[test]
    fn relevant_literal_boost_stems_hubs_docs_and_tests() {
        let t = Tmp::new(&[
            ("main.rs", "fn start() {}\n"),
            ("src/bin/main.rs", "fn start() {}\n"),
            ("README.md", "# Readme\n"),
            ("docs/README.md", "# Readme\n"),
            ("src/ui.rs", "fn draw() {}\n"),
            ("src/a/mod.rs", "fn one() {}\n"),
            ("src/b/mod.rs", "fn two() {}\n"),
            ("retry.rs", "fn retry_with_backoff() {}\n"),
            ("hub.rs", "fn http_client_new() {}\nfn http_get() {}\nfn client_close() {}\nfn request_send() {}\nfn request_id() {}\nfn retry_policy() {}\nfn backoff_ms() {}\nfn alpha() {}\nfn beta() {}\nfn gamma() {}\n"),
            ("src/mcp.rs", "fn route_worker_tier() {}\n"),
            ("notes/route.md", "# Route worker tier by difficulty\n## Route the worker\n## Tier by difficulty\n## Worker difficulty\n"),
            ("src/parse.rs", "fn parse() {}\n"),
            ("src/cache.rs", "fn lookup() {}\n"),
            ("src/steer.rs", "fn steer_params_match_the_app_server_schema() {}\nfn steer() {}\n"),
            ("filler.rs", "fn zeta() {}\n"),
            ("filler2.rs", "fn eta() {}\n"),
        ]);
        let r = t.root();
        let top = |task: &str| relevant(r, task, 3).iter().map(|f| f.0.clone()).collect::<Vec<_>>();
        let got = relevant(r, "change src/bin/main.rs", 5);
        assert_eq!(got[0].0, "src/bin/main.rs");
        assert!(got.iter().all(|f| f.0 != "main.rs" || f.1 < 50.0), "the root main.rs is not boosted");
        assert_eq!(top("update docs/README.md")[0], "docs/README.md");
        assert!(relevant(r, "update docs/README.md", 5).iter().all(|f| f.0 != "README.md" || f.1 < 50.0));
        assert_eq!(top("edit src/a/mod.rs")[0], "src/a/mod.rs");
        assert!(relevant(r, "edit src/a/mod.rs", 8).iter().all(|f| f.0 != "src/b/mod.rs" || f.1 < 50.0));
        assert_eq!(top("fix ui.rs"), ["src/ui.rs"]);
        assert_eq!(top("add retry with backoff to http client request")[0], "retry.rs", "a focused file beats a hub");
        assert_eq!(top("route worker tier by difficulty automatically in delegate")[0], "src/mcp.rs", "code beats notes");
        assert_eq!(top("fix the parsers")[0], "src/parse.rs");
        assert_eq!(top("improve caching")[0], "src/cache.rs");
        assert_eq!(top("edit notes/route.md")[0], "notes/route.md", "a named doc keeps full weight");
        let steer = &relevant(r, "steer params", 1)[0].2;
        assert_eq!(steer[0].name, "steer");
    }

    #[test]
    fn repo_map_respects_budget() {
        let files: Vec<(String, String)> = (0..30).map(|i| (format!("src/m{i}.rs"), format!("fn item_{i}() {{}}\nstruct S{i};\n"))).collect();
        let t = Tmp::new(&files.iter().map(|f| (f.0.as_str(), f.1.as_str())).collect::<Vec<_>>());
        let small = repo_map(t.root(), 200);
        assert!(small.len() <= 200 && small.ends_with("more files"), "{small}");
        let big = repo_map(t.root(), 100_000);
        assert!(big.contains("src/ (30 files)") && big.contains("src/m3.rs:1 fn item_3") && !big.contains("more files"));
    }

    #[test]
    fn repo_map_keeps_symbols_when_directories_are_many() {
        let files: Vec<(String, String)> = (0..400).map(|i| (format!("pkg{i}/sub/x.rs"), "fn f() {}\n".to_string())).collect();
        let t = Tmp::new(&files.iter().map(|f| (f.0.as_str(), f.1.as_str())).collect::<Vec<_>>());
        let m = repo_map(t.root(), 4000);
        assert!(m.len() <= 4000 && m.contains(" fn f") && m.contains("more files"), "{m}");
    }
}
