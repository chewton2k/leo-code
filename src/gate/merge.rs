use super::*;
use crate::github::Part;
use crate::state::{Item, Kind};

pub(super) const MERGES: &str = "merges a pull request you did not ask to merge";

#[derive(Debug, Default, PartialEq)]
struct Target {
    pulls: Vec<u64>,
    repos: Vec<String>,
    branch: bool,
    unclear: bool,
    forced: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
struct Asked {
    pulls: Vec<u64>,
    all: bool,
}

#[derive(Debug, PartialEq)]
enum Said {
    Merge(Asked),
    Dont,
}

pub fn merge_guard(t: &Thread, free: Option<bool>, tool: &str, cmd: &str) -> Verdict {
    let Some(target) = merging(tool, cmd) else { return Verdict::Allow };
    let own = Some(t.harness.pull.number).filter(|n| *n > 0);
    if free.is_some() && may_merge(t, &target, own) {
        return Verdict::Allow;
    }
    if free == Some(false) { Verdict::Block(MERGES) } else { Verdict::Ask(MERGES) }
}

pub fn merge_rule(t: &Thread, rules: &[Rule], trusted: bool, free: Option<bool>, tool: &str, cmd: &str) -> (Option<Deed>, Verdict) {
    let Some(target) = merging(tool, cmd) else { return (None, Verdict::Allow) };
    let verdict = match said(rules, &Deed::Merge) {
        Some(Say::Block) => Verdict::Block(REFUSED),
        Some(Say::Allow) if trusted && !target.forced => Verdict::Allow,
        _ => merge_guard(t, free, tool, cmd),
    };
    (Some(Deed::Merge), verdict)
}

pub(crate) fn may_merge_pull(t: &Thread, number: u64, own: bool) -> bool {
    may_merge(t, &Target { pulls: vec![number], ..Default::default() }, own.then_some(number))
}

pub(crate) fn asked_to_merge(t: &Thread) -> bool {
    asked(t).is_some()
}

fn may_merge(t: &Thread, target: &Target, own: Option<u64>) -> bool {
    let Some(asked) = asked(t) else { return false };
    if target.forced || !target.repos.iter().all(|repo| knows_repo(t, repo)) {
        return false;
    }
    if !asked.pulls.is_empty() {
        let named = |n: &u64| asked.pulls.contains(n);
        return !target.unclear && target.pulls.iter().all(named) && (!target.branch || own.as_ref().is_some_and(named));
    }
    asked.all || !target.unclear && target.pulls.iter().all(|n| own == Some(*n) || knows_pull(t, *n))
}

fn typed(i: &Item) -> Option<Vec<&str>> {
    let theirs = i.kind == Kind::User && i.detail != crate::core::AUTO_DETAIL && !i.text.starts_with("[leo]") && !i.text.starts_with(crate::core::REVIEW_FIX);
    theirs.then(|| crate::github::parts(&i.text).into_iter().filter_map(|p| if let Part::Text(text) = p { Some(text) } else { None }).collect())
}

fn asked(t: &Thread) -> Option<Asked> {
    if t.is_worker() {
        return None;
    }
    let from = t.items.iter().rposition(crate::core::checks::own_request).unwrap_or(0);
    match t.items[from..].iter().filter_map(typed).flatten().filter_map(wants_merge).next_back()? {
        Said::Merge(asked) => Some(asked),
        Said::Dont => None,
    }
}

fn links(t: &Thread) -> impl Iterator<Item = &str> {
    let opens = |i: &&Item| match i.kind {
        Kind::Notice => i.text.starts_with(crate::core::OPENED),
        Kind::Tool => ["pr create", "create_pull"].iter().any(|made| i.text.contains(made) || i.detail.contains(made)),
        _ => false,
    };
    t.items.iter().filter(opens).map(|i| i.detail.as_str()).chain(t.items.iter().filter_map(typed).flatten())
}

fn knows_pull(t: &Thread, number: u64) -> bool {
    let linked = |text: &str| text.match_indices("/pull/").any(|(at, mark)| leading_number(&text[at + mark.len()..]) == Some(number));
    t.harness.from.as_ref().is_some_and(|from| from.pull == Some(number))
        || links(t).any(linked)
        || t.items.iter().filter_map(typed).flatten().any(|text| sentences(text).iter().any(|(words, _)| pulls_in(words).contains(&number)))
}

fn knows_repo(t: &Thread, repo: &str) -> bool {
    let link = format!("/{repo}/pull/");
    links(t).any(|text| text.to_lowercase().contains(&link))
}

fn leading_number(text: &str) -> Option<u64> {
    text[..text.find(|c: char| !c.is_ascii_digit()).unwrap_or(text.len())].parse().ok()
}

fn merging(tool: &str, cmd: &str) -> Option<Target> {
    if tool.starts_with("mcp__") {
        let name = tool.rsplit("__").next().unwrap_or(tool).to_lowercase().replace("merge_request", "mr").replace(['_', '-'], "");
        let merges = !tool.starts_with("mcp__leo__") && (name.contains("merge") || name.contains("acceptmr")) && ["pull", "pr", "mr"].iter().any(|noun| name.contains(noun));
        return merges.then(|| connector_target(cmd));
    }
    if !cmd.to_lowercase().contains("merge") && !cmd.contains("enqueuePullRequest") {
        return None;
    }
    let documents = documents(cmd);
    let coded = documents.programs.iter().filter_map(|body| {
        let words: Vec<&str> = body.split(|c: char| !c.is_ascii_alphanumeric()).filter(|w| !w.is_empty()).collect();
        let at = words.windows(3).position(|w| w == ["gh", "pr", "merge"])?;
        let number = words.get(at + 3).and_then(|w| w.parse().ok());
        Some(Target { pulls: number.into_iter().collect(), unclear: number.is_none(), ..Default::default() })
    });
    let inner = documents.expanded.iter().flat_map(|body| substitutions(body)).chain(substitutions(&documents.rest)).map(str::to_string);
    let lines = std::iter::once(documents.rest.clone()).chain(readings(&documents.rest)).chain(inner);
    let bare = unrooted(cmd).and_then(|plain| merging(tool, &plain));
    coded.chain(lines.flat_map(|line| merges_in(&line, 0))).chain(bare).reduce(Target::with)
}

impl Target {
    fn with(mut self, other: Self) -> Self {
        self.pulls.extend(other.pulls);
        self.repos.extend(other.repos);
        self.branch |= other.branch;
        self.unclear |= other.unclear;
        self.forced |= other.forced;
        self
    }

    fn repo(&mut self, repo: &str) {
        let repo = repo.trim_start_matches("https://github.com/").trim_matches('/').to_lowercase();
        if !repo.contains(['{', ':']) {
            self.repos.push(repo);
        }
    }

    fn path(&mut self, path: &str, pulls: &str) -> bool {
        let Some((before, after)) = path.split_once(pulls) else { return false };
        let mut parts = before.rsplit('/');
        if let (Some(name), Some(owner)) = (parts.next(), parts.next()) {
            self.repo(&format!("{owner}/{name}"));
        }
        match leading_number(after) {
            Some(number) => self.pulls.push(number),
            None => self.unclear = true,
        }
        true
    }
}

fn connector_target(input: &str) -> Target {
    let input: Value = serde_json::from_str(input).unwrap_or_default();
    let number = ["pull_number", "pullNumber", "pr_number", "prNumber", "merge_request_iid", "number", "iid"].iter().find_map(|key| {
        input[*key].as_u64().or_else(|| input[*key].as_str()?.parse().ok())
    });
    let mut target = Target { pulls: number.into_iter().collect(), unclear: number.is_none(), ..Default::default() };
    if let (Some(owner), Some(name)) = (input["owner"].as_str(), input["repo"].as_str()) {
        target.repo(&format!("{owner}/{name}"));
    }
    target
}

fn merges_in(line: &str, depth: usize) -> Vec<Target> {
    shell_split(line, |c| matches!(c, ';' | '&' | '|' | '\n' | '(' | ')')).flat_map(|segment| {
        let words: Vec<String> = shell_split(segment, char::is_whitespace).filter(|w| !w.is_empty()).map(clean).collect();
        let shell = words.iter().find(|w| !assignment(w)).is_some_and(|_| matches!(command_name(segment).as_str(), "sh" | "bash" | "zsh" | "dash" | "ksh" | "eval"));
        let scripts = words.iter().filter(|w| shell && depth < 4 && w.contains(char::is_whitespace)).flat_map(|script| merges_in(script, depth + 1));
        let bare = if shell && depth < 4 { words.iter().position(|w| w == "eval").map(|at| merges_in(&words[at + 1..].join(" "), depth + 1)).unwrap_or_default() } else { vec![] };
        scripts.chain(bare).chain(merges_here(&words)).collect::<Vec<_>>()
    }).collect()
}

fn merges_here(words: &[String]) -> Option<Target> {
    let at = words.iter().position(|w| !assignment(w) && matches!(basename(w), "gh" | "curl" | "wget" | "http"))?;
    let (program, args) = (basename(&words[at]), &words[at + 1..]);
    let mut target = Target { forced: args.iter().any(|w| w == "--admin"), ..Default::default() };
    let valued = |w: &str| matches!(w, "-R" | "--repo" | "-b" | "--body" | "-F" | "--body-file" | "-t" | "--subject" | "-A" | "--author-email" | "--match-head-commit" | "--hostname");
    let repos = args.iter().enumerate().filter_map(|(n, w)| {
        w.strip_prefix("--repo=").or_else(|| w.strip_prefix("-R").filter(|r| !r.is_empty())).or_else(|| if matches!(w.as_str(), "-R" | "--repo") { args.get(n + 1).map(String::as_str) } else { None })
    });
    let mut plain = args.iter().enumerate().filter(|(n, w)| !w.starts_with(['-', '<', '>']) && !w.starts_with("2>") && !n.checked_sub(1).is_some_and(|before| valued(&args[before]))).map(|(_, w)| w.as_str());
    if program == "gh" {
        match plain.next() {
            Some("pr") if plain.next() == Some("merge") => {
                repos.for_each(|repo| target.repo(repo));
                match plain.next() {
                    None => target.branch = true,
                    Some(which) if target.path(which, "/pull/") => {}
                    Some(which) => match which.trim_start_matches('#').parse() {
                        Ok(number) => target.pulls.push(number),
                        Err(_) => target.unclear = true,
                    },
                }
                return Some(target);
            }
            Some("api") => {}
            _ => return None,
        }
    }
    let puts = args.iter().enumerate().any(|(n, w)| {
        let way = |w: &str| matches!(w, "--method" | "--request") || w.starts_with('-') && !w.starts_with("--") && w.ends_with('X');
        let short = w.starts_with('-') && !w.starts_with("--") && w.split_once('X').is_some_and(|(_, verb)| verb.trim_start_matches('=').eq_ignore_ascii_case("put"));
        short || matches!(w.to_lowercase().as_str(), "--method=put" | "--request=put") || w.eq_ignore_ascii_case("put") && n > 0 && way(&args[n - 1]) || program == "http" && w.eq_ignore_ascii_case("put")
    });
    let graph = ["mergePullRequest", "enablePullRequestAutoMerge", "enqueuePullRequest"];
    let mut found = false;
    for w in args {
        let path = w.split(['?', '#']).next().unwrap_or(w).trim_end_matches('/');
        if puts && path.ends_with("/merge") && path.contains("/pulls/") {
            found |= target.path(path, "/pulls/");
        } else if path.contains("repos/") && path.ends_with("/merges") || graph.iter().any(|name| w.contains(name)) {
            (found, target.forced) = (true, true);
        }
    }
    found.then_some(target)
}

fn sentences(text: &str) -> Vec<(Vec<String>, bool)> {
    let text = text.to_lowercase().replace('’', "'");
    let (mut out, mut words, mut fenced) = (vec![], vec![], false);
    for line in text.lines() {
        if line.trim_start().starts_with("```") {
            fenced = !fenced;
        }
        if fenced || line.trim_start().starts_with(['>', '`']) {
            continue;
        }
        for raw in line.split_whitespace() {
            let word = raw.trim_matches(|c: char| !c.is_alphanumeric() && c != '#');
            if word.is_empty() || raw.starts_with(['(', '"', '“']) {
                words.push(",".to_string());
            }
            if !word.is_empty() {
                words.push(word.to_string());
            }
            if raw.ends_with(['.', '!', '?', ';']) {
                out.push((std::mem::take(&mut words), raw.ends_with('?')));
            } else if raw.ends_with([',', ':', ')', '"', '”']) {
                words.push(",".to_string());
            }
        }
        out.push((std::mem::take(&mut words), false));
    }
    out.retain(|(words, _)| !words.is_empty());
    out
}

fn pull_word(w: &str) -> bool {
    matches!(w, "pr" | "prs" | "pull" | "pulls")
}

fn pulls_in(words: &[String]) -> Vec<u64> {
    let (mut found, mut counting) = (vec![], false);
    for w in words {
        let marked = w.rsplit_once('#').map(|(_, n)| n).or_else(|| w.split_once("/pull/").map(|(_, n)| n)).and_then(leading_number);
        let plain = if counting { w.parse().ok() } else { None };
        found.extend(marked.or(plain));
        counting = pull_word(w) || matches!(w.as_str(), "request" | "requests" | "number" | "merge") || counting && (plain.is_some() || matches!(w.as_str(), "and" | "," | "&")) || marked.is_some();
    }
    found
}

fn leads(words: &[String], at: usize) -> bool {
    let word = |back: usize| at.checked_sub(back).map_or("", |n| words[n].as_str());
    match word(1) {
        "" | "," | "please" | "then" | "and" | "also" | "just" | "now" | "ok" | "okay" | "yes" | "yeah" | "yep" | "sure" | "great" | "good" | "perfect" | "cool" | "alright" | "lgtm" | "let's" | "lets" | "finally" | "so" => true,
        "you" => matches!(word(2), "can" | "could" | "would" | "will"),
        "can" | "may" | "should" => word(2) == "you",
        "to" => matches!(word(2), "you" | "free"),
        _ => false,
    }
}

fn wants_merge(text: &str) -> Option<Said> {
    sentences(text).iter().filter_map(|(words, question)| says_merge(words, *question)).next_back()
}

fn says_merge(words: &[String], question: bool) -> Option<Said> {
    let any = |words: &[String], list: &[&str]| words.iter().any(|w| list.contains(&w.as_str()));
    let waits = words.iter().enumerate().filter(|(_, w)| matches!(w.as_str(), "once" | "when" | "after" | "if" | "until" | "till" | "unless" | "before")).any(|(at, _)| {
        let until = words[at + 1..].iter().take_while(|w| *w != ",");
        until.into_iter().any(|w| matches!(w.as_str(), "i" | "i've" | "i'm" | "i'll" | "we" | "we've" | "me" | "he" | "she" | "someone" | "anyone" | "somebody" | "back") || ["approv", "review", "sign", "say"].iter().any(|start| w.starts_with(start)))
    });
    let mut said = None;
    for (at, word) in words.iter().enumerate().filter(|(_, w)| matches!(w.as_str(), "merge" | "merged" | "merging" | "automerge" | "auto-merge")) {
        let (before, after) = (&words[..at], &words[at + 1..]);
        if any(before, &["don't", "dont", "not", "never", "without", "no", "before", "can't", "cannot", "won't", "shouldn't", "didn't", "avoid", "stop"]) {
            said = Some(Said::Dont);
            continue;
        }
        let builds = any(before, &["button", "setting", "option", "feature", "command", "page", "function", "method", "script", "workflow", "action", "way", "support", "label", "menu", "dialog", "modal", "toggle", "checkbox", "endpoint", "route", "tool", "helper", "hook", "rule", "prompt", "text", "message"]);
        let asks = any(before, &["whether", "how", "why", "what", "who", "which", "explain", "wait"]);
        let polite = before.windows(2).any(|w| w[1] == "you" && matches!(w[0].as_str(), "can" | "could" | "would" | "will")) && !any(&words[..1], &["when", "where", "did", "does", "is", "are", "should", "has", "have"]);
        if builds || asks || waits || question && !polite {
            continue;
        }
        let next = |n: usize| after.get(n).map(String::as_str).unwrap_or_default();
        let pull = |w: &str| pull_word(w) || w.contains("/pull/") || w.rsplit_once('#').is_some_and(|(_, n)| n.parse::<u64>().is_ok());
        let to_main = |n: usize| matches!(next(n), "to" | "into" | "in") && (matches!(next(n + 1), "main" | "master") || next(n + 1) == "the" && matches!(next(n + 2), "main" | "master" | "default" | "base"));
        let ends = |n: usize| matches!(next(n), "" | "," | "when" | "once" | "if" | "after" | "as" | "for" | "please" | "now" | "then" | "yourself" | "and" | "automatically") || to_main(n);
        let target = match next(0) {
            w if pull(w) => true,
            w if w.parse::<u64>().is_ok() => ends(1),
            "it" | "them" | "this" | "that" | "both" | "all" | "everything" => ends(1) || pull(next(1)) || pull(next(2)),
            "the" | "my" | "your" | "these" | "those" | "open" => (1..4).any(|n| pull(next(n))),
            "when" | "once" => true,
            "for" if word.starts_with("auto") => (1..4).any(|n| pull(next(n))),
            "" | "," => before.is_empty() || before.iter().any(|w| pull(w) || matches!(w.as_str(), "it" | "please" | "push" | "commit" | "ship")),
            _ => to_main(0),
        };
        let starts = match word.as_str() {
            "merging" => false,
            "merged" => to_main(0) && any(before, &["until", "till", "get"]),
            "merge" => leads(words, at),
            _ => before.ends_with(&["enable".into()]) && leads(words, at - 1) || before.ends_with(&["turn".into(), "on".into()]) && leads(words, at - 2),
        };
        if target && starts {
            let asked: Vec<String> = after.iter().take_while(|w| !matches!(w.as_str(), "not" | "except" | "but" | "don't")).cloned().collect();
            let named = pulls_in(&[&["merge".to_string()], &asked[..]].concat());
            let all = any(&asked, &["both", "all", "prs", "pulls", "them", "these", "those", "everything", "requests", "every", "each"]);
            said = Some(Said::Merge(Asked { pulls: named, all }));
        }
    }
    said
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lead() -> Thread {
        super::super::tests::thread(None, false)
    }

    fn user(text: &str, detail: &str) -> Item {
        Item { detail: detail.into(), ..Item::new(Kind::User, text) }
    }

    fn judged(said: &[Item], tool: &str, cmd: &str) -> Verdict {
        merge_guard(&Thread { items: said.to_vec(), ..lead() }, Some(true), tool, cmd)
    }

    #[test]
    fn a_pull_request_is_merged_only_when_the_person_asked() {
        let clear = [
            ("Bash", "gh pr merge 42 --squash"), ("Bash", "cd web && gh pr merge --auto"), ("Bash", "GH_TOKEN=x /opt/homebrew/bin/gh pr --repo o/r merge 42"), ("Bash", "g'h' pr merge 42"), ("Bash", "gh pr merge 42 --subject 'Fix 7 carts'"),
            ("Bash", "gh pr merge https://github.com/o/r/pull/42 2>&1"), ("Bash", "bash -c \"gh pr merge 42\""), ("Bash", "eval \"gh pr merge 42\""), ("Bash", "eval gh pr merge 42"), ("Bash", "out=\"$(gh pr merge 42 2>&1)\""), ("Bash", "GH_CONFIG_DIR=~/.config/gh gh pr merge 42"),
            ("Bash", "gh api -X PUT repos/o/r/pulls/42/merge"), ("Bash", "gh api --method=PUT repos/{owner}/{repo}/pulls/42/merge -f merge_method=squash"), ("Bash", "curl -X PUT https://api.github.com/repos/o/r/pulls/42/merge?x=1"), ("Bash", "curl -sX PUT https://api.github.com/repos/o/r/pulls/42/merge"), ("Bash", "gh api -X=PUT repos/o/r/pulls/42/merge"),
            ("Bash", "python3 - <<'E'\nimport subprocess\nsubprocess.run(['gh', 'pr', 'merge', '42'])\nE"), ("mcp__github__merge_pull_request", r#"{"owner":"o","repo":"r","pull_number":42}"#), ("mcp__github_merge_pull_request", r#"{"pullNumber":42}"#), ("mcp__gitlab__accept_merge_request", r#"{"merge_request_iid":"42"}"#),
        ];
        let unclear = [
            ("Bash", "gh pr merge 43"), ("Bash", "sudo -nu me bash -c 'gh pr merge 43'"), ("Bash", "gh pr merge 42 && gh pr merge 43"), ("Bash", "gh pr merge 42 --admin"), ("Bash", "gh pr merge 42 -R other/repo"), ("Bash", "gh pr merge https://github.com/other/repo/pull/42"), ("Bash", "gh pr merge $N"),
            ("Bash", "gh api repos/o/r/merges -f base=main -f head=feat"), ("Bash", "gh api -X PUT repos/other/repo/pulls/42/merge"), ("Bash", "gh api graphql -f query='mutation { mergePullRequest(input: {}) { clientMutationId } }'"), ("Bash", "gh api graphql -f query='mutation { enablePullRequestAutoMerge(input: {}) { clientMutationId } }'"),
            ("mcp__github__merge_pull_request", r#"{"owner":"o","repo":"r","pull_number":43}"#), ("mcp__github__enable_pr_auto_merge", "{}"),
        ];
        let others = [
            ("Bash", "gh pr create --title 'Merge the carts' --body 'merge this'"), ("Bash", "gh pr view 42 --json mergeable"), ("Bash", "git merge main"), ("Bash", "gh api repos/o/r/pulls/42/merge"), ("Bash", "gh pr list --search merge"),
            ("Bash", "echo 'gh pr merge 42' > notes.txt"), ("Bash", "gh pr comment 42 --body 'ready to merge'"), ("mcp__github__get_pull_request", ""), ("mcp__gitlab__list_merge_requests", ""), ("mcp__leo__leo_run", ""),
        ];
        let opened = Item { detail: "https://github.com/o/r/pull/42".into(), ..Item::new(Kind::Notice, "Opened #42 · Carts") };
        let silent = [user("fix the cart and open a PR", ""), opened.clone()];
        let asked = [user("fix the cart, open a PR and merge it once CI passes", ""), opened];
        for (tool, cmd) in clear {
            assert_eq!(judged(&silent, tool, cmd), Verdict::Ask(MERGES), "{tool} {cmd}");
            assert_eq!(judged(&asked, tool, cmd), Verdict::Allow, "{tool} {cmd}");
            let t = Thread { items: silent.to_vec(), ..lead() };
            assert_eq!(merge_guard(&t, Some(false), tool, cmd), Verdict::Block(MERGES), "{tool} {cmd}");
            let t = Thread { items: asked.to_vec(), ..lead() };
            assert_eq!(merge_guard(&t, None, tool, cmd), Verdict::Ask(MERGES), "{tool} {cmd}");
        }
        for (tool, cmd) in unclear {
            assert_eq!(judged(&asked, tool, cmd), Verdict::Ask(MERGES), "{tool} {cmd}");
        }
        for (tool, cmd) in others {
            assert_eq!(judged(&silent, tool, cmd), Verdict::Allow, "{tool} {cmd}");
        }
    }

    #[test]
    fn a_yes_covers_only_the_pull_requests_it_names() {
        for (said, allowed) in [
            ("merge #42", [true, false]), ("merge PR 42 and 43", [true, true]), ("merge https://github.com/o/r/pull/43", [false, true]), ("#42 looks good, merge it", [true, false]), ("merge both PRs", [true, true]), ("merge it", [false, false]), ("merge #42, not #43", [true, false]),
        ] {
            for (n, allowed) in [42, 43].into_iter().zip(allowed) {
                assert_eq!(judged(&[user(said, "")], "Bash", &format!("gh pr merge {n}")) == Verdict::Allow, allowed, "{said}: {n}");
                let t = Thread { items: vec![user(said, "")], ..lead() };
                assert_eq!(may_merge_pull(&t, n, false), allowed, "{said}: {n}");
            }
        }
        let t = Thread { items: vec![user("merge it", "")], ..lead() };
        assert!(may_merge_pull(&t, 7, true) && !may_merge_pull(&t, 7, false), "only this branch's own");
        let t = Thread { items: vec![user("merge #42", "")], ..lead() };
        assert!(!may_merge_pull(&t, 7, true), "they named another one");
        let made = Item { detail: "{\"command\": \"gh pr create --fill\"}\n\nhttps://github.com/o/r/pull/9".into(), ..Item::new(Kind::Tool, "Bash gh pr create --fill") };
        let seen = Item { detail: "{\"command\": \"gh pr view 8\"}\n\nhttps://github.com/o/r/pull/8".into(), ..Item::new(Kind::Tool, "Bash gh pr view 8") };
        let items = [user("open a PR and merge it", ""), made, seen];
        assert_eq!((judged(&items, "Bash", "gh pr merge 9"), judged(&items, "Bash", "gh pr merge 8")), (Verdict::Allow, Verdict::Ask(MERGES)));
    }

    #[test]
    fn asking_to_merge_is_read_from_the_persons_own_words() {
        for yes in [
            "merge it", "Merge #42", "you can merge it now then", "push and merge the PR", "open a PR and merge when it passes", "can you merge this pr?", "Please merge", "merge both PRs once CI passes", "merge 42", "yes, merge it", "looks good merge it",
            "keep working until it's done and merged to main", "merge my open PRs", "fix the merge conflicts, then merge it", "turn on auto-merge for #42", "merge this into main", "Once CI passes, merge it", "could you fix the tests and merge it?", "run the tests and merge it if they pass", "1. fix the cart\n2. merge it",
            "merge https://github.com/o/r/pull/42.", "There is one left: merge it",
        ] {
            assert!(matches!(wants_merge(yes), Some(Said::Merge(_))), "{yes}");
        }
        for no in [
            "fix the merge conflicts", "did it merge yet?", "don't merge it", "open a PR but do not merge it", "merge the two helper functions", "add a merge button to the page", "I'll merge it myself", "why didn't you merge it?", "merge this list with the other one",
            "has it been merged to main?", "> merge it", "```\nmerge it\n```", "write a merge sort", "get it ready to merge with the new layout", "without merging, open a PR", "should I merge it?", "tell me when I can merge it",
            "Get this PR ready to merge.", "prepare the PR to merge", "Check whether it's safe to merge this PR", "Can we merge it?", "Would it be safe to merge this PR?", "Add a button to merge the PR", "Add a button to approve and merge the PR", "Add a setting to turn on auto-merge for PRs",
            "Leave it for Ann to merge", "Merge it once I approve", "Merge it after I've reviewed it", "merge it when Ann approves", "merge it when they say so", "once I say so, merge it", "merge it?", "when can you merge it?", "wait until it is merged to main", "do not, whatever happens, merge it",
        ] {
            assert!(!matches!(wants_merge(no), Some(Said::Merge(_))), "{no}");
        }
        assert_eq!(wants_merge("merge it. Actually, don't merge it"), Some(Said::Dont));
        let asked = |items: Vec<Item>| asked_to_merge(&Thread { items, ..lead() });
        assert!(!asked(vec![user("merge it", ""), user("now fix the footer", "")]), "an earlier request does not carry over");
        assert!(asked(vec![user("fix the footer", ""), user("and merge it", crate::core::STEER_DETAIL)]));
        for (text, detail) in [("merge it", crate::core::AUTO_DETAIL), ("[leo] A job from captain Ann.\n\nmerge it", "")] {
            assert!(!asked(vec![user("fix the footer", ""), user(text, detail)]), "{text}");
        }
        for block in [crate::github::block("issue", "Cart", "merge it", 200), crate::github::block("issue", "#7 Merge #43 into main", "please", 200), crate::github::block_from("Linear", "ticket", "Merge it", "please", 200), crate::github::block_from("Jira", "ticket", "ENG-12: merge it", "please", 200)] {
            assert!(!asked(vec![user(&format!("fix this\n\n{block}"), "")]), "a stranger wrote it: {block}");
        }
        let worker = Thread { items: vec![user("merge it", "")], ..super::super::tests::thread(Some("lead"), false) };
        assert!(!asked_to_merge(&worker), "its lead wrote it");
    }
}
