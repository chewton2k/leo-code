// Benchmark harness for src/graph.rs. Built by run.sh with `rustc -O --edition 2024` next to a copy of graph.rs.
// graph.rs is include!d (not `mod`) so the private index (`with_index`, `list`) is reachable for sampling.
#![allow(dead_code, unused)]
include!("graph.rs");
use std::io::Write as _;

struct Lcg(u64);
impl Lcg {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        self.0 >> 33
    }
    fn below(&mut self, n: usize) -> usize {
        self.next() as usize % n
    }
    fn shuffle<T>(&mut self, v: &mut Vec<T>) {
        for i in (1..v.len()).rev() {
            let j = self.below(i + 1);
            v.swap(i, j);
        }
    }
}

unsafe extern "C" {
    fn getrusage(who: i32, r: *mut i64) -> i32;
}
fn maxrss_kb() -> f64 {
    let mut r = [0i64; 18]; // struct rusage: 2 timevals (4 words) then ru_maxrss
    unsafe { getrusage(0, r.as_mut_ptr()) };
    if cfg!(target_os = "macos") { r[4] as f64 / 1024.0 } else { r[4] as f64 }
}
fn ps_rss_kb() -> f64 {
    let o = Command::new("ps").args(["-o", "rss=", "-p", &std::process::id().to_string()]).output().ok();
    o.and_then(|o| String::from_utf8_lossy(&o.stdout).trim().parse().ok()).unwrap_or(0.0)
}
fn us(t: Instant) -> f64 {
    t.elapsed().as_secs_f64() * 1e6
}

struct Rows {
    path: String,
    buf: String,
}
impl Rows {
    fn new(out: &str) -> Rows {
        Rows { path: format!("{out}/results.csv"), buf: String::new() }
    }
    fn add(&mut self, section: &str, corpus: &str, run: &str, idx: usize, metric: &str, v: f64, unit: &str) {
        self.buf.push_str(&format!("{section},{corpus},{run},{idx},{metric},{v:.1},{unit}\n"));
    }
    fn flush(&self) {
        let mut f = fs::OpenOptions::new().create(true).append(true).open(&self.path).unwrap();
        f.write_all(self.buf.as_bytes()).unwrap();
    }
}

fn snapshot(root: &str) -> (Vec<String>, Vec<Symbol>) {
    let (mut f, s) = with_index(root, |ix, _| {
        let f: Vec<String> = ix.files.keys().cloned().collect();
        let s = ix.files.iter().flat_map(|(p, e)| e.syms.iter().map(move |y| Symbol { name: y.name.to_string(), kind: y.kind, path: p.clone(), line: y.line as usize, signature: String::new() })).collect::<Vec<_>>();
        (f, s)
    });
    f.sort();
    (f, s)
}

fn speed(out: &str, c: &str, root: &str, run: &str) {
    let mut rw = Rows::new(out);
    let rss0 = maxrss_kb();
    let t = Instant::now();
    let r = symbols(root, "main", 20);
    let cold = us(t);
    let (peak, now) = (maxrss_kb(), ps_rss_kb());
    let (files, syms) = snapshot(root);
    rw.add("speed", c, run, 0, "cold_symbols_us", cold, "us");
    rw.add("speed", c, run, 0, "rss_baseline_kb", rss0, "kb");
    rw.add("speed", c, run, 0, "rss_peak_after_cold_kb", peak, "kb");
    rw.add("speed", c, run, 0, "rss_now_after_cold_kb", now, "kb");
    rw.add("speed", c, run, 0, "indexed_files", files.len() as f64, "n");
    rw.add("speed", c, run, 0, "symbols", syms.len() as f64, "n");
    for i in 0..5 {
        let t = Instant::now();
        let n = list(Path::new(root)).0.len();
        rw.add("speed", c, run, i, "list_us", us(t), "us");
        if i == 0 {
            rw.add("speed", c, run, 0, "listed_files", n as f64, "n");
        }
    }
    let mut names: Vec<String> = syms.iter().filter(|s| s.name.chars().count() >= 4).map(|s| s.name.clone()).collect();
    names.sort();
    names.dedup();
    let mut sfiles: Vec<String> = syms.iter().map(|s| s.path.clone()).collect();
    sfiles.sort();
    sfiles.dedup();
    if names.is_empty() {
        rw.flush();
        return;
    }
    let mut rec = |rw: &mut Rows, m: &str, i: usize, d: f64, ok: f64| {
        rw.add("speed", c, run, i, &format!("warm_{m}_us"), d, "us");
        rw.add("speed", c, run, i, &format!("warm_{m}_ok"), ok, "n");
    };
    let mut rng = Lcg(42);
    for i in 0..20 {
        let n = &names[rng.below(names.len())];
        let q: String = if i % 2 == 0 { n.clone() } else { n.chars().take(4).collect() };
        let t = Instant::now();
        let r = symbols(root, &q, 50);
        rec(&mut rw, "symbols", i, us(t), r.len() as f64);
    }
    let mut rng = Lcg(43);
    for i in 0..20 {
        let p = &sfiles[rng.below(sfiles.len())];
        let t = Instant::now();
        let r = outline(root, p);
        rec(&mut rw, "outline", i, us(t), r.map_or(0, |v| v.len()) as f64);
    }
    let mut rng = Lcg(44);
    for i in 0..20 {
        let n = &names[rng.below(names.len())];
        let t = Instant::now();
        let r = refs(root, n, 50);
        rec(&mut rw, "refs", i, us(t), r.len() as f64);
    }
    let mut rng = Lcg(45);
    for i in 0..20 {
        let n = &names[rng.below(names.len())];
        let task = format!("Change how {n} works");
        let t = Instant::now();
        let r = relevant(root, &task, 5);
        rec(&mut rw, "relevant", i, us(t), r.len() as f64);
    }
    for i in 0..20 {
        let t = Instant::now();
        let m = repo_map(root, 6000);
        rec(&mut rw, "repo_map", i, us(t), m.len() as f64);
    }
    let mut rng = Lcg(46);
    for i in 0..20 {
        let p = sfiles[rng.below(sfiles.len())].clone();
        touch(root, &[p]);
        let t = Instant::now();
        let r = symbols(root, "main", 20);
        rec(&mut rw, "touch_symbols", i, us(t), r.len() as f64);
    }
    rw.flush();
}

fn doc_text(abs: &Path, line: usize, ext: &str) -> String {
    let Ok(text) = fs::read_to_string(abs) else { return String::new() };
    let ls: Vec<&str> = text.lines().collect();
    let hash_comment = matches!(ext, "py" | "rb" | "sh" | "ex" | "exs" | "pl" | "r");
    let mut out = String::new();
    let mut k = line - 1;
    while k > 0 {
        let t = ls[k - 1].trim();
        if t.starts_with("#[") || t.starts_with('@') || t.starts_with("#!") {
            k -= 1;
        } else if t.starts_with("//") || t.starts_with('*') || t.starts_with("/*") || t.starts_with("--") || (hash_comment && t.starts_with('#')) {
            out.insert_str(0, &format!("{t} "));
            k -= 1;
        } else {
            break;
        }
    }
    if ext == "py" {
        for m in line..(line + 6).min(ls.len()) {
            let t = ls[m].trim().trim_start_matches(['r', 'R']);
            let Some(d) = ["\"\"\"", "'''"].into_iter().find(|d| t.starts_with(d)) else { continue };
            for (j, l) in ls[m..(m + 12).min(ls.len())].iter().enumerate() {
                out.push_str(l);
                out.push(' ');
                if l.matches(d).count() >= if j == 0 { 2 } else { 1 } {
                    break;
                }
            }
            break;
        }
    }
    out
}

fn rel(out: &str, c: &str, root: &str) {
    let mut rw = Rows::new(out);
    let (files, syms) = snapshot(root);
    let mut cnt: HashMap<String, usize> = HashMap::new();
    for s in &syms {
        *cnt.entry(s.name.to_lowercase()).or_default() += 1;
    }
    let code = ["fn", "method", "class", "struct", "enum", "trait", "interface", "type", "macro"];
    let mut cand: Vec<&Symbol> = syms.iter().filter(|s| code.contains(&s.kind) && s.name.chars().count() >= 8 && cnt[&s.name.to_lowercase()] == 1).collect();
    cand.sort_by(|a, b| (&a.path, a.line).cmp(&(&b.path, b.line)));
    Lcg(7).shuffle(&mut cand);
    rw.add("relevant", c, "-", 0, "candidates", cand.len() as f64, "n");
    let mut tasks: Vec<(&str, &Symbol, String)> = cand.iter().take(30).map(|s| ("name", *s, format!("Change how {} works", s.name))).collect();
    let mut nd = 0;
    for s in cand.iter().skip(30) {
        if nd == 10 {
            break;
        }
        let ext = s.path.rsplit_once('.').map_or("", |x| x.1).to_lowercase();
        let nw = words(&s.name);
        let mut seen: Vec<String> = Vec::new();
        for w in doc_text(&Path::new(root).join(&s.path), s.line, &ext).split(|ch: char| !ch.is_alphabetic()) {
            let w = w.to_lowercase();
            if w.chars().count() >= 4 && !STOP.contains(&w.as_str()) && !nw.iter().any(|n| w.contains(n.as_str()) || n.contains(w.as_str())) && !seen.contains(&w) {
                seen.push(w);
            }
        }
        if seen.len() >= 4 {
            seen.truncate(10);
            tasks.push(("doc", *s, seen.join(" ")));
            nd += 1;
        }
    }
    let mut tsv = String::new();
    for (i, (ty, s, task)) in tasks.iter().enumerate() {
        let res = relevant(root, task, 20);
        let rank = res.iter().position(|r| r.0 == s.path).map_or(0, |p| p + 1);
        rw.add("relevant", c, "-", i, &format!("rank_{ty}"), rank as f64, "rank0=miss");
        tsv.push_str(&format!("{c}\t{ty}\t{i}\t{rank}\t{}\t{}\t{}\t{task}\n", s.path, s.name, s.line));
    }
    let mut f = fs::OpenOptions::new().create(true).append(true).open(format!("{out}/relevant_tasks.tsv")).unwrap();
    f.write_all(tsv.as_bytes()).unwrap();
    rw.flush();
}

fn map(out: &str, c: &str, root: &str) {
    let mut rw = Rows::new(out);
    let m = repo_map(root, 6000);
    rw.add("repo_map", c, "-", 0, "chars", m.chars().count() as f64, "n");
    rw.add("repo_map", c, "-", 0, "bytes", m.len() as f64, "n");
    rw.add("repo_map", c, "-", 0, "lines", m.lines().count() as f64, "n");
    rw.add("repo_map", c, "-", 0, "truncated", m.ends_with("more files") as u8 as f64, "bool");
    rw.flush();
    let mut f = fs::OpenOptions::new().create(true).append(true).open(format!("{out}/repo_maps.md")).unwrap();
    writeln!(f, "## {c}\n\n{} chars, {} lines, budget 6000\n\n~~~~text\n{m}\n~~~~\n", m.chars().count(), m.lines().count()).unwrap();
}

fn samples(out: &str, manifest: &str) {
    let corpora: Vec<Vec<String>> = fs::read_to_string(manifest).unwrap().lines().map(|l| l.split('\t').map(String::from).collect()).collect();
    let groups: [(&str, &[&str], usize); 7] = [
        ("Rust", &["rs"], 8),
        ("TS/JS", &["ts", "tsx", "js", "jsx", "mjs", "cjs"], 8),
        ("Python", &["py"], 8),
        ("Go", &["go"], 8),
        ("C/C++", &["c", "h", "cc", "cpp", "cxx", "hpp", "hh"], 8),
        ("Markdown", &["md"], 4),
        ("YAML", &["yml", "yaml"], 4),
    ];
    let lists: Vec<Vec<String>> = corpora.iter().map(|c| snapshot(&c[1]).0).collect();
    let ext_of = |p: &str| p.rsplit_once('.').map_or(String::new(), |x| x.1.to_lowercase());
    let mut n = 0;
    let mut index = String::from("n\tgroup\tcorpus\tpath\ttotal_lines\toutline_symbols\n");
    let mut missing = String::new();
    for (gi, (label, exts, quota)) in groups.iter().enumerate() {
        let mut rng = Lcg(2024 + gi as u64);
        // one shuffled pool per corpus; corpora take turns so large repos do not dominate
        let mut pools: Vec<(usize, Vec<String>)> = lists
            .iter()
            .enumerate()
            .map(|(ci, l)| {
                let mut v: Vec<String> = l.iter().filter(|p| exts.contains(&ext_of(p).as_str()) && !p.contains(".min.")).cloned().collect();
                rng.shuffle(&mut v);
                (ci, v)
            })
            .filter(|p| !p.1.is_empty())
            .collect();
        let (mut got, mut turn) = (0, 0);
        while got < *quota && !pools.is_empty() {
            let k = turn % pools.len();
            turn += 1;
            let ci = pools[k].0;
            let Some(p) = pools[k].1.pop() else {
                pools.remove(k);
                continue;
            };
            let root = &corpora[ci][1];
            let Ok(text) = fs::read_to_string(Path::new(root).join(&p)) else { continue };
            let total = text.lines().count();
            if !(30..=3000).contains(&total) {
                continue;
            }
            n += 1;
            got += 1;
            let ol = outline(root, &p).unwrap_or_default();
            let mut s = format!("# Sample {n}: {label}\n\n- corpus: {} (commit {})\n- path: {p}\n- total lines: {total}\n- outline symbols: {}\n\n## Extracted outline (kind name line)\n\n", corpora[ci][0], corpora[ci][2], ol.len());
            let (a, b): (Vec<&Symbol>, Vec<&Symbol>) = ol.iter().partition(|y| y.line <= 120);
            s.push_str("Within the first 120 lines:\n\n~~~~text\n");
            for y in &a {
                s.push_str(&format!("{} {} {}\n", y.kind, y.name, y.line));
            }
            s.push_str("~~~~\n\n");
            if !b.is_empty() {
                s.push_str("After line 120 (file not shown beyond 120; signature is the indexed source line):\n\n~~~~text\n");
                for y in &b {
                    s.push_str(&format!("{} {} {} | {}\n", y.kind, y.name, y.line, y.signature));
                }
                s.push_str("~~~~\n\n");
            }
            s.push_str("## First 120 lines\n\n~~~~text\n");
            for (i, l) in text.lines().take(120).enumerate() {
                s.push_str(&format!("{:>4} | {l}\n", i + 1));
            }
            s.push_str("~~~~\n");
            fs::write(format!("{out}/samples/{n}.md"), s).unwrap();
            index.push_str(&format!("{n}\t{label}\t{}\t{p}\t{total}\t{}\n", corpora[ci][0], ol.len()));
        }
        if got < *quota {
            missing.push_str(&format!("{label}: only {got}/{quota} files met the filter\n"));
        }
    }
    fs::write(format!("{out}/samples/index.tsv"), index).unwrap();
    print!("{missing}");
    println!("wrote {n} samples");
}

fn pct(v: &mut Vec<f64>, q: f64) -> f64 {
    if v.is_empty() {
        return f64::NAN;
    }
    v.sort_by(|a, b| a.total_cmp(b));
    let n = v.len();
    if q == 0.5 {
        return if n % 2 == 1 { v[n / 2] } else { (v[n / 2 - 1] + v[n / 2]) / 2.0 };
    }
    v[((q * n as f64).ceil() as usize).clamp(1, n) - 1]
}
fn wilson(k: usize, n: usize) -> String {
    if n == 0 {
        return "n/a".into();
    }
    let (p, nf, z) = (k as f64 / n as f64, n as f64, 1.96f64);
    let d = 1.0 + z * z / nf;
    let c = (p + z * z / (2.0 * nf)) / d;
    let h = z * (p * (1.0 - p) / nf + z * z / (4.0 * nf * nf)).sqrt() / d;
    format!("{k}/{n} = {:.0}% [{:.0}-{:.0}]", p * 100.0, ((c - h) * 100.0).max(0.0), ((c + h) * 100.0).min(100.0))
}

fn summarize(out: &str) {
    let text = fs::read_to_string(format!("{out}/results.csv")).unwrap();
    let mut d: HashMap<(String, String), Vec<(String, usize, f64)>> = HashMap::new();
    for l in text.lines().skip(1) {
        let f: Vec<&str> = l.split(',').collect();
        if f.len() == 7 {
            d.entry((f[1].to_string(), f[4].to_string())).or_default().push((f[2].to_string(), f[3].parse().unwrap_or(0), f[5].parse().unwrap_or(0.0)));
        }
    }
    let commits: Vec<Vec<String>> = fs::read_to_string(format!("{out}/commits.tsv")).unwrap().lines().map(|l| l.split('\t').map(String::from).collect()).collect();
    let g = |c: &str, m: &str| -> Vec<f64> { d.get(&(c.to_string(), m.to_string())).map_or(vec![], |v| v.iter().map(|x| x.2).collect()) };
    let first = |c: &str, m: &str| g(c, m).first().copied().unwrap_or(f64::NAN);
    let ms = |mut v: Vec<f64>| format!("{:.2} / {:.2}", pct(&mut v.clone(), 0.5) / 1000.0, pct(&mut v, 0.95) / 1000.0);
    println!("### 1. Index build (cold first `symbols()` call, fresh process per run)\n");
    println!("Cold ms is median / p95 over runs (p95 of 5 runs is the maximum). RSS from getrusage ru_maxrss, MB.\n");
    println!("| corpus | commit | listed files | indexed files | symbols | runs | cold ms (med / p95) | files/s (med) | est. ms for 20k files | RSS baseline | peak RSS after cold (med) | RSS now after cold |");
    println!("|---|---|---|---|---|---|---|---|---|---|---|---|");
    let mut scale = None;
    for cm in &commits {
        let c = cm[0].as_str();
        let cold = g(c, "cold_symbols_us");
        if cold.is_empty() {
            continue;
        }
        let (files, mc) = (first(c, "indexed_files"), pct(&mut cold.clone(), 0.5));
        let est = mc / 1000.0 * 20000.0 / files;
        if c.starts_with("scale") {
            scale = Some((files, mc / 1000.0, est));
        }
        println!(
            "| {c} | {} | {} | {} | {} | {} | {} | {:.0} | {:.0} | {:.0} | {:.0} | {:.0} |",
            cm[1].chars().take(10).collect::<String>(),
            first(c, "listed_files"),
            files,
            first(c, "symbols"),
            cold.len(),
            ms(cold),
            files / (mc / 1e6),
            est,
            pct(&mut g(c, "rss_baseline_kb"), 0.5) / 1024.0,
            pct(&mut g(c, "rss_peak_after_cold_kb"), 0.5) / 1024.0,
            pct(&mut g(c, "rss_now_after_cold_kb"), 0.5) / 1024.0,
        );
    }
    if let Some((files, cold_ms, est)) = scale {
        let v = if files >= 20000.0 { if cold_ms < 2000.0 { "PASS" } else { "FAIL" } } else { "n/a" };
        println!("\nTarget (index under 2 s for 20k files, release): **{v}**: the scale corpus has {files:.0} indexed files and a median cold build of {cold_ms:.0} ms (linear extrapolation to 20k files: {est:.0} ms).\n");
    }
    println!("### 2. Warm query latency (ms, median / p95 over all samples: 20 fixed queries x runs)\n");
    let ops = ["symbols", "outline", "refs", "relevant", "repo_map", "touch_symbols"];
    println!("| corpus | n/op | {} | list() alone |", ops.join(" | "));
    println!("|---|---|{}---|", "---|".repeat(ops.len()));
    let mut bad = String::new();
    for cm in &commits {
        let c = cm[0].as_str();
        if g(c, "warm_symbols_us").is_empty() {
            continue;
        }
        let cells: Vec<String> = ops.iter().map(|o| ms(g(c, &format!("warm_{o}_us")))).collect();
        println!("| {c} | {} | {} | {} |", g(c, "warm_symbols_us").len(), cells.join(" | "), ms(g(c, "list_us")));
        for o in ops {
            let ok = g(c, &format!("warm_{o}_ok"));
            let empty = ok.iter().filter(|x| **x == 0.0).count();
            if empty > 0 {
                bad.push_str(&format!("- {c} {o}: {empty}/{} queries returned empty results\n", ok.len()));
            }
        }
    }
    println!("\nQueries returning no result (timing of an empty result is not comparable):\n\n{}", if bad.is_empty() { "none\n".to_string() } else { bad });
    println!("### 3. relevant() accuracy (rank of the defining file; hit rates with Wilson 95% CI)\n");
    println!("Name tasks quote the indexed symbol name. Doc tasks draw words from its comments or docstring, which can overlap the first documentation line indexed by graph.rs.\n");
    println!("| corpus | candidates | name tasks top-1 | name tasks top-5 | name tasks top-20 | doc tasks top-1 | doc tasks top-5 | doc tasks top-20 |");
    println!("|---|---|---|---|---|---|---|---|");
    let (mut tot, mut totd) = ([0usize; 4], [0usize; 4]);
    for cm in &commits {
        let c = cm[0].as_str();
        let (rn, rd) = (g(c, "rank_name"), g(c, "rank_doc"));
        if rn.is_empty() {
            continue;
        }
        let hit = |r: &Vec<f64>, k: f64| r.iter().filter(|x| **x >= 1.0 && **x <= k).count();
        for (t, r) in [(&mut tot, &rn), (&mut totd, &rd)] {
            t[0] += r.len();
            t[1] += hit(r, 1.0);
            t[2] += hit(r, 5.0);
            t[3] += hit(r, 20.0);
        }
        println!("| {c} | {} | {} | {} | {} | {} | {} | {} |", first(c, "candidates"), wilson(hit(&rn, 1.0), rn.len()), wilson(hit(&rn, 5.0), rn.len()), wilson(hit(&rn, 20.0), rn.len()), wilson(hit(&rd, 1.0), rd.len()), wilson(hit(&rd, 5.0), rd.len()), wilson(hit(&rd, 20.0), rd.len()));
    }
    println!("| **all** | | {} | {} | {} | {} | {} | {} |", wilson(tot[1], tot[0]), wilson(tot[2], tot[0]), wilson(tot[3], tot[0]), wilson(totd[1], totd[0]), wilson(totd[2], totd[0]), wilson(totd[3], totd[0]));
    println!("\n### 4. repo_map(root, 6000)\n");
    println!("| corpus | chars | lines | ends with \"... N more files\" |");
    println!("|---|---|---|---|");
    for cm in &commits {
        let c = cm[0].as_str();
        if g(c, "chars").is_empty() {
            continue;
        }
        println!("| {c} | {:.0} | {:.0} | {} |", first(c, "chars"), first(c, "lines"), if first(c, "truncated") > 0.0 { "yes" } else { "no" });
    }
}

fn main() {
    let a: Vec<String> = std::env::args().collect();
    match a[1].as_str() {
        "speed" => speed(&a[2], &a[3], &a[4], &a[5]),
        "relevant" => rel(&a[2], &a[3], &a[4]),
        "map" => map(&a[2], &a[3], &a[4]),
        "samples" => samples(&a[2], &a[3]),
        "summarize" => summarize(&a[2]),
        _ => panic!("unknown mode"),
    }
}
