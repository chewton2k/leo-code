// Blocking file scans: never call from the UI thread.
use std::collections::{BTreeMap, BinaryHeap, HashMap, HashSet};
use std::fs;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::io::Read;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Component, Path};
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering::Relaxed};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant, SystemTime};

const MAX_BYTES: u64 = 1 << 20;
const MAX_FILES: usize = 50_000;
const MAX_ROOTS: usize = 6;
const RELIST: Duration = Duration::from_secs(30);
const GIT_WAIT: Duration = Duration::from_secs(5);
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
    ("enum", "enum"), ("union", "union"), ("trait", "trait"), ("impl", "impl"), ("protocol", "protocol"), ("extension", "extension"), ("module", "module"), ("defmodule", "module"),
    ("mod", "mod"), ("namespace", "namespace"), ("record", "record"), ("object", "object"), ("macro", "macro"), ("macro_rules", "macro"),
    ("defmacro", "macro"), ("let", "const"), ("const", "const"),
];
// Control flow and call-like words that the block fallback must never report as a definition.
const CTRL: &[&str] = &[
    "if", "else", "elif", "for", "while", "switch", "case", "match", "try", "catch", "finally", "return", "var", "use", "import", "from", "with", "do", "loop", "unless", "until", "when", "guard", "select", "defer", "throw", "yield",
    "await", "default", "end", "Some", "Ok", "Err", "None", "Self", "new", "describe", "it", "test", "useEffect", "func", "Args", "Returns", "Example", "Raises", "Yields", "using", "foreach", "lock", "synchronized", "super", "this",
    "typeof", "sizeof", "typedef",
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
    doc: Option<Box<str>>,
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
    line.bytes().take_while(|b| matches!(b, b' ' | b'\t')).map(|b| if b == b'\t' { 4 } else { 1 }).sum()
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
    let w = loop {
        let w = ident(t);
        if t.starts_with("pub(") {
            t = t[t.find(')')? + 1..].trim_start();
        } else if t.starts_with('@') {
            t = t[t.find(char::is_whitespace)?..].trim_start();
        } else if t[w.len()..].starts_with(' ') && MODS.contains(&w) {
            t = t[w.len()..].trim_start();
        } else {
            break w;
        }
    };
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
    } else if kind == "fn" && !r.starts_with('=') {
        let head = r.split('(').next().unwrap_or(r);
        if let Some(i) = head.rfind('.') {
            r = &head[i + 1..];
        }
    }
    let mut name = ident(r);
    if name.is_empty() {
        return None;
    }
    if r[name.len()..].starts_with(' ') && !r[name.len()..].trim_start().starts_with('=') && (KW.iter().any(|k| k.0 == name) || MODS.contains(&name)) {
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
    let strict = mode < 3;
    if mode == 0 || indent > if strict { 8 } else { 4 } || first.is_empty() || CTRL.contains(&first) {
        return None;
    }
    let nl = after.iter().find(|l| !l.trim().is_empty());
    let (next, nind) = (nl.map_or("", |l| l.trim()), nl.map_or(0, |l| indent_of(l)));
    let proto = mode == 2 && indent == 0 && t.ends_with(");");
    let open = t.ends_with('{') || next.starts_with('{') || proto || (!strict && (t.ends_with(':') || (nind > indent && !t.ends_with([',', '(', '[', '\\', '.', '+', '&', '|']))));
    if !open || t.contains("=>") || has_word(t, "function") || next.starts_with('.') || t.matches('(').count() != t.matches(')').count() {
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

fn clip(s: &str) -> Option<Box<str>> {
    let s = s.trim_matches(|c: char| c.is_whitespace() || "/*!#-".contains(c));
    (!s.is_empty()).then(|| s.chars().take(120).collect::<String>().into())
}

// First line of the doc comment directly above line `i` (attributes and decorators skipped) or, in Python, of the docstring below it.
fn doc_of(lines: &[&str], i: usize, py: bool) -> Option<Box<str>> {
    if py && let Some(t) = lines.get(i + 1).map(|l| l.trim().trim_start_matches(['r', 'u', 'R'])) && let Some(q) = ["\"\"\"", "'''"].into_iter().find(|q| t.starts_with(q)) {
        let first = t[3..].split(q).next().unwrap_or("");
        let next = lines.get(i + 2).map_or("", |l| l.split(q).next().unwrap_or(""));
        if let Some(d) = clip(if first.trim().is_empty() { next } else { first }) {
            return Some(d);
        }
    }
    let (mut j, mut best, mut blk) = (i, None, false);
    while j > 0 {
        let t = lines[j - 1].trim();
        j -= 1;
        if !blk && (t.starts_with("#[") || t.starts_with('@')) {
            continue;
        }
        blk |= t.ends_with("*/") && !t.starts_with("//");
        if !(blk || t.starts_with("//") || t.starts_with("--") || t == "#" || t.starts_with("# ")) {
            break;
        }
        best = clip(t).or(best);
        blk &= !t.starts_with("/*");
    }
    best
}

// C `typedef`: a one-line or function-pointer alias is named by its last identifier; an anonymous struct, union or enum body by the line that closes it. A named tag is left to `keyword`.
fn typedef<'a>(t: &'a str, ind: usize, after: &[&'a str]) -> Option<&'a str> {
    let r = t.strip_prefix("typedef ")?.trim_start();
    let at = |s: &'a str| ident(s.trim_start_matches(['*', ' ']));
    let n = if let (Some(i), false) = (r.find("(*"), r.contains('{')) {
        at(&r[i + 2..])
    } else if let Some(i) = r.rfind('}') {
        at(&r[i + 1..])
    } else if r.contains('{') || !r.ends_with(';') {
        if r.split('{').next()?.split_whitespace().count() != 1 {
            return None;
        }
        let l = after.iter().take(2000).find(|l| indent_of(l) == ind && l.trim_start().starts_with('}'))?;
        at(&l.trim_start()[1..])
    } else {
        let head = r.split('(').next()?.trim_end_matches([';', ' ']);
        head.rsplit(|c| !is_id(c)).next()?
    };
    (!n.is_empty()).then_some(n)
}

// Module-level constants: Rust `static`, Python UPPER_CASE and a typed Go `const`; `go_member` is a line inside a Go `const (` or `var (` block.
fn konst<'a>(ext: &str, t: &'a str, ind: usize) -> Option<&'a str> {
    if ind > 0 {
        return None;
    }
    let (n, rest) = match ext {
        "rs" => {
            let t = t.strip_prefix("pub").map_or(t, |r| r.trim_start_matches(|c| c != ' ').trim_start());
            let r = t.strip_prefix("static ")?;
            let r = r.strip_prefix("mut ").unwrap_or(r);
            let n = ident(r);
            return (!n.is_empty() && r[n.len()..].starts_with(':')).then_some(n);
        }
        "go" => {
            let r = t.strip_prefix("const ")?.trim_start();
            (ident(r), r[ident(r).len()..].trim_start())
        }
        "py" => (ident(t), t[ident(t).len()..].trim_start()),
        _ => return None,
    };
    let upper = n.len() > 1 && n.starts_with(char::is_uppercase) && n.chars().all(|c| c.is_uppercase() || c.is_ascii_digit() || c == '_');
    let assign = (rest.starts_with(':') && rest.contains('=')) || (rest.starts_with('=') && !rest.starts_with("=="));
    ((ext == "go" && !n.is_empty() && (assign || rest.starts_with(is_id))) || (upper && assign)).then_some(n)
}

fn go_member(t: &str) -> Option<&str> {
    let n = ident(t);
    let rest = t[n.len()..].trim_start();
    (n != "_" && n.starts_with(|c: char| c.is_alphabetic() || c == '_') && (rest.is_empty() || rest.starts_with(|c| is_id(c) || "=,[*/".contains(c)))).then_some(n)
}

fn extract(ext: &str, text: &str) -> Vec<Sym> {
    let lines: Vec<&str> = text.lines().collect();
    let doc = matches!(ext, "md" | "markdown" | "mdx" | "adoc" | "asciidoc" | "rst");
    let data = matches!(ext, "json" | "yaml" | "yml" | "toml");
    let (m, docstrings) = (mode(ext), matches!(ext, "py" | "ex" | "exs"));
    let (mut found, mut block_c, mut fence, mut quoted, mut gb) = (Vec::new(), false, false, false, None::<usize>);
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
            let mut member = None;
            if let Some(g) = gb {
                if ind == 0 {
                    gb = None;
                } else if g == 0 || g == ind {
                    member = go_member(t).inspect(|_| gb = Some(ind));
                }
            } else if ext == "go" && ind == 0 && t.strip_suffix('(').is_some_and(|h| matches!(h.trim_end(), "const" | "var")) {
                gb = Some(0);
            }
            let td = (m == 2).then(|| typedef(t, ind, after)).flatten().map(|n| ("type", n));
            let found_here = member.map(|n| ("const", n)).or(td).or_else(|| keyword(t.trim_start_matches('('), ind)).or_else(|| block(t, ind, after, m)).or_else(|| konst(ext, t, ind).map(|n| ("const", n)));
            if let Some((k, n)) = found_here {
                found.push((i, ind, k, n));
            }
        }
    }
    if data {
        let m = found.iter().map(|f| f.1).min().unwrap_or(0);
        found.retain(|f| f.1 == m);
        found.truncate(50);
    }
    let code = !doc && !data;
    found.into_iter().map(|(i, ind, kind, name)| Sym { name: name.into(), doc: code.then(|| doc_of(&lines, i, ext == "py")).flatten(), kind, line: i as u32 + 1, top: ind == 0 }).collect()
}

fn admit(p: &str) -> bool {
    !p.split('/').any(|c| SKIP.contains(&c)) && !p.rsplit_once('.').is_some_and(|(_, e)| SKIP_EXT.iter().any(|x| x.eq_ignore_ascii_case(e))) && !p.ends_with(".min.js")
}

fn walk(base: &Path, dir: &Path, keep: fn(&str) -> bool, out: &mut Vec<String>) {
    let Ok(rd) = fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let name = e.file_name();
        let (Some(n), Ok(ft)) = (name.to_str(), e.file_type()) else { continue };
        if out.len() > MAX_FILES {
            return;
        }
        if ft.is_dir() {
            let path = e.path();
            if SKIP.contains(&n) {
                continue;
            }
            match path.strip_prefix(base) {
                Ok(repo) if path.join(".git").is_dir() => out.extend(tracked(&path, keep).iter().map(|p| repo.join(p).to_string_lossy().into_owned())),
                _ => walk(base, &path, keep, out),
            }
        } else if let (true, Ok(r)) = (ft.is_file(), e.path().strip_prefix(base)) {
            out.push(r.to_string_lossy().into_owned());
        }
    }
}

// Stdout of `cmd`, or None if it fails or outlives `wait` (then its process group is killed).
fn capped(mut cmd: Command, wait: Duration) -> Option<Vec<u8>> {
    crate::env::run_capped(&mut cmd, wait, usize::MAX).ok().filter(|r| r.0.success()).map(|r| r.1)
}

fn tracked(base: &Path, keep: fn(&str) -> bool) -> Vec<String> {
    let mut git = Command::new("git");
    git.args(["--no-optional-locks", "-c", "core.fsmonitor=false", "-C"]).arg(base).args(["ls-files", "-z", "--cached", "--others", "--exclude-standard"]);
    let mut v: Vec<String> = match capped(git, GIT_WAIT) {
        Some(o) => String::from_utf8_lossy(&o).split('\0').filter(|s| !s.is_empty()).map(String::from).collect(),
        None => {
            let mut v = Vec::new();
            walk(base, base, keep, &mut v);
            v.sort();
            v
        }
    };
    v.retain(|p| keep(p));
    v
}

pub(crate) fn list(base: &Path) -> (Vec<String>, bool) {
    let mut v = tracked(base, admit);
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

#[cfg(target_os = "macos")]
const NO_LINKS: i32 = libc::O_NOFOLLOW_ANY;
// shortcut: only the last component is checked off macOS; walk with openat if leo ships elsewhere.
#[cfg(not(target_os = "macos"))]
const NO_LINKS: i32 = libc::O_NOFOLLOW;

// The open itself refuses links, so one swapped in after a path was checked reads nothing. `base` must be canonical.
pub(crate) fn read_inside(base: &Path, p: &str, max: u64) -> Option<String> {
    let file = fs::File::options().read(true).custom_flags(NO_LINKS | libc::O_NONBLOCK).open(base.join(p)).ok()?;
    if !file.metadata().ok()?.is_file() {
        return None;
    }
    let mut text = String::new();
    file.take(max).read_to_string(&mut text).ok()?;
    Some(text)
}

fn load(base: &Path, p: &str, (mtime, len): (SystemTime, u64)) -> Entry {
    let mut e = Entry { mtime, len, text: false, syms: vec![], links: vec![] };
    let Some(text) = read_inside(base, p, MAX_BYTES) else { return e };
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
        if stale.is_empty() {
            return;
        }
        // Workers pull one file at a time so a few big files cannot leave the other threads idle.
        let next = AtomicUsize::new(0);
        let fresh: Vec<(String, Entry)> = std::thread::scope(|s| {
            let hs: Vec<_> = (0..4)
                .map(|_| {
                    s.spawn(|| {
                        let mut v = Vec::new();
                        while let Some((p, k)) = stale.get(next.fetch_add(1, Relaxed)) {
                            v.push((p.clone(), load(base, p, *k)));
                        }
                        v
                    })
                })
                .collect();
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
            let t = text.entry(p).or_insert_with(|| read_inside(base, p, MAX_BYTES).unwrap_or_default().trim_start_matches('\u{feff}').to_string());
            let signature = t.lines().nth(s.line as usize - 1).map(str::trim).filter(|l| l.contains(&*s.name)).map_or(String::new(), |l| l.chars().take(160).collect());
            Symbol { name: s.name.to_string(), kind: s.kind, path: p.to_string(), line: s.line as usize, signature }
        })
        .collect()
}

/// Every indexed file path under `root`, sorted; may scan, so call off the UI thread.
#[cfg(test)]
pub fn files(root: &str) -> Vec<String> {
    with_index(root, |ix, _| ix.files.keys().cloned().collect())
}

pub fn every_file(root: &str) -> Vec<String> {
    let base = Path::new(root);
    let mut found = tracked(base, |_| true);
    found.sort_unstable();
    found.dedup();
    found.into_iter().filter(|path| fs::symlink_metadata(base.join(path)).is_ok_and(|meta| !meta.is_dir())).take(MAX_FILES).collect()
}

fn norm(path: &str) -> Result<String, String> {
    let mut parts: Vec<String> = Vec::new();
    for c in Path::new(path).components() {
        match c {
            Component::Normal(s) => parts.push(s.to_string_lossy().into_owned()),
            Component::ParentDir if parts.pop().is_some() => {}
            Component::CurDir => {}
            _ => return Err(format!("{path}: must be a relative path inside the project")),
        }
    }
    Ok(parts.join("/"))
}

pub fn outline(root: &str, path: &str) -> Result<Vec<Symbol>, String> {
    let rel = norm(path)?;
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
        let mut best = BinaryHeap::new();
        let mut n = String::new();
        for (p, e) in &ix.files {
            for (i, s) in e.syms.iter().enumerate() {
                if s.name.is_ascii() {
                    n.clear();
                    n.push_str(&s.name);
                    n.make_ascii_lowercase();
                } else {
                    n = s.name.to_lowercase();
                }
                let rank = if n == q { 0 } else if n.starts_with(&q) { 1 } else if n.contains(&q) { 2 } else if subseq(&n, &q) { 3 } else { continue };
                let key = (rank, matches!(s.kind, "key" | "heading"), s.name.len(), p.len(), p.as_str(), s.line, i);
                if best.len() < limit {
                    best.push(key);
                } else if key < *best.peek().unwrap() {
                    *best.peek_mut().unwrap() = key;
                }
            }
        }
        make(base, best.into_sorted_vec().into_iter().map(|(.., p, _, i)| (p, &ix.files[p].syms[i])).collect())
    })
}

fn has_word(line: &str, w: &str) -> bool {
    line.match_indices(w).any(|(i, _)| !line[..i].chars().next_back().is_some_and(is_id) && !line[i + w.len()..].chars().next().is_some_and(is_id))
}

const OVER_CAP: usize = 100;

fn scan(base: &Path, c: &[(&String, &Entry)], name: &str, limit: usize, full: &AtomicBool) -> (Vec<Hit>, usize, bool) {
    let (mut out, mut over) = (Vec::new(), 0);
    for (p, e) in c {
        if full.load(Relaxed) {
            return (out, over, true);
        }
        let Some(text) = read_inside(base, p, MAX_BYTES) else { continue };
        if !text.contains(name) {
            continue;
        }
        for (i, line) in text.lines().enumerate() {
            if has_word(line, name) && !e.syms.iter().any(|s| s.line as usize == i + 1 && &*s.name == name && s.kind != "impl") {
                if out.len() < limit {
                    out.push(Hit { path: p.to_string(), line: i + 1, text: line.trim().chars().take(160).collect() });
                } else if over < OVER_CAP {
                    over += 1;
                } else {
                    full.store(true, Relaxed);
                    return (out, over, true);
                }
            }
        }
    }
    (out, over, false)
}

/// At most `limit` hits, how many more were found, whether the per-call byte cap left files unread,
/// and whether overflow counting stopped at `OVER_CAP`.
pub fn refs_truncated(root: &str, name: &str, limit: usize) -> (Vec<Hit>, usize, bool, bool) {
    if name.is_empty() || limit == 0 {
        return (vec![], 0, false, false);
    }
    with_index(root, |ix, base| {
        let (mut left, mut cut) = (SCAN_BYTES, false);
        let cands: Vec<(&String, &Entry)> = ix.files.iter().filter(|(_, e)| e.text && e.len > 0).take_while(|(_, e)| if e.len > left { cut = true; false } else { left -= e.len; true }).collect();
        let chunk = cands.len().div_ceil(4).max(1);
        let full = AtomicBool::new(false);
        let full_ref = &full;
        let found: Vec<(Vec<Hit>, usize, bool)> = std::thread::scope(|s| {
            let hs: Vec<_> = cands.chunks(chunk).map(|c| s.spawn(move || scan(base, c, name, limit, full_ref))).collect();
            hs.into_iter().map(|h| h.join().unwrap_or_default()).collect()
        });
        let total: usize = found.iter().map(|(hits, over, _)| hits.len() + over).sum();
        let more = found.iter().any(|(_, _, capped)| *capped);
        let out: Vec<Hit> = found.into_iter().flat_map(|f| f.0).take(limit).collect();
        let left_out = total - out.len();
        (out, if more { left_out.min(OVER_CAP) } else { left_out }, cut, more)
    })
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
    matches!(p.rsplit_once('.').map(|x| x.1), Some("md" | "txt" | "rst" | "markdown" | "mdx" | "adoc" | "json" | "yml" | "yaml" | "toml" | "html" | "xml"))
}

// Tests and hidden (often vendored) trees rank below source unless the task asks for them.
fn is_aside(p: &str) -> bool {
    let name = p.rsplit('/').next().unwrap_or(p);
    p.split('/').any(|c| matches!(c, "test" | "tests" | "__tests__" | "spec" | "testdata") || (c.starts_with('.') && c.len() > 1))
        || name.starts_with("test_")
        || [".test.", ".spec.", "_test.", "_spec.", ".browser.test"].iter().any(|s| name.contains(s))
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
    let wants_aside = tw.iter().any(|w| w.starts_with("test") || w == "spec");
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
        type FileMatch<'a> = (&'a String, &'a Entry, HashSet<String>, HashMap<String, (u32, u32)>);
        let rows: Vec<FileMatch<'_>> = ix
            .files
            .iter()
            .map(|(p, e)| {
                let mut sc: HashMap<String, (u32, u32)> = HashMap::new();
                for s in &e.syms {
                    if hit(&s.name) {
                        for w in words(&s.name).into_iter().filter(|w| tw.contains(w)) {
                            sc.entry(w).or_default().0 += 1;
                        }
                    }
                    if let Some(d) = s.doc.as_deref().filter(|d| hit(d)) {
                        for w in words(d).into_iter().filter(|w| tw.contains(w)) {
                            sc.entry(w).or_default().1 += 1;
                        }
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
                        // Doc-comment words weigh between the path (2) and symbol names (1 each).
                        let tf = if pw.contains(w) { 2.0 } else { 0.0 } + sc.get(w).map_or(0.0, |&(n, d)| n.min(3) as f32 + 1.5 * d.min(2) as f32);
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
                } else {
                    if is_doc(p) {
                        s *= 0.5;
                    }
                    if !wants_aside && is_aside(p) {
                        s *= 0.5;
                    }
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
                    .filter(|y| hit(&y.name) || y.doc.as_deref().is_some_and(hit))
                    .filter_map(|y| {
                        let w = words(&y.name);
                        let k = w.iter().filter(|x| tw.contains(x)).count();
                        let dk = y.doc.as_deref().filter(|d| hit(d)).map_or(0, |d| words(d).iter().filter(|x| tw.contains(x)).count().min(2));
                        (k + dk > 0).then(|| (w.iter().any(|x| x == "test"), (k as f32 + 0.5 * dk as f32) / w.len().max(1) as f32, w.len(), y))
                    })
                    .collect();
                m.sort_by(|a, b| a.0.cmp(&b.0).then(b.1.total_cmp(&a.1)).then(a.2.cmp(&b.2)).then(a.3.line.cmp(&b.3.line)));
                (p.clone(), s, make(base, m.into_iter().take(5).map(|m| (p.as_str(), m.3)).collect()))
            })
            .collect()
    })
}

pub struct Helper {
    pub kind: &'static str,
    pub name: String,
    pub path: String,
    pub line: usize,
    pub files: usize,
    pub doc: String,
}

/// Up to 5 non-test functions in `found` (from `relevant`) whose name or doc shares a word with `task` and that at least
/// 3 other files mention, best first. The count is by name, so a common name inflates it: a hint, not a fact.
pub fn helpers(root: &str, task: &str, found: &[(String, f32, Vec<Symbol>)]) -> Vec<Helper> {
    let mut tw = words(task);
    tw.sort();
    tw.dedup();
    with_index(root, |ix, base| {
        let mut cands: Vec<(usize, Helper)> = Vec::new();
        for s in found.iter().flat_map(|f| &f.2).filter(|s| matches!(s.kind, "fn" | "method") && s.name.len() >= 4 && !s.name.to_lowercase().contains("test") && !is_aside(&s.path)) {
            if cands.iter().any(|(_, c)| c.name == s.name) {
                continue;
            }
            let Some(y) = ix.files.get(&s.path).and_then(|e| e.syms.iter().find(|y| y.line as usize == s.line && &*y.name == s.name.as_str())) else { continue };
            let doc = y.doc.as_deref().unwrap_or("");
            let k = words(&s.name).into_iter().chain(words(doc)).filter(|w| tw.contains(w)).collect::<HashSet<_>>().len();
            if k > 0 {
                cands.push((k, Helper { kind: s.kind, name: s.name.clone(), path: s.path.clone(), line: s.line, files: 0, doc: doc.to_string() }));
            }
        }
        cands.sort_by_key(|c| std::cmp::Reverse(c.0));
        cands.truncate(5);
        if cands.is_empty() {
            return vec![];
        }
        let mut left = SCAN_BYTES;
        for (p, e) in ix.files.iter().filter(|(_, e)| e.text && e.len > 0) {
            if e.len > left {
                continue;
            }
            left -= e.len;
            let Some(text) = read_inside(base, p, MAX_BYTES) else { continue };
            for (_, c) in cands.iter_mut() {
                if c.path != *p && text.contains(&c.name) && text.lines().any(|l| has_word(l, &c.name)) {
                    c.files += 1;
                }
            }
        }
        cands.retain(|(_, c)| c.files >= 3);
        let score = |c: &(usize, Helper)| c.0 as f32 * (c.1.files as f32).ln();
        cands.sort_by(|a, b| score(b).total_cmp(&score(a)));
        cands.into_iter().map(|c| c.1).collect()
    })
}

const BODY_LINES: usize = 200;
const MIN_BODY: usize = 30;
const MIN_DUPE: usize = 40;

/// A function and the sorted hashes of its body's identifiers, so two bodies compare by one merge.
struct Func<'a> {
    name: &'a str,
    doc: &'a str,
    kind: &'static str,
    path: &'a str,
    line: usize,
    end: usize,
    sig: String,
    toks: Vec<u64>,
}

pub struct Match {
    pub sym: Symbol,
    pub score: f32,
    pub why: Vec<String>,
}

pub struct Dupe {
    pub a: Symbol,
    pub b: Symbol,
    pub score: f32,
    pub tokens: usize,
}

fn sym_of(f: &Func) -> Symbol {
    Symbol { name: f.name.into(), kind: f.kind, path: f.path.into(), line: f.line, signature: f.sig.clone() }
}

// Identifiers of 3+ characters outside comment lines and double-quoted strings; `dict` keeps their text for `why`.
fn toks<'a>(lines: impl Iterator<Item = &'a str>, dict: &mut HashMap<u64, String>) -> Vec<u64> {
    let mut v = Vec::new();
    for l in lines.map(str::trim_start).filter(|l| !["//", "#", "* ", "*/", "/*", "--"].iter().any(|p| l.starts_with(p))) {
        for code in l.split('"').step_by(2) {
            for w in code.split(|c| !is_id(c)).filter(|w| w.len() >= 3 && !w.starts_with(|c: char| c.is_ascii_digit())) {
                let mut h = DefaultHasher::new();
                w.hash(&mut h);
                let h = h.finish();
                dict.entry(h).or_insert_with(|| w.to_string());
                v.push(h);
            }
        }
    }
    v.sort_unstable();
    v
}

// Calls `f` on each hash two sorted lists share, repeats counted: the multiset intersection.
fn common(a: &[u64], b: &[u64], mut f: impl FnMut(u64)) {
    let (mut i, mut j) = (0, 0);
    while i < a.len() && j < b.len() {
        match a[i].cmp(&b[j]) {
            std::cmp::Ordering::Less => i += 1,
            std::cmp::Ordering::Greater => j += 1,
            std::cmp::Ordering::Equal => {
                f(a[i]);
                i += 1;
                j += 1;
            }
        }
    }
}

fn jaccard(a: &[u64], b: &[u64]) -> f32 {
    let mut n = 0;
    common(a, b, |_| n += 1);
    n as f32 / (a.len() + b.len() - n).max(1) as f32
}

// Functions of one file. A body runs to the next symbol at the same or lower indent (at most BODY_LINES);
// a trailing `#[cfg(test)] mod` is left out.
fn file_funcs<'a>(base: &Path, path: &'a str, e: &'a Entry, dict: &mut HashMap<u64, String>) -> Vec<Func<'a>> {
    if !e.text || !e.syms.iter().any(|s| matches!(s.kind, "fn" | "method")) {
        return vec![];
    }
    let Some(text) = read_inside(base, path, MAX_BYTES) else { return vec![] };
    let lines: Vec<&str> = text.trim_start_matches('\u{feff}').lines().collect();
    let tests = lines.windows(2).position(|w| w[0].trim() == "#[cfg(test)]" && w[1].trim_start().starts_with("mod ")).map_or(usize::MAX, |i| i + 1);
    let mut out = Vec::new();
    for (i, s) in e.syms.iter().enumerate().filter(|(_, s)| matches!(s.kind, "fn" | "method")) {
        let l = s.line as usize;
        // The file may have moved on since it was indexed; a line that no longer holds the name is skipped.
        let Some(head) = lines.get(l - 1).filter(|h| h.contains(&*s.name)) else { continue };
        if l > tests {
            continue;
        }
        let ind = indent_of(head);
        let next = e.syms[i + 1..].iter().find(|n| lines.get(n.line as usize - 1).is_some_and(|h| indent_of(h) <= ind));
        let end = next.map_or(lines.len(), |n| n.line as usize - 1).clamp(l, l - 1 + BODY_LINES);
        out.push(Func { name: &s.name, doc: s.doc.as_deref().unwrap_or(""), kind: s.kind, path, line: l, end, sig: head.trim().chars().take(160).collect(), toks: toks(lines[l - 1..end].iter().copied(), dict) });
    }
    out
}

// Every non-test function in the index.
// shortcut: tokens are rebuilt on each call (one read of the source), so a call costs like `refs`; cache them per file if that gets slow.
fn bodies<'a>(ix: &'a Index, base: &Path, dict: &mut HashMap<u64, String>) -> Vec<Func<'a>> {
    let (mut left, mut out) = (SCAN_BYTES, Vec::new());
    for (p, e) in ix.files.iter().filter(|(p, e)| e.text && !is_aside(p)) {
        if e.len <= left {
            left -= e.len;
            out.extend(file_funcs(base, p, e, dict));
        }
    }
    out
}

fn intent_words(f: &Func) -> Vec<String> {
    words(&format!("{} {} {}", f.name, f.doc, f.sig))
}

/// Functions that resemble `text` (a body, a signature or a description) or the function defined at `at`, best first.
/// Intent is Jaccard over the words of name, doc line and signature. Body is Jaccard over identifier tokens, used when both sides have 30+.
/// Tests and the query's own location are left out. `why` lists up to 5 shared words.
pub fn similar(root: &str, text: &str, at: Option<(&str, usize)>, limit: usize) -> Result<Vec<Match>, String> {
    let at = at.map(|(p, l)| norm(p).map(|p| (p, l))).transpose()?;
    if at.is_none() && text.trim().is_empty() {
        return Err("pass text or at".into());
    }
    with_index(root, |ix, base| -> Result<Vec<Match>, String> {
        let mut dict = HashMap::new();
        let (qt, qw, skip) = match &at {
            Some((p, l)) => {
                let (k, e) = ix.files.get_key_value(p).ok_or_else(|| format!("{p}: not an indexed file"))?;
                let f = file_funcs(base, k, e, &mut dict).into_iter().find(|f| f.line == *l).ok_or_else(|| format!("{p}:{l}: no function is defined on that line"))?;
                let w = intent_words(&f);
                (f.toks, w, Some((p.as_str(), *l)))
            }
            None => (if text.contains(['(', '{', ';', '=']) { toks(text.lines(), &mut dict) } else { vec![] }, words(text), None),
        };
        let qw: HashSet<String> = qw.into_iter().collect();
        let mut scored: Vec<(f32, Func)> = bodies(ix, base, &mut dict)
            .into_iter()
            .filter(|f| skip != Some((f.path, f.line)))
            .map(|f| {
                let fw: HashSet<String> = intent_words(&f).into_iter().collect();
                let n = qw.intersection(&fw).count();
                let intent = n as f32 / (qw.len() + fw.len() - n).max(1) as f32;
                let body = if qt.len() >= MIN_BODY && f.toks.len() >= MIN_BODY { jaccard(&qt, &f.toks) } else { 0.0 };
                (intent.max(body), f)
            })
            .filter(|s| s.0 >= 0.1)
            .collect();
        scored.sort_by(|a, b| b.0.total_cmp(&a.0).then_with(|| (a.1.path, a.1.line).cmp(&(b.1.path, b.1.line))));
        scored.truncate(limit);
        Ok(scored
            .into_iter()
            .map(|(score, f)| {
                let mut why = Vec::new();
                common(&qt, &f.toks, |h| why.push(dict[&h].clone()));
                why.extend(intent_words(&f).into_iter().filter(|w| qw.contains(w)));
                why.sort();
                why.dedup();
                why.sort_by_key(|w| std::cmp::Reverse(w.len()));
                why.truncate(5);
                Match { sym: sym_of(&f), score, why }
            })
            .collect())
    })
}

/// Pairs of non-test functions with 40+ tokens whose bodies score `min` or more, by size x score, at most 50.
/// shortcut: all pairs with a size prune over the 5000 largest functions; index the tokens if that is too slow or too small.
pub fn dupes(root: &str, min: f32) -> Vec<Dupe> {
    with_index(root, |ix, base| {
        let mut funcs: Vec<Func> = bodies(ix, base, &mut HashMap::new()).into_iter().filter(|f| f.toks.len() >= MIN_DUPE).collect();
        funcs.sort_by_key(|f| f.toks.len());
        funcs.drain(..funcs.len().saturating_sub(5000));
        let mut out: Vec<(f32, Dupe)> = Vec::new();
        for (i, a) in funcs.iter().enumerate() {
            for b in &funcs[i + 1..] {
                // Jaccard cannot beat the length ratio, and `b` only grows.
                if (a.toks.len() as f32) < min * b.toks.len() as f32 {
                    break;
                }
                if a.path == b.path && a.line <= b.end && b.line <= a.end {
                    continue;
                }
                let score = jaccard(&a.toks, &b.toks);
                if score >= min {
                    out.push((a.toks.len() as f32 * score, Dupe { a: sym_of(a), b: sym_of(b), score, tokens: a.toks.len() }));
                }
            }
        }
        out.sort_by(|a, b| b.0.total_cmp(&a.0));
        out.into_iter().take(50).map(|d| d.1).collect()
    })
}

/// For each new function `(path, line)` with 40+ tokens: its closest body outside the `skip` paths, when it scores `min` or more.
/// The index of the function in `new` comes first.
pub fn clones_of(root: &str, new: &[(String, usize)], min: f32, skip: &[String]) -> Vec<(usize, Match)> {
    with_index(root, |ix, base| {
        let mut dict = HashMap::new();
        let mut qs = Vec::new();
        for (i, (p, l)) in new.iter().enumerate().filter(|(_, (p, _))| !is_aside(p)) {
            let Some((k, e)) = ix.files.get_key_value(p) else { continue };
            qs.extend(file_funcs(base, k, e, &mut dict).into_iter().filter(|f| f.line == *l && f.toks.len() >= MIN_DUPE).map(|f| (i, f)));
        }
        if qs.is_empty() {
            return vec![];
        }
        let all = bodies(ix, base, &mut dict);
        qs.into_iter()
            .filter_map(|(i, q)| {
                let (score, g) = all.iter().filter(|g| !skip.iter().any(|p| p.as_str() == g.path)).map(|g| (jaccard(&q.toks, &g.toks), g)).max_by(|a, b| a.0.total_cmp(&b.0))?;
                (score >= min).then(|| (i, Match { sym: sym_of(g), score, why: vec![] }))
            })
            .collect()
    })
}

/// Symbols `new` (the text of `path`) defines that `old` does not, by name. Docs and data files give none.
pub fn added(path: &str, old: &str, new: &str) -> Vec<Symbol> {
    let name = path.rsplit('/').next().unwrap_or(path).to_lowercase();
    let ext = name.rsplit_once('.').map_or("", |x| x.1);
    let (old, new) = (old.trim_start_matches('\u{feff}'), new.trim_start_matches('\u{feff}'));
    let had: HashSet<Box<str>> = extract(ext, old).into_iter().map(|s| s.name).collect();
    let lines: Vec<&str> = new.lines().collect();
    extract(ext, new)
        .into_iter()
        .filter(|s| !matches!(s.kind, "key" | "heading") && !had.contains(&s.name))
        .map(|s| Symbol { name: s.name.to_string(), kind: s.kind, path: path.into(), line: s.line as usize, signature: lines.get(s.line as usize - 1).map_or(String::new(), |l| l.trim().chars().take(160).collect()) })
        .collect()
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
    fn c_typedefs_unions_and_function_pointers() {
        let t = Tmp::new(&[("t.h", "typedef struct {\n    int a;\n} Header;\ntypedef union {\n  int i;\n} U;\ntypedef enum { A, B } Kind;\nunion Raw {\n};\ntypedef int parson_bool_t;\ntypedef struct json_object_t JSON_Object;\ntypedef void (*JSON_Free_Function)(void *);\ntypedef int (*JSON_Num)(double);\ntypedef struct Named {\n} Named;\n")]);
        let want = ["type Header@1", "type U@4", "type Kind@7", "union Raw@8", "type parson_bool_t@10", "type JSON_Object@11", "type JSON_Free_Function@12", "type JSON_Num@13", "struct Named@14"];
        assert_eq!(outl(&t, "t.h"), want);
    }

    #[test]
    fn keywords_used_as_variable_names_and_rust_statics() {
        let t = Tmp::new(&[
            ("a.rs", "pub static REG: u8 = 0;\nstatic mut COUNT: u32 = 0;\npub(crate) static LOCK: u8 = 1;\nfn f() {\n    static INNER: u8 = 1;\n    let sub = dir.join(\"x\");\n}\n"),
            ("b.py", "proc = subprocess.Popen(cmd)\nsub = os.path.join(a, b)\n"),
            ("c.js", "const sub = () => {};\n"),
        ]);
        assert_eq!(outl(&t, "a.rs"), ["const REG@1", "const COUNT@2", "const LOCK@3", "fn f@4"]);
        assert!(outl(&t, "b.py").is_empty());
        assert_eq!(outl(&t, "c.js"), ["fn sub@1"]);
    }

    #[test]
    fn module_level_constants_and_keyword_named_methods() {
        let t = Tmp::new(&[
            ("a.py", "FG = 1\nCF: int = 2\nlower = 3\nTOKEN == 1\n    INNER = 1\nMAX_RETRIES = 3\n"),
            ("a.go", "package p\nconst Single = 1\nconst Typed int = 2\nconst (\n\tA = iota\n\tB\n\tC Kind = 5\n)\nvar (\n\tErrX = errors.New(\"x\")\n\tcfg = Config{\n\t\tName: \"a\",\n\t}\n)\nfunc F() {\n}\n"),
            ("a.rs", "impl Store {\n    pub fn open(p: &str) {}\n    fn default() {}\n    pub const fn k() {}\n}\n"),
        ]);
        assert_eq!(outl(&t, "a.py"), ["const FG@1", "const CF@2", "const MAX_RETRIES@6"]);
        assert_eq!(outl(&t, "a.go"), ["const Single@2", "const Typed@3", "const A@5", "const B@6", "const C@7", "const ErrX@10", "const cfg@11", "fn F@15"]);
        assert_eq!(outl(&t, "a.rs"), ["impl Store@1", "fn open@2", "fn default@3", "fn k@4"]);
    }

    #[test]
    fn doc_comment_first_lines_are_captured() {
        let d = |ext: &str, text: &str| extract(ext, text).iter().map(|s| s.doc.as_deref().unwrap_or("-").to_string()).collect::<Vec<_>>();
        assert_eq!(d("rs", "/// First line.\n/// second\n#[derive(Debug)]\nstruct A;\n\nfn b() {}\n"), ["First line.", "-"]);
        assert_eq!(d("js", "/**\n * Opens the thing.\n */\nfunction a() {}\n"), ["Opens the thing."]);
        assert_eq!(d("go", "// Run does X.\nfunc Run() {}\n"), ["Run does X."]);
        assert_eq!(d("py", "def f():\n    \"\"\"Docstring first.\n\n    more\n    \"\"\"\n# Above note\ndef g(): pass\n\ndef h(): pass\n"), ["Docstring first.", "Above note", "-"]);
        assert_eq!(d("md", "# Title\n"), ["-"]);
        assert_eq!(extract("rs", &format!("/// {}\nfn a() {{}}\n", "x".repeat(300)))[0].doc.as_ref().unwrap().len(), 120);
    }

    #[test]
    fn relevant_uses_doc_comment_words() {
        let mut files = vec![("src/zeta.rs".to_string(), "/// Retries failed uploads with exponential backoff.\nfn go() {}\n".to_string()), ("src/net.rs".to_string(), "fn upload_file() {}\n".to_string())];
        files.extend((0..8).map(|i| (format!("src/m{i}.rs"), format!("fn item_{i}() {{}}\n"))));
        let t = Tmp::new(&files.iter().map(|f| (f.0.as_str(), f.1.as_str())).collect::<Vec<_>>());
        let got = relevant(t.root(), "exponential backoff for retries", 3);
        assert!(got.iter().take(3).any(|f| f.0 == "src/zeta.rs"), "{got:?}");
        assert_eq!(got[0].2[0].name, "go", "the symbol whose doc matched is listed");
    }

    #[test]
    #[cfg(unix)]
    fn a_hung_command_is_killed_after_the_wait() {
        let t = Instant::now();
        let mut hang = Command::new("sleep");
        hang.arg("30");
        assert!(capped(hang, Duration::from_millis(100)).is_none() && t.elapsed() < Duration::from_secs(5));
        let mut ok = Command::new("echo");
        ok.arg("hi");
        assert_eq!(capped(ok, GIT_WAIT).as_deref(), Some(&b"hi\n"[..]));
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

    fn full_sort_symbols(root: &str, query: &str, limit: usize) -> Vec<Symbol> {
        let q = query.to_lowercase();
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

    #[test]
    fn bounded_symbol_search_matches_full_sort_for_every_limit() {
        let t = Tmp::new(&[
            ("a.rs", "fn reparse() {}\nfn Parse() {}\nfn parse() {}\nfn Pa_rse() {}\n"),
            ("z.rs", "fn parse() {}\nfn parser() {}\n"),
            ("a.yml", "parse: true\n"),
            ("readme.md", "# Écrire\n"),
        ]);
        for q in ["PARSE", "écrire", "missing"] {
            let expected = full_sort_symbols(t.root(), q, usize::MAX);
            for limit in 0..=expected.len() + 1 {
                let got = symbols(t.root(), q, limit);
                assert_eq!(got.len(), limit.min(expected.len()));
                for (a, b) in got.iter().zip(&expected) {
                    assert_eq!((&a.path, a.line, &a.name, a.kind, &a.signature), (&b.path, b.line, &b.name, b.kind, &b.signature));
                }
            }
        }
    }

    #[test]
    #[ignore]
    fn time_bounded_symbol_search() {
        let t = Tmp::new(&[]);
        for file in 0..32 {
            let code: String = (0..128).map(|i| format!("fn parse_{file}_{i}() {{}}\n")).collect();
            t.put(&format!("src/module_{file}.rs"), &code);
        }
        assert_eq!(symbols(t.root(), "parse", 10).len(), 10);
        for (name, search) in [("full sort", full_sort_symbols as fn(&str, &str, usize) -> Vec<Symbol>), ("bounded", symbols)] {
            let start = Instant::now();
            for _ in 0..20 {
                assert_eq!(std::hint::black_box(search(t.root(), "parse", 10)).len(), 10);
            }
            eprintln!("{name}, 20 warm queries over 4096 symbols: {:?}", start.elapsed());
        }
    }

    #[test]
    fn refs_match_whole_words_and_skip_definitions() {
        let t = Tmp::new(&[("a.rs", "fn foo() {}\nfoo_bar(); xfoo();\nfoo();\nimpl T for foo {}\n"), ("notes.txt", "call foo here\n"), ("node_modules/x.txt", "foo\n"), ("b.bin", "foo\0")]);
        let mut hits: Vec<_> = refs_truncated(t.root(), "foo", 10).0.iter().map(|h| format!("{}:{}:{}", h.path, h.line, h.text)).collect();
        hits.sort();
        assert_eq!(hits, ["a.rs:3:foo();", "a.rs:4:impl T for foo {}", "notes.txt:1:call foo here"]);
        assert_eq!(refs_truncated(t.root(), "foo", 1).0.len(), 1);
        assert_eq!((refs_truncated(t.root(), "foo", 1).1, refs_truncated(t.root(), "foo", 5).2, refs_truncated(t.root(), "foo", 1).3), (2, false, false));
        let many = Tmp::new(&[("many.rs", &"foo();\n".repeat(150))]);
        let (hits, left_out, cut, more) = refs_truncated(many.root(), "foo", 5);
        assert_eq!((hits.len(), left_out, cut, more), (5, OVER_CAP, false, true));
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
        assert!(symbols("/no/such/root", "x", 5).is_empty() && refs_truncated(v.root(), "x", 5).0.is_empty());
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
        assert!(refs_truncated(t.root(), "TOKEN", 5).0.is_empty() && symbols(t.root(), "leaked", 5).is_empty());
        touch(t.root(), &["link.rs".into(), "ld/in.rs".into()]);
        assert!(outline(t.root(), "ld/in.rs").is_err() && symbols(t.root(), "leaked", 5).is_empty());
        assert_eq!(outline(t.root(), "a.rs").unwrap().len(), 1);
    }

    #[test]
    #[cfg(unix)]
    fn a_link_swapped_in_after_indexing_reads_nothing() {
        use std::os::unix::fs::symlink;
        let out = Tmp::new(&[("a.rs", "fn one() {} // TOKEN\n"), ("d/b.rs", "fn two() {} // TOKEN\nfn leaked_symbol() {}\n")]);
        let t = Tmp::new(&[("a.rs", "fn one() {}\n"), ("d/b.rs", "fn two() {}\n")]);
        assert_eq!(symbols(t.root(), "two", 5).len(), 1);
        fs::remove_file(t.0.join("a.rs")).unwrap();
        fs::remove_dir_all(t.0.join("d")).unwrap();
        symlink(out.0.join("a.rs"), t.0.join("a.rs")).unwrap();
        symlink(out.0.join("d"), t.0.join("d")).unwrap();
        assert!(refs_truncated(t.root(), "TOKEN", 5).0.is_empty());
        for path in ["a.rs", "d/b.rs"] {
            assert!(outline(t.root(), path).unwrap().iter().all(|s| !s.signature.contains("TOKEN")), "{path}");
        }
        let tracked = Tmp::new(&[("d/b.rs", "fn two() {}\n")]);
        for args in [&["init", "-q"][..], &["add", "."]] {
            assert!(Command::new("git").arg("-C").arg(&tracked.0).args(args).status().unwrap().success());
        }
        fs::remove_dir_all(tracked.0.join("d")).unwrap();
        symlink(out.0.join("d"), tracked.0.join("d")).unwrap();
        assert!(symbols(tracked.root(), "leaked", 5).is_empty());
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
    fn relevant_ranks_source_above_tests_and_hidden_trees() {
        let t = Tmp::new(&[
            ("src/clip.rs", "fn copy_table() {}\nfn keep_footer() {}\n"),
            ("tests/clip_test.rs", "fn copy_table() {}\nfn keep_footer() {}\n"),
            (".repos/up/clip.rs", "fn copy_table() {}\nfn keep_footer() {}\n"),
        ]);
        let top = |task: &str| relevant(t.root(), task, 3).iter().map(|f| f.0.clone()).collect::<Vec<_>>();
        assert_eq!(top("copy table keeps footer")[0], "src/clip.rs");
        assert_eq!(top("fix the copy table footer test")[0], "tests/clip_test.rs");
        assert!(is_aside("apps/web/a.browser.test.tsx") && is_aside("pkg/x_test.go") && !is_aside("src/contest.rs"));
    }

    #[test]
    fn reuse_eval_finds_the_existing_helper() {
        // (helper, its file, its doc line, a renamed clone nobody calls, a task that needs the helper without naming it)
        const CASES: [(&str, &str, &str, &str, &str); 12] = [
            ("run_with_timeout", "proc_timeout", "Run a command and kill it when the time limit passes.", "kill_child", "Kill a stuck command after a time limit and report what it printed"),
            ("clip", "text_clip", "Truncate a string to a byte budget without splitting a character.", "shorten_title", "Shorten the title to a byte budget so a character is never cut in half"),
            ("split_words", "word_split", "Break an identifier into lowercase words on camel case and underscores.", "lowercase_parts", "Turn a camel case name into lowercase pieces for matching"),
            ("atomic_write", "atomic_write", "Write a file through a temporary sibling and rename it into place.", "save_settings", "Save the settings file safely through a temporary copy that is renamed afterwards"),
            ("backoff_delay", "retry_backoff", "Delay in milliseconds before retry attempt n, doubling each round up to a cap.", "retry_later", "Wait longer before every retry attempt, doubling the pause up to a ceiling"),
            ("parse_version", "version_parse", "Read a dotted release number into major, minor and patch parts.", "release_notes", "Split the release number into major and minor and patch pieces"),
            ("path_inside", "path_inside", "True when a path stays within a root directory once dots are resolved.", "root_of", "Reject a path that escapes the project root directory using parent dots"),
            ("human_bytes", "byte_format", "Format a size in bytes as KB, MB or GB for display.", "status_label", "Display a size in bytes as a short label for the status bar"),
            ("sort_dedup", "list_dedup", "Sort a list and drop repeated entries in place.", "sort_keys", "Remove repeated entries from the list after sorting it"),
            ("now_ms", "clock_ms", "Milliseconds since the unix epoch, read from the system clock.", "stamp_record", "Stamp every record with the milliseconds since epoch from the system clock"),
            ("escape_shell", "shell_quote", "Quote a word so a POSIX shell reads it as one argument.", "wrap_text", "Wrap user text in quotes so the shell treats it as a single argument"),
            ("read_json_lines", "json_lines", "Read a JSON lines log, skipping blank and corrupt lines.", "load_transcript", "Load the json transcript from disk, skipping blank or corrupt lines"),
        ];
        let mut files: Vec<(String, String)> = Vec::new();
        for (i, (name, file, doc, decoy, _)) in CASES.iter().enumerate() {
            files.push((format!("src/util/{file}.rs"), format!("/// {doc}\npub fn {name}(x: &str) -> usize {{ x.len() }}\n")));
            files.push((format!("src/legacy/old{i}.rs"), format!("fn {decoy}(x: &str) -> usize {{ x.len() }}\n")));
            for k in 0..4 {
                files.push((format!("src/app/c{i}_{k}.rs"), format!("fn go_{i}_{k}() {{ {name}(\"x\"); }}\n")));
            }
        }
        let t = Tmp::new(&files.iter().map(|f| (f.0.as_str(), f.1.as_str())).collect::<Vec<_>>());
        let (mut top5, mut hinted, mut mrr) = (0, 0, 0.0);
        for (name, file, _, decoy, task) in CASES {
            let found = relevant(t.root(), task, 8);
            let rank = found.iter().position(|f| f.0 == format!("src/util/{file}.rs"));
            top5 += rank.is_some_and(|r| r < 5) as usize;
            mrr += rank.map_or(0.0, |r| 1.0 / (r + 1) as f64);
            let hint = helpers(t.root(), task, &found);
            hinted += hint.iter().any(|h| h.name == name) as usize;
            assert!(hint.len() <= 5 && hint.iter().all(|h| h.files >= 3 && h.name != decoy), "{task}: only a helper other files use is a hint, never a clone nobody calls");
        }
        let (n, mrr) = (CASES.len(), mrr / CASES.len() as f64);
        println!("reuse eval: recall@5 {top5}/{n}, MRR {mrr:.2}, helper hint {hinted}/{n}");
        assert!(top5 >= 11 && hinted >= 10 && mrr >= 0.7, "recall@5 {top5}/{n}, MRR {mrr:.2}, helper hint {hinted}/{n}");
    }

    #[test]
    fn helper_hints_need_fan_in_and_skip_tests() {
        let t = Tmp::new(&[
            ("src/a.rs", "/// Clip a label to a width.\npub fn clip_label() {}\n/// Clip a title to a width.\npub fn clip_title() {}\npub fn clip_test_case() {}\n"),
            ("src/b.rs", "fn one() { clip_label(); clip_test_case(); }\n"),
            ("src/c.rs", "fn two() { clip_label(); clip_test_case(); }\n"),
            ("src/d.rs", "fn three() { clip_label(); clip_title(); clip_test_case(); }\n"),
        ]);
        let found = relevant(t.root(), "clip a label to a width", 8);
        let got: Vec<_> = helpers(t.root(), "clip a label to a width", &found).iter().map(|h| (h.name.clone(), h.files, h.doc.clone())).collect();
        assert_eq!(got, [("clip_label".to_string(), 3, "Clip a label to a width.".to_string())], "clip_title has one user and clip_test_case is a test");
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

    const CAPPED: &str = "fn capped(mut cmd: Command, wait: Duration) -> Option<Vec<u8>> {\n    let mut child = cmd.stdin(Stdio::null()).stdout(Stdio::piped()).spawn().ok()?;\n    let mut out = child.stdout.take()?;\n    let reader = std::thread::spawn(move || {\n        let mut buf = Vec::new();\n        let _ = out.read_to_end(&mut buf);\n        buf\n    });\n    let end = Instant::now() + wait;\n    loop {\n        match child.try_wait() {\n            Ok(Some(s)) if s.success() => return reader.join().ok(),\n            Ok(None) if Instant::now() < end => std::thread::sleep(Duration::from_millis(2)),\n            Ok(None) => {\n                let _ = child.kill();\n                let _ = child.wait();\n                return None;\n            }\n            _ => return None,\n        }\n    }\n}\n";
    const CLIP: &str = "fn clip(s: &str, n: usize) -> &str {\n    let mut cut = n.min(s.len());\n    while cut > 0 && !s.is_char_boundary(cut) {\n        cut -= 1;\n    }\n    &s[..cut]\n}\n";

    // `capped` in a.rs, a renamed clone in c.rs, a short unrelated fn, and a copy under tests/.
    fn clone_fixture() -> Tmp {
        let renamed = CAPPED.replace("buf", "bytes").replace("capped", "kill_after");
        let in_tests = CAPPED.replace("capped", "in_tests");
        Tmp::new(&[("a.rs", CAPPED), ("b.rs", CLIP), ("c.rs", renamed.as_str()), ("tests/e.rs", in_tests.as_str())])
    }

    #[test]
    fn similar_ranks_a_renamed_clone_first_and_skips_the_query_and_tests() {
        let t = clone_fixture();
        let r = similar(t.root(), "", Some(("a.rs", 1)), 5).unwrap();
        assert_eq!(r[0].sym.name, "kill_after");
        assert!(r[0].score > 0.8 && r[0].why.iter().any(|w| w == "read_to_end"), "{} {:?}", r[0].score, r[0].why);
        assert!(r.iter().all(|m| m.sym.name != "capped" && m.sym.name != "in_tests"));
        let r = similar(t.root(), CAPPED, None, 5).unwrap();
        assert_eq!((r[0].sym.name.as_str(), r[1].sym.name.as_str()), ("capped", "kill_after"));
        assert!(r[0].score > 0.99);
        assert!(similar(t.root(), "", None, 5).is_err() && similar(t.root(), "", Some(("a.rs", 2)), 5).is_err());
    }

    #[test]
    fn the_file_list_keeps_what_the_index_leaves_out() {
        let dir = crate::core::tests::TestDir::new();
        let root = dir.0.join("repo");
        for path in ["src/main.rs", "Cargo.lock", "build/deploy.sh", "assets/logo.svg", "node_modules/pkg/index.js", "gone.txt"] {
            fs::create_dir_all(root.join(path).parent().unwrap()).unwrap();
            fs::write(root.join(path), "x").unwrap();
        }
        fs::write(root.join(".gitignore"), "node_modules/\n").unwrap();
        for args in [&["init", "-q", "--template="][..], &["add", "."]] {
            assert!(Command::new("git").arg("-C").arg(&root).args(args).status().unwrap().success());
        }
        fs::remove_file(root.join("gone.txt")).unwrap();
        let ran = dir.0.join("ran");
        let hook = format!("touch '{}' #", ran.display());
        assert!(Command::new("git").arg("-C").arg(&root).args(["config", "core.fsmonitor", &hook]).status().unwrap().success());
        let root = root.to_str().unwrap();
        assert_eq!(every_file(root), [".gitignore", "Cargo.lock", "assets/logo.svg", "build/deploy.sh", "src/main.rs"]);
        assert_eq!(files(root), [".gitignore", "src/main.rs"]);
        assert!(!ran.exists(), "listing files never runs a program the repository set");
    }

    #[test]
    fn dupes_finds_a_planted_pair_and_clones_of_honours_the_skip_list() {
        let t = clone_fixture();
        let d = dupes(t.root(), 0.8);
        assert_eq!(d.len(), 1);
        let mut names = [d[0].a.name.as_str(), d[0].b.name.as_str()];
        names.sort();
        assert_eq!(names, ["capped", "kill_after"]);
        assert!(dupes(t.root(), 1.0).is_empty());
        let new = [("c.rs".to_string(), 1)];
        let hit = clones_of(t.root(), &new, 0.8, &["c.rs".to_string()]);
        assert_eq!((hit.len(), hit[0].0, hit[0].1.sym.name.as_str()), (1, 0, "capped"));
        assert!(clones_of(t.root(), &new, 0.8, &["c.rs".to_string(), "a.rs".to_string()]).is_empty());
    }

    #[test]
    fn added_lists_names_the_old_text_lacked() {
        let a = added("src/x.rs", "fn one() {}\nfn two() {}\n", "fn one() {}\nfn three() {}\n");
        assert_eq!(a.iter().map(|s| (s.name.as_str(), s.line)).collect::<Vec<_>>(), [("three", 2)]);
        assert!(added("x.md", "", "# Title\n").is_empty());
    }
}
