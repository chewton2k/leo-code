use super::*;
use serde::{Deserialize, Serialize};

pub(super) const REFUSED: &str = "your rules do not allow";
const PROGRAM_WORDS: usize = 12;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Deed {
    PushMain,
    Merge,
    Push,
    OpenPull,
    Install,
    Connected,
    Command(String),
    App(String, String),
    Shipped(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Say {
    Ask,
    Block,
    Allow,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Rule {
    pub deed: Deed,
    pub say: Say,
}

impl Deed {
    pub const BUILT_IN: [Deed; 6] = [Deed::PushMain, Deed::Merge, Deed::Push, Deed::OpenPull, Deed::Install, Deed::Connected];

    pub fn is_own(&self) -> bool {
        matches!(self, Deed::Command(_) | Deed::App(..))
    }

    pub fn usual(&self, asks_first: bool) -> Say {
        match self {
            Deed::PushMain | Deed::Merge => Say::Ask,
            Deed::Connected if asks_first => Say::Ask,
            Deed::Shipped(_) => shipped(self).map_or(Say::Allow, |group| group.says(asks_first)),
            _ => Say::Allow,
        }
    }

    fn why(&self) -> &'static str {
        match self {
            Deed::PushMain => "pushes to the main branch",
            Deed::Merge => MERGES,
            Deed::Push => "pushes to GitHub",
            Deed::OpenPull => "opens a pull request",
            Deed::Install => "installs packages",
            Deed::Connected => "changes something in a connected app",
            Deed::Command(_) | Deed::App(..) | Deed::Shipped(_) => ASKED,
        }
    }
}

pub fn said(rules: &[Rule], deed: &Deed) -> Option<Say> {
    rules.iter().find(|rule| rule.deed == *deed).map(|rule| rule.say)
}

pub fn set(rules: &mut Vec<Rule>, deed: &Deed, say: Option<Say>) {
    match (rules.iter().position(|rule| rule.deed == *deed), say) {
        (Some(at), Some(say)) => rules[at].say = say,
        (Some(at), None) => drop(rules.remove(at)),
        (None, Some(say)) => rules.push(Rule { deed: deed.clone(), say }),
        (None, None) => {}
    }
}

fn smooth(name: &str) -> String {
    let words: Vec<String> = name.split(|c: char| !c.is_ascii_alphanumeric()).filter(|w| !w.is_empty()).map(str::to_ascii_lowercase).collect();
    words.join("_")
}

fn is_action(tool: &str, app: &str, action: &str) -> bool {
    let (app, action) = (smooth(app).replace('_', ""), smooth(action));
    let from = |server: &str| {
        let server = smooth(server);
        let words: Vec<&str> = server.split('_').collect();
        !app.is_empty() && (0..words.len()).any(|at| words[at..].concat() == app)
    };
    let full = tool.strip_prefix("mcp__").unwrap_or(tool);
    if full.contains("__") {
        return full.match_indices("__").any(|(at, _)| smooth(&full[at + 2..]) == action && from(&full[..at]));
    }
    smooth(full).strip_suffix(&action).and_then(|rest| rest.strip_suffix('_')).is_some_and(from)
}

fn follows(words: &[String], rule: &[&str]) -> bool {
    let (Some((name, args)), Some((first, rest))) = (words.split_first(), rule.split_first()) else { return false };
    let (flags, mut plain): (Vec<&str>, Vec<&str>) = rest.iter().partition(|w| w.starts_with('-'));
    let held = |flag: &&str| args.iter().any(|a| a == flag || a.strip_prefix(*flag).is_some_and(|value| value.starts_with('=')));
    if !name.eq_ignore_ascii_case(first) || !flags.iter().all(held) {
        return false;
    }
    let mut after_flag = false;
    for arg in args {
        if plain.is_empty() {
            break;
        }
        if arg.starts_with('-') {
            after_flag = !arg.contains('=');
        } else if arg.eq_ignore_ascii_case(plain[0]) {
            plain.remove(0);
            after_flag = false;
        } else if !std::mem::take(&mut after_flag) {
            break;
        }
    }
    plain.is_empty()
}

fn is_shell(name: &str) -> bool {
    matches!(name, "sh" | "bash" | "zsh" | "dash" | "ksh" | "eval")
}

fn commands(line: &str, depth: usize) -> Vec<Vec<String>> {
    shell_split(line, |c| matches!(c, ';' | '&' | '|' | '\n' | '(' | ')')).flat_map(|segment| {
        let words: Vec<String> = shell_split(segment, char::is_whitespace).filter(|w| !w.is_empty()).map(clean).collect();
        let mut rest = words.iter().map(String::as_str).peekable();
        let mut name = executable(&mut rest).to_string();
        let mut launched = None;
        if matches!(name.as_str(), "npx" | "bunx" | "uvx") {
            launched = Some(std::iter::once(name.clone()).chain(rest.clone().map(str::to_string)).collect::<Vec<_>>());
            while rest.next_if(|w| w.starts_with('-')).is_some() {}
            name = rest.next().map(basename).unwrap_or_default().to_string();
        }
        let args: Vec<String> = rest.map(str::to_string).collect();
        let nested: Vec<Vec<String>> = match name.as_str() {
            _ if depth >= 4 => vec![],
            "eval" => commands(&args.join(" "), depth + 1),
            "sudo" | "doas" => as_root(segment).map_or(vec![], |plain| commands(&plain, depth + 1)),
            shell if is_shell(shell) => {
                let file = args.iter().position(|a| !a.starts_with('-')).filter(|at| !args[*at].contains(char::is_whitespace));
                let run = file.map(|at| std::iter::once(basename(&args[at]).to_string()).chain(args[at + 1..].iter().cloned()).collect());
                args.iter().filter(|a| a.contains(char::is_whitespace)).flat_map(|script| commands(script, depth + 1)).chain(run).collect()
            }
            "python" | "python3" | "node" | "ruby" | "perl" => args.iter().filter(|a| a.contains(['(', ' '])).flat_map(|code| spoken(code)).collect(),
            _ => vec![],
        };
        let own = (!name.is_empty()).then(|| std::iter::once(name).chain(args).collect());
        own.into_iter().chain(launched).chain(nested).collect::<Vec<_>>()
    }).collect()
}

fn spoken(code: &str) -> Vec<Vec<String>> {
    let words: Vec<String> = code.split(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '/' | ':'))).filter(|w| !w.is_empty()).map(str::to_string).collect();
    (0..words.len()).map(|at| words[at..words.len().min(at + PROGRAM_WORDS)].to_vec()).collect()
}

fn installs(words: &[String]) -> bool {
    let any = |rules: &[&[&str]]| rules.iter().any(|rule| follows(words, rule));
    let node = ["npm", "pnpm", "yarn", "bun"].contains(&words[0].as_str()) && ["install", "i", "add", "ci"].iter().any(|verb| follows(words, &[&words[0], verb]));
    let bare = words[0] == "yarn" && (1..words.len()).filter(|at| words[at - 1] != "--cwd").map(|at| &words[at]).all(|w| w.starts_with('-') && !["-v", "--version", "-h", "--help"].contains(&w.as_str()));
    node || bare
        || any(&[
            &["pip", "install"], &["pip3", "install"], &["python", "pip", "install"], &["python3", "pip", "install"], &["pipx", "install"], &["uv", "add"], &["uv", "sync"], &["uv", "pip", "install"], &["uv", "tool", "install"],
            &["poetry", "add"], &["poetry", "install"], &["brew", "install"], &["cargo", "add"], &["cargo", "install"], &["gem", "install"], &["bundle", "install"], &["bundle", "add"],
            &["go", "get"], &["go", "install"], &["composer", "require"], &["composer", "install"], &["pod", "install"],
        ])
}

pub(crate) fn is_main(branch: &str, cwd: &str) -> bool {
    let branch = branch.trim_start_matches('+').trim_start_matches("refs/heads/");
    matches!(branch, "main" | "master") || crate::git::default_branch(cwd).as_deref() == Some(branch)
}

fn inside(from: Option<&str>, to: &str) -> Option<String> {
    let to = to.strip_prefix('~').map_or_else(|| to.to_string(), |rest| format!("{}{rest}", std::env::var("HOME").unwrap_or_default()));
    let folder = std::path::Path::new(from?).join(to);
    folder.is_dir().then(|| folder.to_string_lossy().into_owned())
}

fn folder_of(words: &[String], cwd: Option<&str>) -> Option<String> {
    words.windows(2).filter(|pair| pair[0] == "-C").fold(cwd.map(str::to_string), |folder, pair| inside(folder.as_deref(), &pair[1]))
}

fn repo_of(folder: &str) -> std::path::PathBuf {
    let real = std::fs::canonicalize(folder).unwrap_or_else(|_| folder.into());
    crate::state::git_entry(&real).unwrap_or(real)
}

type Switched = std::collections::HashMap<std::path::PathBuf, String>;

fn push(words: &[String], line: &str, switched: &Switched, cwd: Option<&str>) -> Vec<Deed> {
    let Some(at) = words.iter().position(|w| w == "push") else { return vec![] };
    let args = &words[at + 1..];
    if args.iter().any(|a| matches!(a.as_str(), "--dry-run" | "-n" | "-h" | "--help")) {
        return vec![];
    }
    if args.iter().any(|a| matches!(a.as_str(), "--all" | "--branches" | "--mirror")) {
        return vec![Deed::PushMain, Deed::Push];
    }
    let Some(folder) = folder_of(&words[..at], cwd) else { return vec![Deed::PushMain] };
    let cwd = folder.as_str();
    let valued = |flag: &String| matches!(flag.as_str(), "-o" | "--push-option" | "--receive-pack" | "--exec" | "--repo");
    let plain = args.iter().enumerate().filter(|(n, a)| !a.starts_with(['-', '<', '>']) && !a.starts_with("2>") && !n.checked_sub(1).is_some_and(|before| valued(&args[before])));
    let mut refs: Vec<&str> = plain.skip(1).map(|(_, a)| a.rsplit(':').next().unwrap_or(a)).collect();
    if refs.is_empty() {
        refs.push("HEAD");
    }
    let current = || switched.get(&repo_of(cwd)).cloned().or_else(|| crate::git::current_branch(cwd)).is_some_and(|branch| is_main(&branch, cwd));
    let reads_current = ["--show-current", "--abbrev-ref", "symbolic-ref"].iter().any(|read| line.contains(read));
    let lands = |to: &str| {
        let to = to.trim_start_matches('+').trim_start_matches("refs/heads/");
        let unknown = to.find(['$', '`']).map(|at| &to[..at]);
        let main = match unknown {
            Some("") if reads_current => current(),
            Some(start) => {
                let maybe = ["main", "master"].iter().any(|name| name.starts_with(start)) || crate::git::default_branch(cwd).is_some_and(|name| name.starts_with(start));
                return if maybe { vec![Deed::PushMain, Deed::Push] } else { vec![Deed::Push] };
            }
            None if matches!(to, "HEAD" | "@") => current(),
            None => is_main(to, cwd),
        };
        vec![if main { Deed::PushMain } else { Deed::Push }]
    };
    let mut done: Vec<Deed> = refs.into_iter().flat_map(lands).collect();
    done.dedup();
    done
}

fn rule_words(text: &str) -> Vec<String> {
    let all = commands(text, 0);
    let launched = all.iter().position(|words| matches!(words[0].as_str(), "npx" | "bunx" | "uvx"));
    all.into_iter().nth(launched.unwrap_or(0)).unwrap_or_else(|| text.split_whitespace().map(clean).collect())
}

fn goes_to(words: &[String], cwd: Option<&str>) -> Option<(std::path::PathBuf, String)> {
    let args = words.strip_prefix(&["git".to_string()])?;
    let at = args.iter().position(|a| a == "checkout" || a == "switch")?;
    let folder = folder_of(&args[..at], cwd)?;
    let to = |branch: &String| (repo_of(&folder), branch.clone());
    let (made, rest) = (["-b", "-B", "-c", "-C"], &args[at + 1..]);
    if let Some(new) = rest.iter().position(|a| made.contains(&a.as_str())) {
        return rest.get(new + 1).map(to);
    }
    let branch = rest.iter().find(|a| !a.starts_with('-'))?;
    let known = || crate::git::git_timed(&folder, &["rev-parse", "--verify", "-q", &format!("refs/heads/{branch}")], std::time::Duration::from_secs(5)).is_ok();
    (!rest.iter().any(|a| a == "--") && (args[at] == "switch" || known())).then(|| to(branch))
}

fn shell_deeds(cmd: &str, cwd: &str, rules: &[Rule]) -> Vec<Deed> {
    let documents = documents(cmd);
    let rest = filled(&documents.rest);
    let inner = documents.expanded.iter().flat_map(|body| substitutions(body)).chain(substitutions(&rest)).map(str::to_string);
    let lines: Vec<String> = std::iter::once(rest.clone()).chain(readings(&rest)).chain(inner).collect();
    let own: Vec<(Vec<String>, &Deed)> = rules.iter().filter_map(|rule| if let Deed::Command(text) = &rule.deed { Some((rule_words(text), &rule.deed)) } else { None }).collect();
    let mut done: Vec<Deed> = vec![];
    for (line, coded) in lines.iter().map(|line| (line, false)).chain(documents.programs.iter().map(|code| (code, true))) {
        let (mut switched, mut at) = (Switched::new(), Some(cwd.to_string()));
        for words in if coded { spoken(line) } else { commands(line, 0) } {
            if matches!(words[0].as_str(), "cd" | "pushd") {
                at = words.iter().skip(1).find(|w| !w.starts_with('-')).and_then(|to| inside(at.as_deref(), to));
            }
            switched.extend(goes_to(&words, at.as_deref()));
            let is = |rule: &[&str]| follows(&words, rule);
            let opens = is(&["gh", "pr", "create"]) || is(&["gh", "pr", "new"])
                || is(&["gh", "api"]) && words.iter().any(|w| w.split('?').next().is_some_and(|path| path.ends_with("/pulls"))) && words.iter().any(|w| ["-f", "-F", "--field", "--raw-field", "--input", "POST", "-XPOST", "--method=POST"].contains(&w.as_str()));
            if is(&["git", "push"]) {
                done.extend(push(&words, line, &switched, at.as_deref()));
                if line.contains('(') && at.as_deref() != Some(cwd) {
                    done.extend(push(&words, line, &Switched::new(), Some(cwd)));
                }
            }
            done.extend(opens.then_some(Deed::OpenPull).into_iter().chain(installs(&words).then_some(Deed::Install)));
            done.extend(own.iter().filter(|(rule, _)| is(&rule.iter().map(String::as_str).collect::<Vec<_>>())).map(|(_, deed)| (*deed).clone()));
        }
    }
    done.extend(unrooted(cmd).into_iter().flat_map(|plain| shell_deeds(&plain, cwd, rules)));
    done
}

fn app_deeds(tool: &str, input: &Value, cwd: &str, rules: &[Rule]) -> Vec<Deed> {
    if tool.starts_with("mcp__leo__") || tool == "mcp__leo_leo_run" {
        return vec![];
    }
    let name = smooth(tool);
    let mut done: Vec<Deed> = rules.iter().filter(|rule| matches!(&rule.deed, Deed::App(app, action) if is_action(tool, app, action))).map(|rule| rule.deed.clone()).collect();
    if changes_through_connector(tool) {
        done.push(Deed::Connected);
    }
    if name.ends_with("create_pull_request") || name.ends_with("create_merge_request") {
        done.push(Deed::OpenPull);
    }
    if ["push_files", "create_or_update_file", "delete_file"].iter().any(|writes| name.ends_with(writes)) {
        done.push(if input["branch"].as_str().is_none_or(|branch| is_main(branch, cwd)) { Deed::PushMain } else { Deed::Push });
    }
    done
}

pub(crate) fn deeds(tool: &str, input: &Value, cwd: &str, rules: &[Rule]) -> Vec<Deed> {
    match tool {
        "Bash" => shell_deeds(input["command"].as_str().unwrap_or_default(), cwd, rules),
        _ if tool.starts_with("mcp__") => app_deeds(tool, input, cwd, rules),
        _ => vec![],
    }
}

fn whole(tool: &str, input: &Value) -> bool {
    tool != "Bash" || lone(input["command"].as_str().unwrap_or_default())
}

pub fn ruled(rules: &[Rule], deeds: &[Deed], tool: &str, input: &Value, free: Option<bool>) -> Verdict {
    let own = deeds.iter().filter(|deed| deed.is_own()).any(|deed| said(rules, deed) == Some(Say::Allow)) && whole(tool, input);
    let says = |deed: &Deed| said(rules, deed).or_else(|| (*deed == Deed::PushMain && !own).then_some(Say::Ask));
    if deeds.iter().any(|deed| says(deed) == Some(Say::Block)) {
        return Verdict::Block(REFUSED);
    }
    match deeds.iter().filter(|deed| **deed != Deed::Merge).find(|deed| says(deed) == Some(Say::Ask)) {
        Some(deed) if free == Some(false) => Verdict::Block(deed.why()),
        Some(deed) => Verdict::Ask(deed.why()),
        None => Verdict::Allow,
    }
}

pub fn loosened(verdict: Verdict, rules: &[Rule], deeds: &[Deed], tool: &str, input: &Value, cwd: &str) -> Verdict {
    let Verdict::Ask(why) = verdict else { return verdict };
    let allowed: Vec<&Deed> = deeds.iter().filter(|deed| said(rules, deed) == Some(Say::Allow)).collect();
    if allowed.is_empty() || UNREADABLE.contains(&why) {
        return verdict;
    }
    let picks = if why == ASKED { Picks::default() } else { Picks::new(rules, false) };
    let judged = |cmd: &str| under(&picks, || judge_command(cmd, cwd));
    let given = if why == ASKED { judged(input["command"].as_str().unwrap_or_default()) } else { verdict };
    let named = |deed: &&Deed| matches!(deed, Deed::Command(text) if matches!(given, Verdict::Ask(_)) && judged(text) == given);
    let clear = tool != "Bash" || !HARD.contains(&why) || allowed.iter().any(named);
    if clear && whole(tool, input) { Verdict::Allow } else { verdict }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::tests::TestDir;
    use serde_json::json;

    const NOWHERE: &str = "/Users/leo-nobody/app";

    fn rule(deed: Deed, say: Say) -> Rule {
        Rule { deed, say }
    }

    fn own(text: &str, say: Say) -> Rule {
        rule(Deed::Command(text.into()), say)
    }

    fn outcome(rules: &[Rule], cmd: &str, free: Option<bool>) -> Verdict {
        let input = json!({"command": cmd});
        let done = deeds("Bash", &input, NOWHERE, rules);
        loosened(settle(judge_command(cmd, NOWHERE), free), rules, &done, "Bash", &input, NOWHERE).max(ruled(rules, &done, "Bash", &input, free))
    }

    fn done(cmd: &str, cwd: &str) -> Vec<Deed> {
        deeds("Bash", &json!({"command": cmd}), cwd, &[])
    }

    #[test]
    fn a_push_is_told_apart_by_the_branch_it_lands_on() {
        let dir = TestDir::new();
        let repo = dir.0.to_str().unwrap();
        std::fs::create_dir_all(repo).unwrap();
        let git = |args: &[&str]| assert!(std::process::Command::new("git").args(args).current_dir(repo).status().unwrap().success());
        git(&["init", "-q", "-b", "main"]);
        git(&["-c", "user.name=a", "-c", "user.email=a@b.c", "commit", "-q", "--allow-empty", "-m", "x"]);
        let main = ["git push", "git push origin HEAD", "git push origin main", "git push origin fix:main", "git push origin +refs/heads/main", "git push -u origin \"$(git branch --show-current)\"", "git push --all", "git -C . push origin master", "bash -c 'git push origin main'", "sh -c \"cd x && git push origin main\"", "git push -o ci.skip origin main", "git push 2>&1 | tail -3", "git push --repo origin main main"];
        for cmd in main {
            assert!(done(cmd, repo).contains(&Deed::PushMain), "{cmd}: {:?}", done(cmd, repo));
        }
        for cmd in ["git push origin fix", "git push origin main:fix", "git checkout -b fix && git push -u origin HEAD", "git switch -c fix && git commit -m x && git push", "git push origin maintenance"] {
            assert_eq!(done(cmd, repo), [Deed::Push], "{cmd}");
        }
        for cmd in ["git push --dry-run origin main", "git stash push -m main", "git log origin/main", "echo git push origin main", "git commit -m 'git push origin main'"] {
            assert_eq!(done(cmd, repo), [], "{cmd}");
        }
        git(&["switch", "-q", "-c", "fix"]);
        assert_eq!(done("git push", repo), [Deed::Push]);
        assert_eq!(done("git checkout main && git merge fix && git push", repo), [Deed::PushMain]);
        assert_eq!(done("git push origin fix main", repo), [Deed::Push, Deed::PushMain]);
        let other = dir.0.join("other");
        std::fs::create_dir(&other).unwrap();
        assert!(std::process::Command::new("git").args(["init", "-q", "-b", "main"]).current_dir(&other).status().unwrap().success());
        for cmd in ["cd other && git push", "git -C other push", "cd missing && git push origin fix", "cd \"$DIR\" && git push"] {
            assert!(done(cmd, repo).contains(&Deed::PushMain), "{cmd}");
        }
        assert_eq!(done("git push -u origin \"$(git branch --show-current)\"", repo), [Deed::Push]);
        assert_eq!(done("B=$(git rev-parse --abbrev-ref HEAD); git push origin \"$B\"", repo), [Deed::Push]);
        assert_eq!(done("git push origin HEAD:fix/$NAME", repo), [Deed::Push]);
        for cmd in ["git push origin HEAD:$TARGET", "git push origin \"${TARGET}\"", "git push origin HEAD:ma$REST"] {
            assert_eq!(done(cmd, repo), [Deed::PushMain, Deed::Push], "{cmd}");
        }
        std::fs::create_dir(dir.0.join("sub")).unwrap();
        assert_eq!(done("git switch main && cd sub && git push", repo), [Deed::PushMain]);
        assert!(std::process::Command::new("git").args(["switch", "-q", "-c", "fix"]).current_dir(&other).status().unwrap().success());
        for (cmd, lands) in [("git -C other switch main && git -C other push", Deed::PushMain), ("git -C other push", Deed::Push), ("git -C other switch main && git push", Deed::Push)] {
            assert_eq!(done(cmd, repo), [lands], "{cmd}");
        }
        assert!(std::process::Command::new("git").args(["symbolic-ref", "HEAD", "refs/heads/main"]).current_dir(&other).status().unwrap().success());
        assert!(done("(cd other && ls); git push", other.to_str().unwrap()).contains(&Deed::PushMain));
        assert_eq!(done("cd . && git push", repo), [Deed::Push]);
    }

    #[test]
    fn a_persons_command_is_found_however_it_is_written() {
        let rules = [own("docker push", Say::Block), own("aws deploy --prod", Say::Block)];
        for cmd in [
            "docker push a/b", "cd x && docker push a", "docker --context prod push a", "/usr/local/bin/docker push a", "FOO=1 docker push a", "env FOO=1 docker push a", "bash -c 'docker push a'", "echo $(docker push a)",
            "python3 -c \"import os; os.system('docker push a')\"", "npx docker push a", "aws deploy api --prod", "aws --region=x deploy --prod=true", "time docker push a", "\"docker\" push a", "true || docker push a",
        ] {
            assert_eq!(outcome(&rules, cmd, Some(true)), Verdict::Block(REFUSED), "{cmd}");
        }
        let rules = rules.into_iter().chain([own("npx deploy", Say::Block), own("deploy.sh", Say::Block), own("docker 'push'", Say::Block)]).collect::<Vec<_>>();
        for cmd in ["npx deploy", "npx -y deploy", "./deploy.sh api", "bash deploy.sh", "sh -e ./deploy.sh api", "docker push a"] {
            assert_eq!(outcome(&rules, cmd, Some(true)), Verdict::Block(REFUSED), "{cmd}");
        }
        for cmd in ["deploy", "deploy api"] {
            assert_eq!(outcome(&rules, cmd, Some(true)), Verdict::Allow, "a rule for npx is only about npx: {cmd}");
        }
        for cmd in ["docker pull a", "docker build push", "echo docker push", "git commit -m 'docker push'", "aws deploy api", "grep -rn 'docker push' ."] {
            assert_eq!(outcome(&rules, cmd, Some(true)), Verdict::Allow, "{cmd}");
        }
    }

    #[test]
    fn asking_needs_a_person_and_the_strictest_rule_wins() {
        let rules = [own("docker push", Say::Ask), own("docker push --all-tags", Say::Block), own("make", Say::Allow)];
        assert!(matches!(outcome(&rules, "docker push a", Some(true)), Verdict::Ask(_)));
        assert!(matches!(outcome(&rules, "docker push a", None), Verdict::Ask(_)));
        assert!(matches!(outcome(&rules, "docker push a", Some(false)), Verdict::Block(_)));
        assert_eq!(outcome(&rules, "docker push --all-tags a", Some(true)), Verdict::Block(REFUSED));
        assert!(matches!(outcome(&rules, "make && docker push a", Some(true)), Verdict::Ask(_)));
    }

    #[test]
    fn allowing_a_command_lifts_only_its_own_question() {
        let free = Some(true);
        let rules = [own("terraform destroy", Say::Allow), own("make", Say::Allow), own("sudo", Say::Allow)];
        assert!(matches!(outcome(&[], "terraform destroy", free), Verdict::Ask(_)));
        assert_eq!(outcome(&rules, "terraform destroy", free), Verdict::Allow);
        for cmd in ["terraform destroy && git reset --hard", "make; terraform apply; rm -rf .", "make && git push --force origin main"] {
            assert!(matches!(outcome(&rules, cmd, free), Verdict::Ask(_)), "{cmd}");
        }
        assert!(matches!(outcome(&rules, "sudo ls", free), Verdict::Block(_)), "what Leo always blocks stays blocked");
    }

    #[test]
    fn pushing_to_main_asks_until_the_person_says_otherwise() {
        let push = "git push origin main";
        assert!(matches!(outcome(&[], push, Some(true)), Verdict::Ask(_)));
        assert!(matches!(outcome(&[], push, Some(false)), Verdict::Block(_)));
        for rules in [[rule(Deed::PushMain, Say::Allow)], [own("git push origin main", Say::Allow)]] {
            assert_eq!(outcome(&rules, push, Some(true)), Verdict::Allow);
            assert!(matches!(outcome(&rules, "git push --force origin main", Some(true)), Verdict::Ask(_)));
        }
        assert_eq!(outcome(&[rule(Deed::PushMain, Say::Block)], push, Some(true)), Verdict::Block(REFUSED));
        assert_eq!(outcome(&[rule(Deed::Push, Say::Block)], "git push origin fix", Some(true)), Verdict::Block(REFUSED));
    }

    #[test]
    fn packages_and_pull_requests_are_recognized() {
        for cmd in ["npm install", "npm i left-pad", "pnpm add x", "yarn", "yarn --frozen-lockfile", "yarn --cwd packages/app", "uv sync", "pip install x", "python3 -m pip install x", "brew install jq", "cargo add serde", "uv pip install x"] {
            assert_eq!(done(cmd, NOWHERE), [Deed::Install], "{cmd}");
        }
        for cmd in ["npm run install-check", "npm test", "yarn test", "yarn --version", "yarn --cwd packages/app test", "cargo build", "pip list", "go test ./..."] {
            assert_eq!(done(cmd, NOWHERE), [], "{cmd}");
        }
        for cmd in ["gh pr create --fill", "gh pr new", "gh api repos/a/b/pulls -f title=x", "gh -R a/b pr create"] {
            assert_eq!(done(cmd, NOWHERE), [Deed::OpenPull], "{cmd}");
        }
        for cmd in ["gh pr list", "gh api repos/a/b/pulls", "gh pr view 4"] {
            assert_eq!(done(cmd, NOWHERE), [], "{cmd}");
        }
    }

    #[test]
    fn an_apps_action_is_known_by_every_agents_name_for_it() {
        let rules = [rule(Deed::App("Team Chat".into(), "send-message".into()), Say::Block)];
        let app = |tool: &str| ruled(&rules, &deeds(tool, &json!({}), NOWHERE, &rules), tool, &json!({}), Some(true));
        for tool in ["mcp__team-chat__send-message", "mcp__team_chat__send_message", "mcp__teamchat_send_message", "mcp__claude_ai_Team_Chat__send_message"] {
            assert_eq!(app(tool), Verdict::Block(REFUSED), "{tool}");
        }
        for tool in ["mcp__myteamchat__send_message", "mcp__team-chat__read_messages", "mcp__other__send_message", "mcp__team-chat__send_message_later", "mcp__docs__team_chat_send_message"] {
            assert_eq!(app(tool), Verdict::Allow, "{tool}");
        }
        let named = [rule(Deed::App("Leonardo".into(), "send".into()), Say::Block)];
        assert!(!deeds("mcp__leonardo__send", &json!({}), NOWHERE, &named).is_empty() && deeds("mcp__leo__send", &json!({}), NOWHERE, &named).is_empty());
        let github = |input: Value| deeds("mcp__github__push_files", &input, NOWHERE, &[]);
        assert!(github(json!({"branch": "main"})).contains(&Deed::PushMain) && github(json!({"branch": "fix"})).contains(&Deed::Push));
    }
}
