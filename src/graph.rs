use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::path::{Component, Path};
use std::process::Command;
use std::sync::{Mutex, OnceLock};
use std::time::SystemTime;

const MAX_BYTES: u64 = 1 << 20;
const SKIP: [&str; 6] = [".git", "node_modules", "target", "dist", "build", ".leo"];
const MODS: &[&str] = &["pub", "export", "async", "static", "public", "private", "protected", "abstract", "final", "open", "override", "default", "inline", "extern", "unsafe", "internal", "data", "sealed", "suspend", "declare", "partial", "mutating", "fileprivate", "companion", "virtual"];
const KW: &[(&str, &str)] = &[
    ("fn", "fn"), ("fun", "fn"), ("function", "fn"), ("func", "fn"), ("def", "fn"), ("defp", "fn"), ("defn", "fn"), ("sub", "fn"), ("proc", "fn"),
    ("method", "method"), ("class", "class"), ("actor", "class"), ("struct", "struct"), ("interface", "interface"), ("type", "type"), ("typealias", "type"),
    ("enum", "enum"), ("trait", "trait"), ("impl", "impl"), ("protocol", "protocol"), ("extension", "extension"), ("module", "module"), ("defmodule", "module"),
    ("mod", "mod"), ("namespace", "namespace"), ("package", "package"), ("record", "record"), ("object", "object"), ("macro", "macro"), ("macro_rules", "macro"),
    ("defmacro", "macro"), ("let", "const"), ("const", "const"),
];
const CTRL: &[&str] = &["if", "else", "elif", "for", "while", "switch", "case", "match", "try", "catch", "finally", "return", "let", "const", "var", "use", "import", "from", "with", "do", "loop", "unless", "until", "when", "guard", "select", "defer", "throw", "yield", "await", "default", "end"];
const STOP: &[&str] = &["the", "and", "for", "with", "that", "this", "from", "into", "are", "was", "were", "have", "has", "had", "you", "your", "not", "but", "can", "will", "would", "should", "could", "what", "when", "where", "which", "how", "why", "who", "then", "than", "them", "they", "its", "our", "also", "just", "like", "need", "want", "please", "make", "use", "using", "used", "add", "fix", "get", "set", "all", "any", "out", "via", "per"];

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

struct Entry {
    mtime: SystemTime,
    syms: Vec<Symbol>,
    top: Vec<bool>,
    links: Vec<String>,
}
type Index = HashMap<String, Entry>;
static CACHE: OnceLock<Mutex<HashMap<String, Index>>> = OnceLock::new();

fn is_id(c: char) -> bool {
    c.is_alphanumeric() || c == '_' || c == '$'
}

fn ident(s: &str) -> &str {
    &s[..s.find(|c| !is_id(c)).unwrap_or(s.len())]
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
    s.is_empty() || s.starts_with(['(', '<', '{', ':', '=', ';', ',', '[', '.', '/', '#']) || ["do", "extends", "implements", "where", "struct", "interface", "with", "inherits"].contains(&ident(s))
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
    let name = ident(r);
    if name.is_empty() {
        return None;
    }
    if KW.iter().any(|k| k.0 == name) || MODS.contains(&name) {
        return keyword(r, indent);
    }
    if !tail_ok(r[name.len()..].trim_start()) {
        return None;
    }
    if kind == "const" {
        if indent > 0 {
            return None;
        }
        if t.contains("=>") || t.contains("function") {
            kind = "fn";
        }
    }
    Some((kind, name))
}

// Fallback for unknown syntax: a shallow line that opens a block and looks like `name(` or a Type.
fn block<'a>(t: &'a str, indent: usize, after: &[&str]) -> Option<(&'static str, &'a str)> {
    let first = ident(t);
    if indent > 4 || first.is_empty() || CTRL.contains(&first) {
        return None;
    }
    let next = after.iter().find(|l| !l.trim().is_empty()).map_or(0, |l| indent_of(l));
    if !(t.ends_with(['{', ':']) || t.ends_with("=>") || (next > indent && !t.ends_with([',', '(', '[', '\\', '.', '+', '&', '|']))) {
        return None;
    }
    if let Some(i) = t.find('(') {
        let head = &t[..i];
        if head.ends_with(is_id) && !head.contains(['=', '.', '"', '\'', ',']) {
            return head.rsplit(|c| !is_id(c)).next().map(|n| ("block", n));
        }
    }
    (first.len() > 1 && first.starts_with(char::is_uppercase)).then_some(("block", first))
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

fn extract(ext: &str, path: &str, text: &str) -> (Vec<Symbol>, Vec<bool>) {
    let lines: Vec<&str> = text.lines().collect();
    let doc = matches!(ext, "md" | "markdown" | "mdx" | "adoc" | "asciidoc" | "rst");
    let data = matches!(ext, "json" | "yaml" | "yml" | "toml");
    let (mut found, mut block_c, mut fence) = (Vec::new(), false, false);
    for (i, line) in lines.iter().enumerate() {
        let (t, ind, after) = (line.trim(), indent_of(line), &lines[i + 1..]);
        if t.is_empty() || t.len() > 300 {
            continue;
        }
        if doc {
            if t.starts_with("```") {
                fence = !fence;
            } else if let (false, Some(n)) = (fence, heading(ext, t, after.first().unwrap_or(&""))) {
                found.push((i, ind, "heading", n));
            }
        } else if data {
            if let Some(n) = key(ext, t) {
                found.push((i, ind, "key", n));
            }
        } else if block_c || t.starts_with("/*") {
            block_c = !t.contains("*/");
        } else if !["//", "#", "--", ";", "*", "<!--", "\"", "'", "`"].iter().any(|p| t.starts_with(p)) {
            if let Some((k, n)) = keyword(t.trim_start_matches('('), ind).or_else(|| block(t, ind, after)) {
                found.push((i, ind, k, n));
            }
        }
    }
    if data {
        let m = found.iter().map(|f| f.1).min().unwrap_or(0);
        found.retain(|f| f.1 == m);
        found.truncate(50);
    }
    let top = found.iter().map(|f| f.1 == 0).collect();
    let syms = found.into_iter().map(|(i, _, kind, name)| Symbol { name: name.to_string(), kind, path: path.to_string(), line: i + 1, signature: lines[i].trim().chars().take(160).collect() }).collect();
    (syms, top)
}

fn walk(base: &Path, dir: &Path, out: &mut Vec<String>) {
    let Ok(rd) = fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let name = e.file_name();
        let (Some(n), Ok(ft)) = (name.to_str(), e.file_type()) else { continue };
        if ft.is_dir() {
            if !SKIP.contains(&n) {
                walk(base, &e.path(), out);
            }
        } else if let (true, Ok(r)) = (ft.is_file(), e.path().strip_prefix(base)) {
            out.push(r.to_string_lossy().into_owned());
        }
    }
}

fn list(root: &str) -> Vec<String> {
    match Command::new("git").args(["-C", root, "ls-files", "-z", "--cached", "--others", "--exclude-standard"]).output() {
        Ok(o) if o.status.success() => String::from_utf8_lossy(&o.stdout).split('\0').filter(|s| !s.is_empty()).map(String::from).collect(),
        _ => {
            let mut v = Vec::new();
            walk(Path::new(root), Path::new(root), &mut v);
            v.sort();
            v
        }
    }
}

fn load(base: &Path, p: &str, mtime: SystemTime) -> Entry {
    let mut e = Entry { mtime, syms: vec![], top: vec![], links: vec![] };
    let Ok(text) = fs::read_to_string(base.join(p)) else { return e };
    if text.contains('\0') {
        return e;
    }
    let name = p.rsplit('/').next().unwrap_or(p).to_lowercase();
    (e.syms, e.top) = extract(name.rsplit_once('.').map_or("", |x| x.1), p, &text);
    if name.starts_with("readme") {
        let seps = |c: char| c.is_whitespace() || "`()[]<>,\"'".contains(c);
        e.links = text.split(seps).map(|w| w.trim_end_matches(['.', ':', ';'])).filter(|w| w.contains(['/', '.'])).map(|w| w.strip_prefix("./").unwrap_or(w).to_string()).collect();
    }
    e
}

fn with_index<R>(root: &str, f: impl FnOnce(&Index, &[String]) -> R) -> R {
    let mut cache = CACHE.get_or_init(Default::default).lock().unwrap_or_else(|e| e.into_inner());
    let idx = cache.entry(root.to_string()).or_default();
    let base = Path::new(root);
    let (mut live, mut stale) = (Vec::new(), Vec::new());
    for p in list(root) {
        let Ok(m) = fs::metadata(base.join(&p)) else { continue };
        let Ok(t) = m.modified() else { continue };
        if !m.is_file() || m.len() > MAX_BYTES {
            continue;
        }
        if idx.get(&p).map(|e| e.mtime) != Some(t) {
            stale.push((p.clone(), t));
        }
        live.push(p);
    }
    let threads = std::thread::available_parallelism().map_or(2, |n| n.get().min(8));
    let chunk = stale.len().div_ceil(threads).max(1);
    let fresh: Vec<(String, Entry)> = std::thread::scope(|s| {
        let hs: Vec<_> = stale.chunks(chunk).map(|c| s.spawn(move || c.iter().map(|(p, t)| (p.clone(), load(base, p, *t))).collect::<Vec<_>>())).collect();
        hs.into_iter().flat_map(|h| h.join().unwrap_or_default()).collect()
    });
    idx.extend(fresh);
    let keep: HashSet<&String> = live.iter().collect();
    idx.retain(|p, _| keep.contains(p));
    f(idx, &live)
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
    with_index(root, |idx, _| idx.get(&rel).map(|e| e.syms.clone()).ok_or_else(|| format!("{path}: not an indexed file (missing, ignored, binary or over 1 MB)")))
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
    with_index(root, |idx, files| {
        let mut v: Vec<(u8, &Symbol)> = files
            .iter()
            .flat_map(|p| &idx[p].syms)
            .filter_map(|s| {
                let n = s.name.to_lowercase();
                let rank = if n == q { 0 } else if n.starts_with(&q) { 1 } else if n.contains(&q) { 2 } else if subseq(&n, &q) { 3 } else { return None };
                Some((rank, s))
            })
            .collect();
        v.sort_by(|a, b| (a.0, a.1.path.len(), &a.1.path, a.1.line).cmp(&(b.0, b.1.path.len(), &b.1.path, b.1.line)));
        v.into_iter().take(limit).map(|(_, s)| s.clone()).collect()
    })
}

fn has_word(line: &str, w: &str) -> bool {
    line.match_indices(w).any(|(i, _)| !line[..i].chars().next_back().is_some_and(is_id) && !line[i + w.len()..].chars().next().is_some_and(is_id))
}

pub fn refs(root: &str, name: &str, limit: usize) -> Vec<Hit> {
    let mut out = Vec::new();
    if name.is_empty() || limit == 0 {
        return out;
    }
    with_index(root, |idx, files| {
        for p in files {
            let Ok(text) = fs::read_to_string(Path::new(root).join(p)) else { continue };
            if !text.contains(name) || text.contains('\0') {
                continue;
            }
            for (i, line) in text.lines().enumerate() {
                if has_word(line, name) && !idx[p].syms.iter().any(|s| s.line == i + 1 && s.name == name) {
                    out.push(Hit { path: p.clone(), line: i + 1, text: line.trim().chars().take(160).collect() });
                    if out.len() >= limit {
                        return;
                    }
                }
            }
        }
    });
    out
}

pub fn touch(root: &str, paths: &[String]) {
    let mut cache = CACHE.get_or_init(Default::default).lock().unwrap_or_else(|e| e.into_inner());
    if let Some(idx) = cache.get_mut(root) {
        for p in paths {
            let p = Path::new(p).strip_prefix(root).unwrap_or(Path::new(p));
            idx.remove(p.to_string_lossy().trim_start_matches("./"));
        }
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
    out
}

pub fn relevant(root: &str, task: &str, limit: usize) -> Vec<(String, f32, Vec<Symbol>)> {
    let mut tw = words(task);
    tw.sort();
    tw.dedup();
    if tw.is_empty() && !task.contains('/') || limit == 0 {
        return vec![];
    }
    with_index(root, |idx, files| {
        let rows: Vec<(&String, HashSet<String>, HashMap<String, u32>)> = files
            .iter()
            .map(|p| {
                let mut sc = HashMap::new();
                for w in idx[p].syms.iter().flat_map(|s| words(&s.name)).filter(|w| tw.contains(w)) {
                    *sc.entry(w).or_default() += 1;
                }
                (p, words(p).into_iter().filter(|w| tw.contains(w)).collect(), sc)
            })
            .collect();
        let mut df: HashMap<&str, f32> = HashMap::new();
        for (_, pw, sc) in &rows {
            for w in tw.iter().filter(|w| pw.contains(*w) || sc.contains_key(*w)) {
                *df.entry(w.as_str()).or_default() += 1.0;
            }
        }
        let n = files.len() as f32;
        let mut scored: Vec<(&String, f32)> = rows
            .iter()
            .filter_map(|(p, pw, sc)| {
                let mut s: f32 = tw
                    .iter()
                    .map(|w| {
                        let tf = if pw.contains(w) { 2.0 } else { 0.0 } + sc.get(w).map_or(0.0, |&c| c.min(3) as f32);
                        let d = df.get(w.as_str()).copied().unwrap_or(1.0);
                        (1.0 + (n - d + 0.5) / (d + 0.5)).ln() * tf * 2.2 / (tf + 1.2)
                    })
                    .sum();
                let base = p.rsplit('/').next().unwrap_or(p);
                if task.contains(p.as_str()) {
                    s += 100.0;
                } else if base.len() >= 4 && task.contains(base) {
                    s += 50.0;
                }
                (s > 0.0).then_some((*p, s))
            })
            .collect();
        scored.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(b.0)));
        scored.truncate(limit);
        scored
            .into_iter()
            .map(|(p, s)| {
                let mut m: Vec<(usize, &Symbol)> = idx[p].syms.iter().map(|y| (words(&y.name).iter().filter(|w| tw.contains(w)).count(), y)).filter(|m| m.0 > 0).collect();
                m.sort_by(|a, b| b.0.cmp(&a.0));
                (p.clone(), s, m.into_iter().take(5).map(|m| m.1.clone()).collect())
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
    with_index(root, |idx, files| {
        let mut dirs: BTreeMap<String, usize> = BTreeMap::new();
        for p in files {
            let parts: Vec<&str> = p.split('/').collect();
            let depth = parts.len() - 1;
            if depth == 0 {
                *dirs.entry("./".into()).or_default() += 1;
            }
            for d in 1..=depth.min(2) {
                *dirs.entry(parts[..d].join("/") + "/").or_default() += 1;
            }
        }
        let links: HashSet<&str> = files.iter().flat_map(|p| idx[p].links.iter().map(String::as_str)).collect();
        let mut central: Vec<(&String, usize)> = files
            .iter()
            .filter(|p| idx[*p].top.contains(&true))
            .map(|p| (p, idx[p].syms.len() + if links.contains(p.as_str()) || links.contains(p.rsplit('/').next().unwrap_or(p)) { 1000 } else { 0 }))
            .collect();
        central.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(b.0)));
        let mut out = String::new();
        let mut started = 0;
        if dirs.iter().all(|(d, n)| add(&mut out, &format!("{d} ({n} files)"), budget_chars)) {
            'files: for (p, _) in &central {
                let e = &idx[*p];
                let mut shown = false;
                for s in e.syms.iter().zip(&e.top).filter(|s| *s.1).map(|s| s.0).take(12) {
                    if !add(&mut out, &format!("{p}:{} {} {}", s.line, s.kind, s.name), budget_chars) {
                        started += shown as usize;
                        break 'files;
                    }
                    shown = true;
                }
                started += 1;
            }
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
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Duration;

    struct Tmp(std::path::PathBuf);
    impl Tmp {
        fn new(files: &[(&str, &str)]) -> Tmp {
            static N: AtomicUsize = AtomicUsize::new(0);
            let t = Tmp(std::env::temp_dir().join(format!("leo-graph-{}-{}", std::process::id(), N.fetch_add(1, Ordering::Relaxed))));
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
        assert_eq!(outl(&t, "a.ex"), ["module MyApp@1", "fn add@2", "fn helper@5"]);
        assert_eq!(outl(&t, "a.md"), ["heading Title@1", "heading Usage@6"]);
        assert_eq!(outl(&t, "a.yml"), ["key name@1", "key version@3", "key deps@4"]);
        assert_eq!(outl(&t, "a.zz"), ["fn main@1", "block Point@2", "block compute@6"]);
        assert!(outl(&t, "a.txt").is_empty());
        assert_eq!(outline(t.root(), "a.rs").unwrap()[2].signature, "pub async fn go(&self) {}");
    }

    #[test]
    fn ranks_exact_prefix_substring_subsequence() {
        let t = Tmp::new(&[("a.rs", "fn parse() {}\nfn parser() {}\nfn reparse() {}\nfn pa_rse() {}\nfn other() {}\n"), ("zz/q.rs", "fn parse() {}\n")]);
        let got: Vec<_> = symbols(t.root(), "PARSE", 10).iter().map(|s| format!("{}:{}", s.path, s.name)).collect();
        assert_eq!(got, ["a.rs:parse", "zz/q.rs:parse", "a.rs:parser", "a.rs:reparse", "a.rs:pa_rse"]);
        assert_eq!(symbols(t.root(), "parse", 2).len(), 2);
    }

    #[test]
    fn refs_match_whole_words_and_skip_definitions() {
        let t = Tmp::new(&[("a.rs", "fn foo() {}\nfoo_bar(); xfoo();\nfoo();\n"), ("notes.txt", "call foo here\n"), ("node_modules/x.txt", "foo\n")]);
        let mut hits: Vec<_> = refs(t.root(), "foo", 10).iter().map(|h| format!("{}:{}:{}", h.path, h.line, h.text)).collect();
        hits.sort();
        assert_eq!(hits, ["a.rs:3:foo();", "notes.txt:1:call foo here"]);
        assert_eq!(refs(t.root(), "foo", 1).len(), 1);
    }

    #[test]
    fn cache_follows_mtime_and_touch() {
        let t = Tmp::new(&[("a.rs", "fn one() {}\n")]);
        let r = t.root();
        let m1 = t.mtime("a.rs", None);
        assert_eq!(symbols(r, "one", 5).len(), 1);
        t.put("a.rs", "fn two() {}\n");
        t.mtime("a.rs", Some(m1));
        assert!(symbols(r, "two", 5).is_empty());
        let m2 = t.mtime("a.rs", Some(m1 + Duration::from_secs(9)));
        assert_eq!((symbols(r, "two", 5).len(), symbols(r, "one", 5).len()), (1, 0));
        t.put("a.rs", "fn three() {}\n");
        t.mtime("a.rs", Some(m2));
        assert!(symbols(r, "three", 5).is_empty());
        touch(r, &["a.rs".to_string()]);
        assert_eq!(symbols(r, "three", 5).len(), 1);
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
    fn relevant_ranks_named_symbols_and_literal_paths() {
        let t = Tmp::new(&[("src/net/http_client.rs", "fn send_request() {}\n"), ("src/db/store.rs", "fn save_record() {}\nfn load_record() {}\n"), ("src/ui/panel.rs", "fn draw_panel() {}\n")]);
        let got = relevant(t.root(), "make saveRecord retry on failure", 3);
        assert_eq!((got[0].0.as_str(), got[0].2[0].name.as_str()), ("src/db/store.rs", "save_record"));
        let got = relevant(t.root(), "look at src/ui/panel.rs and saveRecord", 3);
        assert_eq!(got[0].0, "src/ui/panel.rs");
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
}
