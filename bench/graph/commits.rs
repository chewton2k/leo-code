// Commit-history benchmark for graph::relevant. Built by run.sh --commits with `rustc -O --edition 2024` next to a copy of graph.rs.
// Task = a real commit subject; ground truth = the source files that commit changed; the repo is checked out at the commit's PARENT.
// Usage: commits <out_dir> <repos.tsv>   (repos.tsv: name <TAB> path of a git clone with history)
#![allow(dead_code, unused)]
include!("graph.rs");

// Everything lives in a module so graph.rs may add or rename private items without clashing with the baselines.
mod cb {
    use std::collections::{HashMap, HashSet};
    use std::fmt::Write as _;
    use std::fs;
    use std::path::Path;
    use std::process::Command;
    use std::time::Instant;
    use crate::{relevant, touch, with_index};

    const N_TASKS: usize = 40;
    const MAX_SRC: usize = 8;
    const MAX_FILES: usize = 30;
    const BOOT: usize = 2000;
    // Fixed copy: the baselines must not move when graph.rs changes.
    const STOP: &[&str] = &[
        "the", "and", "for", "with", "that", "this", "from", "into", "are", "was", "were", "have", "has", "had", "you", "your", "not", "but", "can", "will", "would", "should", "could", "what", "when", "where", "which", "how", "why", "who",
        "then", "than", "them", "they", "its", "our", "also", "just", "like", "need", "want", "please", "make", "use", "using", "used", "add", "fix", "get", "set", "all", "any", "out", "via", "per", "file", "code", "function", "update",
        "change", "implement",
    ];
    const CODE: &[&str] = &[
        "rs", "ts", "tsx", "js", "jsx", "mjs", "cjs", "py", "go", "c", "h", "cc", "cpp", "cxx", "hpp", "hh", "rb", "java", "kt", "swift", "sh", "lua", "tcl", "m", "mm", "cs", "php", "scala", "ex", "exs", "html", "css", "scss", "vue", "svelte",
    ];
    const NAMES: [&str; 4] = ["relevant()", "(c) grep TF-IDF", "(b) path words", "(a) random"];
    const COLS: [&str; 5] = ["recall@1", "recall@5", "recall@10", "hit@5", "MRR@10"];

    struct Lcg(u64);
    impl Lcg {
        fn next(&mut self) -> u64 {
            self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            self.0 >> 33
        }
        fn shuffle<T>(&mut self, v: &mut Vec<T>) {
            for i in (1..v.len()).rev() {
                let j = self.next() as usize % (i + 1);
                v.swap(i, j);
            }
        }
    }

    fn git(root: &str, args: &[&str]) -> String {
        let o = Command::new("git").arg("-C").arg(root).args(["-c", "core.quotepath=false"]).args(args).output().expect("git");
        String::from_utf8_lossy(&o.stdout).into_owned()
    }

    fn is_test(p: &str) -> bool {
        let l = p.to_lowercase();
        let file = l.rsplit('/').next().unwrap_or("");
        l.split('/').any(|c| matches!(c, "test" | "tests" | "testing" | "__tests__" | "spec" | "specs" | "testdata" | "fixtures" | "e2e" | "__mocks__" | "testutil" | "testutils"))
            || file.starts_with("test")
            || file.contains(".test.")
            || file.contains(".spec.")
            || file.contains("_test.")
            || file.contains("_tests.")
            || file == "conftest.py"
    }
    // Code only: docs, lockfiles, configs, tests and vendored or generated trees are never ground truth.
    fn is_src(p: &str) -> bool {
        let l = p.to_lowercase();
        let ext = l.rsplit_once('.').map_or("", |x| x.1);
        CODE.contains(&ext) && !is_test(p) && !l.contains(".min.") && !l.split('/').any(|c| matches!(c, "vendor" | "node_modules" | "dist" | "build" | "generated" | "locale" | "docs" | "doc"))
    }

    struct C {
        sha: String,
        parent: String,
        task: String,
        src: Vec<(char, String)>,
        total: usize,
    }

    fn trailer(l: &str) -> bool {
        let t = l.to_lowercase();
        ["fixes", "fixed", "closes", "close", "refs", "ref", "see ", "bug", "thanks", "resolves", "related", "fix #"].iter().any(|k| t.starts_with(k)) || l.split_once(':').is_some_and(|(k, _)| !k.contains(' '))
    }

    // None = excluded (bot, dependency bump, revert, short subject, wrong file counts).
    fn parse(chunk: &str) -> Option<C> {
        let (head, files) = chunk.split_once('\x03')?;
        let f: Vec<&str> = head.split('\x02').collect();
        let [sha, parents, an, ae, subject, body] = f[..] else { return None };
        let parent = parents.split_whitespace().next()?; // %P empty at the shallow boundary
        let (who, subj) = (format!("{an} {ae}").to_lowercase(), subject.to_lowercase());
        if ["[bot]", "dependabot", "renovate", "github-actions", "greenkeeper", "snyk", "-bot"].iter().any(|b| who.contains(b)) {
            return None;
        }
        let bump = ["bump", "chore(deps", "build(deps", "deps:", "deps(", "update dependency", "update module", "upgrade dependenc", "revert", "merge"];
        if bump.iter().any(|b| subj.starts_with(b)) || subj.contains(" bump ") || subj.contains("dependabot") || subject.split_whitespace().count() < 4 {
            return None;
        }
        let all: Vec<(char, String)> = files.lines().filter_map(|l| l.split_once('\t')).filter(|(_, p)| !p.starts_with('"')).map(|(s, p)| (s.chars().next().unwrap_or('M'), p.to_string())).collect();
        let src: Vec<(char, String)> = all.iter().filter(|(_, p)| is_src(p)).cloned().collect();
        if src.is_empty() || src.len() > MAX_SRC || all.len() > MAX_FILES || !src.iter().any(|(s, _)| *s != 'A') {
            return None;
        }
        let first = body.lines().map(str::trim).find(|l| !l.is_empty()).filter(|l| l.len() <= 100 && !l.starts_with(['>', '-', '*', '#', '`', '[', '+', '(']) && !l.contains("://") && !trailer(l) && !subject.contains(l));
        let task = match first {
            Some(l) => format!("{} {l}", subject.trim()),
            None => subject.trim().to_string(),
        };
        Some(C { sha: sha.to_string(), parent: parent.to_string(), task, src, total: all.len() })
    }

    fn toks(s: &str, underscore: bool) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        for w in s.split(|c: char| !(c.is_alphanumeric() || (underscore && c == '_'))) {
            let w = w.to_lowercase();
            if w.chars().count() >= 3 && !STOP.contains(&w.as_str()) && !w.chars().all(|c| c.is_ascii_digit()) && !out.contains(&w) {
                out.push(w);
            }
        }
        out
    }

    fn top10(mut sc: Vec<(f64, &String)>) -> Vec<String> {
        sc.retain(|x| x.0 > 0.0);
        sc.sort_by(|a, b| b.0.total_cmp(&a.0).then_with(|| a.1.cmp(b.1)));
        sc.into_iter().take(10).map(|x| x.1.clone()).collect()
    }

    // (b) task words overlapping whole path segments (split on non-alphanumerics), idf-weighted. No stemming, no camelCase split.
    fn path_rank(files: &[String], task: &str) -> Vec<String> {
        let tw = toks(task, false);
        let sets: Vec<HashSet<String>> = files.iter().map(|p| p.to_lowercase().split(|c: char| !c.is_alphanumeric()).map(String::from).collect()).collect();
        let n = files.len() as f64;
        let idf: Vec<f64> = tw.iter().map(|w| (1.0 + n / sets.iter().filter(|s| s.contains(w)).count().max(1) as f64).ln()).collect();
        top10(files.iter().zip(&sets).map(|(p, s)| (tw.iter().zip(&idf).filter(|(w, _)| s.contains(*w)).map(|x| x.1).sum::<f64>(), p)).collect())
    }

    // (c) whole-word, case-insensitive term counts in file contents; score = sum idf * (1 + ln tf). No stemming, no identifier splitting, no length norm.
    fn grep_rank(root: &str, files: &[String], task: &str) -> Vec<String> {
        let tw = toks(task, true);
        if tw.is_empty() {
            return vec![];
        }
        let idx: HashMap<Vec<u8>, usize> = tw.iter().enumerate().map(|(i, t)| (t.as_bytes().to_vec(), i)).collect();
        let mut tfs: Vec<(usize, Vec<u32>)> = Vec::new();
        for (fi, p) in files.iter().enumerate() {
            let Ok(b) = fs::read(Path::new(root).join(p)) else { continue };
            if b[..b.len().min(8192)].contains(&0) {
                continue;
            }
            let mut c = vec![0u32; tw.len()];
            let (mut i, mut buf) = (0, [0u8; 48]);
            while i < b.len() {
                let wc = |x: u8| x.is_ascii_alphanumeric() || x == b'_' || x >= 128;
                if !wc(b[i]) {
                    i += 1;
                    continue;
                }
                let s = i;
                while i < b.len() && wc(b[i]) {
                    i += 1;
                }
                let n = i - s;
                if (3..=48).contains(&n) {
                    for (d, x) in buf[..n].iter_mut().zip(&b[s..i]) {
                        *d = x.to_ascii_lowercase();
                    }
                    if let Some(&t) = idx.get(&buf[..n]) {
                        c[t] += 1;
                    }
                }
            }
            if c.iter().any(|&x| x > 0) {
                tfs.push((fi, c));
            }
        }
        let n = files.len() as f64;
        let idf: Vec<f64> = (0..tw.len()).map(|t| (1.0 + n / tfs.iter().filter(|x| x.1[t] > 0).count().max(1) as f64).ln()).collect();
        top10(tfs.iter().map(|(fi, c)| (c.iter().zip(&idf).filter(|&(&x, _)| x > 0).map(|(&x, w)| w * (1.0 + (x as f64).ln())).sum::<f64>(), &files[*fi])).collect())
    }

    // Expected metrics of a uniformly random ranking: n files, g relevant.
    fn rand_exp(n: usize, g: usize) -> [f64; 5] {
        let pnone = |m: usize| (0..m).map(|i| ((n as f64 - g as f64 - i as f64).max(0.0)) / (n as f64 - i as f64)).product::<f64>();
        let r = |k: usize| k.min(n) as f64 / n as f64;
        let mrr = (1..=10).map(|k| (pnone(k - 1) - pnone(k)) / k as f64).sum();
        [r(1), r(5), r(10), 1.0 - pnone(5), mrr]
    }

    fn metrics(list: &[String], gt: &HashSet<String>) -> [f64; 5] {
        let rc = |k: usize| list.iter().take(k).filter(|p| gt.contains(*p)).count() as f64 / gt.len() as f64;
        let first = list.iter().take(10).position(|p| gt.contains(p));
        [rc(1), rc(5), rc(10), (rc(5) > 0.0) as u8 as f64, first.map_or(0.0, |i| 1.0 / (i + 1) as f64)]
    }

    struct Task {
        repo: String,
        sha: String,
        parent: String,
        task: String,
        gt: Vec<String>,
        n: usize,
        added: usize,
        lists: [Vec<String>; 3],
        m: [[f64; 5]; 4],
    }

    struct Stats {
        name: String,
        window: usize,
        eligible: usize,
        tried: usize,
        noindex: usize,
        stale: usize,
        ms: [f64; 3],
    }

    fn run_repo(name: &str, root: &str, seed: u64) -> (Vec<Task>, Stats) {
        let log = git(root, &["log", "--no-merges", "--no-renames", "--name-status", "--format=%x01%H%x02%P%x02%an%x02%ae%x02%s%x02%b%x03"]);
        let window = log.matches('\x01').count();
        let mut el: Vec<C> = log.split('\x01').skip(1).filter_map(parse).collect();
        let eligible = el.len();
        Lcg(seed).shuffle(&mut el);
        let mut st = Stats { name: name.to_string(), window, eligible, tried: 0, noindex: 0, stale: 0, ms: [0.0; 3] };
        let mut prev = git(root, &["rev-parse", "HEAD"]).trim().to_string();
        let mut out = Vec::new();
        for c in el {
            if out.len() == N_TASKS {
                break;
            }
            st.tried += 1;
            git(root, &["checkout", "-q", "-f", "--detach", &c.parent]);
            let changed: Vec<String> = git(root, &["diff", "--name-only", "--no-renames", &prev, &c.parent]).lines().map(String::from).collect();
            touch(root, &changed);
            prev = c.parent.clone();
            let files: Vec<String> = with_index(root, |ix, _| ix.files.keys().cloned().collect());
            st.stale += files.iter().filter(|p| !Path::new(root).join(p).exists()).count();
            let have: HashSet<&String> = files.iter().collect();
            let gt: Vec<String> = c.src.iter().filter(|(s, p)| *s != 'A' && have.contains(p)).map(|x| x.1.clone()).collect();
            if gt.is_empty() {
                st.noindex += 1;
                continue;
            }
            let t = Instant::now();
            let a: Vec<String> = relevant(root, &c.task, 10).into_iter().map(|r| r.0).collect();
            st.ms[0] += t.elapsed().as_secs_f64() * 1e3;
            let t = Instant::now();
            let g = grep_rank(root, &files, &c.task);
            st.ms[1] += t.elapsed().as_secs_f64() * 1e3;
            let t = Instant::now();
            let p = path_rank(&files, &c.task);
            st.ms[2] += t.elapsed().as_secs_f64() * 1e3;
            let gs: HashSet<String> = gt.iter().cloned().collect();
            let m = [metrics(&a, &gs), metrics(&g, &gs), metrics(&p, &gs), rand_exp(files.len(), gs.len())];
            let added = c.src.iter().filter(|(s, _)| *s == 'A').count();
            out.push(Task { repo: name.into(), sha: c.sha, parent: c.parent, task: c.task, gt, n: files.len(), added, lists: [a, g, p], m });
            eprintln!("  {name} {}/{N_TASKS} (tried {})", out.len(), st.tried);
        }
        git(root, &["checkout", "-q", "-f", "--detach", &prev]);
        (out, st)
    }

    fn wilson(k: usize, n: usize) -> (f64, f64) {
        let (p, nf, z) = (k as f64 / n as f64, n as f64, 1.96f64);
        let d = 1.0 + z * z / nf;
        let c = (p + z * z / (2.0 * nf)) / d;
        let h = z * (p * (1.0 - p) / nf + z * z / (4.0 * nf * nf)).sqrt() / d;
        ((c - h).max(0.0), (c + h).min(1.0))
    }

    fn mean(v: &[f64]) -> f64 {
        v.iter().sum::<f64>() / v.len().max(1) as f64
    }
    // Percentile bootstrap over tasks (paired when `v` is a per-task difference).
    fn boot(v: &[f64]) -> (f64, f64) {
        if v.is_empty() {
            return (f64::NAN, f64::NAN);
        }
        let mut r = Lcg(99);
        let mut ms: Vec<f64> = (0..BOOT).map(|_| mean(&(0..v.len()).map(|_| v[r.next() as usize % v.len()]).collect::<Vec<_>>())).collect();
        ms.sort_by(|a, b| a.total_cmp(b));
        (ms[BOOT * 25 / 1000], ms[BOOT * 975 / 1000 - 1])
    }

    fn table(o: &mut String, title: &str, ts: &[&Task]) {
        let _ = writeln!(o, "**{title}** (n = {} tasks)\n", ts.len());
        let _ = writeln!(o, "| method | {} |\n|---|{}", COLS.join(" | "), "---|".repeat(5));
        for (mi, name) in NAMES.iter().enumerate() {
            let cells: Vec<String> = (0..5)
                .map(|c| {
                    let v: Vec<f64> = ts.iter().map(|t| t.m[mi][c]).collect();
                    if c == 3 && mi < 3 {
                        let k = v.iter().filter(|x| **x > 0.0).count();
                        let (lo, hi) = wilson(k, v.len());
                        format!("{:.0}% [{:.0}-{:.0}]", k as f64 / v.len() as f64 * 100.0, lo * 100.0, hi * 100.0)
                    } else if mi == 3 {
                        if c == 3 { format!("{:.2}% (exp.)", mean(&v) * 100.0) } else { format!("{:.4} (exp.)", mean(&v)) }
                    } else {
                        let (lo, hi) = boot(&v);
                        format!("{:.2} [{:.2}-{:.2}]", mean(&v), lo, hi)
                    }
                })
                .collect();
            let _ = writeln!(o, "| {name} | {} |", cells.join(" | "));
        }
        o.push('\n');
    }

    pub fn main(out: &str, repos: &str) {
        let list: Vec<(String, String)> = fs::read_to_string(repos).unwrap().lines().filter_map(|l| l.split_once('\t')).map(|(a, b)| (a.to_string(), b.to_string())).collect();
        let (mut all, mut stats) = (Vec::new(), Vec::new());
        for (i, (name, root)) in list.iter().enumerate() {
            eprintln!("{name}: sampling");
            let (t, s) = run_repo(name, root, 0xC0FFEE + i as u64);
            all.extend(t);
            stats.push(s);
        }
        let mut tsv = String::from("repo\tcommit\tparent\tindexed_files\tgt_files\tnew_files_dropped\ttask\tground_truth\trelevant_top10\tgrep_top10\tpath_top10\n");
        for t in &all {
            let _ = writeln!(tsv, "{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}", t.repo, &t.sha[..10], &t.parent[..10], t.n, t.gt.len(), t.added, t.task.replace('\t', " "), t.gt.join(";"), t.lists[0].join(";"), t.lists[1].join(";"), t.lists[2].join(";"));
        }
        fs::write(format!("{out}/commit_tasks.tsv"), tsv).unwrap();

        let mut o = String::new();
        let _ = writeln!(o, "## Per-repo sampling and cost\n");
        let _ = writeln!(o, "| repo | commits in window | eligible | tried | rejected (no ground truth in index) | stale index entries (files gone from disk, summed over tasks) | tasks | mean files indexed | mean ground-truth files | new files dropped from GT | relevant() ms/task | grep ms/task | path ms/task |\n|---|---|---|---|---|---|---|---|---|---|---|---|---|");
        for s in &stats {
            let ts: Vec<&Task> = all.iter().filter(|t| t.repo == s.name).collect();
            let k = ts.len().max(1) as f64;
            let _ = writeln!(
                o,
                "| {} | {} | {} | {} | {} | {} | {} | {:.0} | {:.2} | {} | {:.1} | {:.1} | {:.1} |",
                s.name, s.window, s.eligible, s.tried, s.noindex, s.stale, ts.len(),
                ts.iter().map(|t| t.n as f64).sum::<f64>() / k,
                ts.iter().map(|t| t.gt.len() as f64).sum::<f64>() / k,
                ts.iter().map(|t| t.added).sum::<usize>(),
                s.ms[0] / k, s.ms[1] / k, s.ms[2] / k
            );
        }
        let _ = writeln!(o, "\n## Results\n\nCells: mean over tasks with a 95% percentile-bootstrap interval ({BOOT} resamples over tasks); hit@5 uses a Wilson 95% interval; random is the analytic expectation. All methods rank the same universe (every file the index holds at the parent commit, tests and docs included) and are cut to their top 10.\n");
        let ar: Vec<&Task> = all.iter().collect();
        table(&mut o, "Overall (all repos pooled)", &ar);
        for (name, _) in &list {
            let ts: Vec<&Task> = all.iter().filter(|t| &t.repo == name).collect();
            table(&mut o, name, &ts);
        }
        let _ = writeln!(o, "### Paired differences, overall (per-task, bootstrap 95% interval; positive favours relevant())\n\n| versus | hit@5 diff | MRR@10 diff | recall@10 diff |\n|---|---|---|---|");
        for (mi, name) in NAMES.iter().enumerate().take(3).skip(1) {
            let d = |c: usize| {
                let v: Vec<f64> = all.iter().map(|t| t.m[0][c] - t.m[mi][c]).collect();
                let (lo, hi) = boot(&v);
                format!("{:+.3} [{:+.3} to {:+.3}]", mean(&v), lo, hi)
            };
            let _ = writeln!(o, "| {name} | {} | {} | {} |", d(3), d(4), d(2));
        }
        let _ = writeln!(o, "\n## Failure examples (relevant() found no ground-truth file in its top 10)\n");
        let miss: Vec<&Task> = all.iter().filter(|t| t.m[0][2] == 0.0).collect();
        let _ = writeln!(o, "{} of {} tasks missed entirely ({} for the grep baseline, {} for path words). The first five below take one miss per repo in sampled order, then the next misses.\n", miss.len(), all.len(), all.iter().filter(|t| t.m[1][2] == 0.0).count(), all.iter().filter(|t| t.m[2][2] == 0.0).count());
        let mut pick: Vec<&Task> = Vec::new();
        for (name, _) in &list {
            if let Some(t) = miss.iter().find(|t| &t.repo == name) {
                pick.push(t);
            }
        }
        for t in &miss {
            if pick.len() < 5 && !pick.iter().any(|p| std::ptr::eq(*p, *t)) {
                pick.push(t);
            }
        }
        pick.truncate(5);
        for (i, t) in pick.iter().enumerate() {
            let rank = |l: &Vec<String>| l.iter().position(|p| t.gt.contains(p)).map_or("not in top 10".to_string(), |r| format!("rank {}", r + 1));
            let _ = writeln!(o, "{}. **{}** at `{}` (parent `{}`)\n   - task: `{}`\n   - ground truth: {}\n   - relevant() top 5: {}\n   - grep baseline: {}; path words: {}\n", i + 1, t.repo, &t.sha[..10], &t.parent[..10], t.task, t.gt.iter().map(|p| format!("`{p}`")).collect::<Vec<_>>().join(", "), t.lists[0].iter().take(5).map(|p| format!("`{p}`")).collect::<Vec<_>>().join(", "), rank(&t.lists[1]), rank(&t.lists[2]));
        }
        fs::write(format!("{out}/commits_body.md"), o).unwrap();
    }
}

fn main() {
    let a: Vec<String> = std::env::args().collect();
    cb::main(&a[1], &a[2]);
}
