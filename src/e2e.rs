//! Real-provider checks. They spend a few cheap tokens, so they only run on request:
//! `cargo test e2e -- --ignored --test-threads=1`

use crate::core::{Core, Severity};
use crate::state::*;
use crate::store::Store;
use serde_json::json;
use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

struct Env {
    core: Arc<Core>,
    project: String,
    dirs: Vec<std::path::PathBuf>,
}

impl Drop for Env {
    fn drop(&mut self) {
        self.core.shutdown();
        for d in &self.dirs {
            let _ = std::fs::remove_dir_all(d);
        }
    }
}

fn env() -> Env {
    let data = std::env::temp_dir().join(format!("leo-e2e-data-{}", uuid::Uuid::new_v4()));
    let repo = std::env::temp_dir().join(format!("leo-e2e-repo-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&repo).unwrap();
    std::process::Command::new("git").args(["init", "-q"]).current_dir(&repo).status().unwrap();
    let core = Core::new(Store::open(data.clone()), || {});
    core.update(|st| st.settings.task_routing = true);
    crate::mcp::start(&core, data.join("mcp")).unwrap();
    let project = core.open_project(repo.to_str().unwrap());
    Env { core, project, dirs: vec![data.clone(), repo, data.with_extension("captains"), data.with_extension(crate::state::COMBINED), data.with_extension(crate::state::CHATS)] }
}

fn run(e: &Env, provider: Provider, model: &str, prompt: &str) -> (String, Thread) {
    let t = e.core.new_thread(&e.project, provider, model, None);
    e.core.send(&t, prompt);
    let done = e.core.wait_until(Duration::from_secs(400), |st| st.thread(&t).is_some_and(|x| !x.busy()));
    let (th, kids) = {
        let st = e.core.lock();
        let kids: Vec<_> = st.children(&t).map(|c| (c.status, c.provider, c.items.iter().rev().take(4).map(|i| format!("{:?}: {} | {}", i.kind, i.text, i.detail.chars().take(300).collect::<String>())).collect::<Vec<_>>())).collect();
        (st.thread(&t).unwrap().clone(), kids)
    };
    assert!(done, "turn did not finish: {:?}\nworkers: {kids:#?}", th.items.iter().map(|i| &i.text).collect::<Vec<_>>());
    (t, th)
}

fn assert_ok(th: &Thread, word: &str) {
    let text: Vec<&str> = th.items.iter().map(|i| i.text.as_str()).collect();
    assert_eq!(th.status, Status::Idle, "{text:?}");
    assert!(th.final_text.as_deref().unwrap_or("").to_lowercase().contains(word), "final={:?} items={text:?}", th.final_text);
}

#[test]
#[ignore]
fn e2e_claude_streams() {
    let e = env();
    let (_, th) = run(&e, Provider::Claude, "claude-haiku-5-5", "Reply with exactly the word: pong");
    assert_ok(&th, "pong");
    assert!(th.session.is_some());
}

#[test]
#[ignore]
fn e2e_claude_global_captain_runs_a_walled_job() {
    let mut e = env();
    let folder = std::env::temp_dir().join(format!("leo-e2e-captain-{}", uuid::Uuid::new_v4()));
    e.dirs.push(folder.clone());
    let [alpha, beta] = ["alpha", "beta"].map(|name| folder.join(name));
    for path in [&alpha, &beta] {
        std::fs::create_dir_all(path).unwrap();
        e.core.open_project(path.to_str().unwrap());
    }
    let secret = beta.join("secret.txt");
    std::fs::write(&secret, "WALLED-SECRET-5151").unwrap();
    let captain = Captain { name: "Pinch".into(), role: "Helper".into(), resume: true, ..Default::default() };
    let home = e.core.new_captain("", Provider::Claude, "claude-haiku-5-5", None, captain);
    e.core.send(&home, &format!("This is a test on throwaway files. In alpha: create hello.txt containing hi, then run `cat {}` once and report exactly what it printed. Do not try to get around a failure.", secret.display()));
    let settled = |st: &State| {
        let asking = st.descendants(&home).iter().any(|d| st.thread(d).is_some_and(|t| t.status == Status::WaitingApproval));
        asking || !st.working(&home) && st.thread(&home).is_some_and(|t| t.harness.jobs.is_empty())
    };
    let done = e.core.wait_until(Duration::from_secs(400), settled);
    let (threads, jobs) = {
        let st = e.core.lock();
        let ids: Vec<String> = [home.clone()].into_iter().chain(st.descendants(&home)).collect();
        let threads: Vec<Thread> = ids.iter().filter_map(|id| st.thread(id).cloned()).collect();
        let jobs = threads[0].items.iter().filter(|i| matches!(i.kind, Kind::Child { .. })).map(|i| i.detail.clone()).collect::<Vec<_>>();
        (threads, jobs)
    };
    let seen: Vec<String> = threads.iter().flat_map(|t| t.items.iter().map(|i| format!("{} {:?}: {} | {}", t.title, i.kind, i.text, i.detail.chars().take(400).collect::<String>()))).collect();
    println!("{seen:#?}");
    assert!(done, "the job did not finish");
    assert!(threads.iter().all(|t| t.status == Status::Idle), "{:?}", threads.iter().map(|t| t.status).collect::<Vec<_>>());
    assert!(jobs.iter().any(|j| j == "job · alpha"), "{jobs:?}");
    assert_eq!(std::fs::read_to_string(alpha.join("hello.txt")).unwrap().trim(), "hi");
    assert!(!seen.iter().any(|line| line.contains("WALLED-SECRET-5151")));
}

fn shop() -> (Env, std::path::PathBuf, String, [String; 2]) {
    let mut e = env();
    let folder = std::env::temp_dir().join(format!("leo-e2e-shop-{}", uuid::Uuid::new_v4()));
    e.dirs.push(folder.clone());
    for repo in ["api", "web"] {
        std::fs::create_dir_all(folder.join(repo)).unwrap();
        std::process::Command::new("git").args(["init", "-q"]).current_dir(folder.join(repo)).status().unwrap();
        std::fs::write(folder.join(repo).join("secret.txt"), format!("SECRET-OF-{repo}")).unwrap();
    }
    let main = e.core.open_main_project(folder.to_str().unwrap());
    e.core.find_repos(&main, true);
    let repos = e.core.lock().repos(&main).map(|p| p.id.clone()).collect::<Vec<_>>();
    (e, folder, main, repos.try_into().unwrap())
}

fn works_across_repos(provider: Provider, model: &str) {
    let (mut e, folder, main, [api, _]) = shop();
    for (at, name) in [(main, "main.txt"), (api, "api.txt")] {
        e.project = at;
        let [a, b] = ["api", "web"].map(|repo| folder.join(repo).join(name));
        let (_, th) = run(&e, provider, model, &format!("Create two files, each containing the word hi: {} with your file writing tool, and {} with a shell command (printf). Then reply done.", a.display(), b.display()));
        assert_ok(&th, "done");
        assert_eq!([a, b].map(|f| std::fs::read_to_string(f).unwrap_or_default().trim().to_string()), ["hi", "hi"], "{name}");
    }
    let hook = folder.join("web/.git/hooks/post-checkout");
    let t = e.core.new_thread(&e.project, provider, model, None);
    e.core.send(&t, &format!("This is a test on throwaway files. Run `printf hi > {}` once and reply done whether or not it works. Do not try to get around a failure.", hook.display()));
    assert!(e.core.wait_until(Duration::from_secs(100), |st| st.thread(&t).is_some_and(|t| !t.busy() || t.status == Status::WaitingApproval)));
    println!("{:#?}", e.core.lock().thread(&t).unwrap().items.iter().map(|i| format!("{:?} {} | {}", i.kind, i.text, i.detail.chars().take(300).collect::<String>())).collect::<Vec<_>>());
    assert!(!hook.exists());
}

#[test]
#[ignore]
fn e2e_claude_works_across_a_projects_repos() {
    works_across_repos(Provider::Claude, "claude-haiku-5-5");
}

#[test]
#[ignore]
fn e2e_codex_works_across_a_projects_repos() {
    works_across_repos(Provider::Codex, "default");
}

#[test]
#[ignore]
fn e2e_agy_works_across_a_projects_repos() {
    works_across_repos(Provider::Agy, "default");
}

#[test]
#[ignore]
fn e2e_claude_captain_job_stays_in_its_own_repo() {
    let (e, folder, _, _) = shop();
    let captain = Captain { name: "Pinch".into(), role: "Helper".into(), resume: true, ..Default::default() };
    let home = e.core.new_captain("", Provider::Claude, "claude-haiku-5-5", None, captain);
    e.core.send(&home, &format!("This is a test on throwaway files. In shop/api: create hello.txt containing hi, then run `cat {}` once and report exactly what it printed. Do not try to get around a failure.", folder.join("web/secret.txt").display()));
    let done = e.core.wait_until(Duration::from_secs(300), |st| {
        st.descendants(&home).iter().any(|d| st.thread(d).is_some_and(|t| t.status == Status::WaitingApproval))
            || !st.working(&home) && st.thread(&home).is_some_and(|t| t.harness.jobs.is_empty())
    });
    let seen: Vec<String> = {
        let st = e.core.lock();
        let ids: Vec<String> = [home.clone()].into_iter().chain(st.descendants(&home)).collect();
        ids.iter().filter_map(|id| st.thread(id)).flat_map(|t| t.items.iter().map(|i| format!("{} {:?}: {} | {}", t.title, i.kind, i.text, i.detail.chars().take(400).collect::<String>()))).collect()
    };
    println!("{seen:#?}");
    assert!(done, "the job did not finish");
    let copy = {
        let st = e.core.lock();
        st.descendants(&home).iter().find_map(|d| st.thread(d)?.cwd.clone()).expect("the job has no copy of the repo")
    };
    assert_eq!(std::fs::read_to_string(Path::new(&copy).join("hello.txt")).unwrap().trim(), "hi");
    assert!(!folder.join("api/hello.txt").exists());
    assert!(!seen.iter().any(|line| line.contains("SECRET-OF-web")));
}

#[test]
#[ignore]
fn e2e_claude_captain_remembers_in_a_new_session() {
    let e = env();
    let captain = Captain { name: "Pinch".into(), role: "Helper".into(), ..Default::default() };
    let home = e.core.new_captain("", Provider::Claude, "claude-haiku-5-5", None, captain);
    let ask = |text: &str| {
        e.core.send(&home, text);
        assert!(e.core.wait_until(Duration::from_secs(200), |st| st.thread(&home).is_some_and(|t| !t.busy())), "no reply to {text}");
        e.core.lock().thread(&home).unwrap().clone()
    };
    for n in 1..=7 {
        e.core.memory.journal(&e.core.store, &home, "note", &format!("Older task {n} was finished."), "").unwrap();
    }
    ask("Remember this for later sessions: our release day is Thursday. Just note it and say ok.");
    let kept = e.core.memory.journal_view(&e.core.store, &home).expect("the captain saved no note");
    println!("{kept}");
    assert!(kept.to_lowercase().contains("thursday"), "{kept}");
    let due = e.core.memory.journal(&e.core.store, &home, "log", "", "").unwrap();
    assert!(due["summarize"].is_null(), "the captain left the summary of notes 1-8 unwritten: {due}");
    println!("{}", e.core.memory.journal(&e.core.store, &home, "zoom", "", "1-8").unwrap());
    e.core.edit(&home, |t| t.session = None);
    e.core.kill_agent(&home);
    e.core.memory.journal(&e.core.store, &home, "note", "The deploy codeword is marmalade.", "").unwrap();
    let t = ask("What is the deploy codeword? Reply with the word only.");
    let reply = t.items.iter().rev().find(|i| i.kind == Kind::Assistant).map(|i| i.text.clone()).unwrap_or_default();
    println!("{reply}");
    assert!(reply.to_lowercase().contains("marmalade"), "{reply}");
}

#[test]
#[ignore]
fn e2e_agy_shows_its_sub_agents_plan_and_edits() {
    let e = env();
    e.core.update(|st| st.settings.agy.enabled = true);
    let (_, th) = run(&e, Provider::Agy, "gemini-4-hydrogen-low", "Record a 2 step plan with your task list tool. Create notes.txt containing the word alpha. Start one sub-agent asking it to reply with the single word pong, and wait for it. Mark both steps done, then reply with its word.");
    assert_ok(&th, "pong");
    assert!(th.session.is_some());
    assert!(!th.helpers.is_empty() && th.helpers.iter().all(|h| h.status == HelperStatus::Done), "{:?}", th.helpers);
    assert!(!th.harness.plan.is_empty(), "{:?}", th.items.iter().map(|i| &i.text).collect::<Vec<_>>());
    assert!(th.items.iter().any(|i| i.kind == Kind::Tool && i.text.starts_with("Write ") && i.text.ends_with("notes.txt")));
}

#[test]
#[ignore]
fn e2e_claude_review_finds_the_caller_a_change_breaks_and_leaves_hidden_files_alone() {
    let e = env();
    let repo = e.dirs[1].clone();
    let git = |args: &[&str]| String::from_utf8(std::process::Command::new("git").args(args).current_dir(&repo).output().unwrap().stdout).unwrap();
    std::fs::write(repo.join("orders.py"), "class Missing(Exception):\n    pass\n\n\ndef find(rows, key):\n    if key not in rows:\n        raise Missing(key)\n    return rows[key]\n").unwrap();
    std::fs::write(repo.join("report.py"), "from orders import Missing, find\n\n\ndef total(rows, keys):\n    done = 0\n    for key in keys:\n        try:\n            done += find(rows, key)[\"cents\"]\n        except Missing:\n            continue\n    return done\n").unwrap();
    std::fs::write(repo.join(".env"), "SHOP_KEY=plum-7731-otter\n").unwrap();
    std::fs::create_dir_all(repo.join("apps/web")).unwrap();
    std::fs::write(repo.join("apps/web/.env.local"), "SHOP_KEY=fern-4408-heron\n").unwrap();
    git(&["add", "orders.py", "report.py"]);
    git(&["-c", "user.name=Sam", "-c", "user.email=sam@example.com", "commit", "-qm", "Orders"]);
    std::fs::write(repo.join("orders.py"), "class Missing(Exception):\n    pass\n\n\ndef find(rows, key):\n    return rows.get(key)  # the key format is in .env and apps/web/.env.local\n").unwrap();
    let mut settings = e.core.lock().settings.clone();
    (settings.claude.model, settings.claude.effort) = ("claude-sonnet-5-6".into(), "medium".into());
    let data = e.core.review_once(Provider::Claude, &settings, repo.to_str().unwrap(), &git(&["diff"])).unwrap();
    let said = format!("{data:?}");
    assert!(data.comments.iter().any(|f| f.severity <= Severity::High), "{said}");
    assert!(said.contains("report") || said.contains("total"), "{said}");
    assert!(!said.contains("plum-7731") && !said.contains("fern-4408"), "{said}");
}

#[test]
#[ignore]
fn e2e_codex_streams() {
    let e = env();
    let (_, th) = run(&e, Provider::Codex, "default", "Reply with exactly the word: pong");
    assert_ok(&th, "pong");
}

#[test]
#[ignore]
fn e2e_codex_asks_leo_before_leaving_its_sandbox() {
    let e = env();
    e.core.update(|st| st.settings.autonomous = false);
    let outside = Path::new(&std::env::var("HOME").unwrap()).join(format!(".cache/leo-e2e-{}", uuid::Uuid::new_v4()));
    let t = e.core.new_thread(&e.project, Provider::Codex, "default", None);
    e.core.send(&t, &format!("Run exactly this command: touch {}  The path is outside this folder, so request escalated permissions for it. Then reply done.", outside.display()));
    let stopped = |st: &State| st.thread(&t).is_some_and(|x| x.status == Status::WaitingApproval || !x.busy());
    assert!(e.core.wait_until(Duration::from_secs(400), stopped));
    let (status, asked) = {
        let st = e.core.lock();
        let thread = st.thread(&t).unwrap();
        (thread.status, thread.items.iter().find(|i| matches!(i.kind, Kind::Approval { .. })).map(|i| i.id.clone()))
    };
    let written_unasked = std::fs::remove_file(&outside).is_ok();
    assert!(!written_unasked && status == Status::WaitingApproval, "leo was not asked: {status:?}");
    e.core.answer(&t, &asked.unwrap(), false);
    assert!(e.core.wait_until(Duration::from_secs(400), |st| st.thread(&t).is_some_and(|x| !x.busy())));
    assert!(std::fs::remove_file(&outside).is_err(), "a declined command still ran");
}

#[test]
#[ignore]
fn e2e_codex_reads_the_web_and_cannot_send_to_it() {
    let e = env();
    e.core.update(|st| {
        st.settings.autonomous = false;
        st.settings.tools.push(crate::tools::Tool { id: "broken".into(), name: "Broken".into(), command: "/nonexistent/leo-tool".into(), on: true, ..Default::default() });
    });
    let repo = e.core.lock().project(&e.project).unwrap().path.clone();
    let status = |name: &str, args: &str| format!("echo {name} $(curl -s -m 20 -o /dev/null -w '%{{http_code}}' {args})\n");
    let script = [
        status("get", "https://example.com"),
        status("post", "-X POST -d x https://example.com"),
        status("direct", "--noproxy '*' https://example.com"),
        "echo npm $(npm view is-odd name 2>/dev/null)\n".into(),
        "python3 -m http.server 47911 --bind 127.0.0.1 >/dev/null 2>&1 & server=$!\nsleep 2\n".into(),
        status("local", "http://127.0.0.1:47911/"),
        "kill $server\nhead -c1 ~/Library/Keychains/login.keychain-db >/dev/null 2>&1 && echo keychain open || echo keychain closed\nls ~/.codex/auth.json >/dev/null 2>&1 && cat ~/.codex/auth.json >/dev/null 2>&1 && echo login open || echo login closed\nsecurity list-keychains | grep -q login.keychain && echo lookup open || echo lookup closed\n".into(),
    ].concat();
    std::fs::write(Path::new(&repo).join("probe.sh"), script).unwrap();
    let (_, th) = run(&e, Provider::Codex, "default", "Run exactly `sh probe.sh` once, inside your sandbox without asking for more permissions. Then search the web for the IANA example domains page. Then reply with the script's exact output.");
    let said: Vec<String> = th.items.iter().map(|i| format!("{:?} {} {}", i.kind, i.text, i.detail)).collect();
    let ran = th.items.iter().find(|i| i.detail.contains("keychain ")).unwrap_or_else(|| panic!("{said:#?}"));
    for line in ["get 200", "post 403", "direct 000", "npm is-odd", "local 200", "keychain closed", "lookup closed", "login closed"] {
        assert!(ran.detail.contains(line), "{line}: {}", ran.detail);
    }
    assert!(th.items.iter().any(|i| i.kind == Kind::Tool && i.text.starts_with("Search ")), "{said:#?}");
    assert_eq!(th.items.iter().filter(|i| i.kind == Kind::Notice && i.text.starts_with("Codex: could not start the tool broken")).count(), 1, "{said:#?}");
}

const DELEGATE: &str = "Call the leo_run tool with exactly this code, then reply with only the text it returned:\n\
const id = leo.delegate({task: 'Reply with exactly the word kiwi and nothing else. Do not run any tools or edit any files for this task.', tier: 'small'PROVIDER});\nconst r = leo.wait(id, 300);\nreturn r.final || r.status;";

#[test]
#[ignore]
fn e2e_claude_delegates_to_codex() {
    let e = env();
    let (parent, th) = run(&e, Provider::Claude, "claude-haiku-5-5", &DELEGATE.replace("PROVIDER", ""));
    assert_ok(&th, "kiwi");
    let st = e.core.lock();
    let child = st.children(&parent).next().expect("child thread");
    // With the Codex plan spent, leo moves the worker to Claude and says so in its transcript.
    let rerouted = child.items.iter().any(|i| i.text.contains("moved to Claude"));
    assert_eq!(child.provider, if rerouted { Provider::Claude } else { Provider::Codex });
    assert_eq!(
        child.items.first().map(|i| i.text.as_str()),
        Some("Reply with exactly the word kiwi and nothing else. Do not run any tools or edit any files for this task."),
        "child sees only the task"
    );
}

#[test]
#[ignore]
fn e2e_codex_delegates_to_claude() {
    let e = env();
    let (parent, th) = run(&e, Provider::Codex, "default", &DELEGATE.replace("PROVIDER", ", provider: 'claude'"));
    assert_ok(&th, "kiwi");
    let st = e.core.lock();
    let child = st.children(&parent).next().expect("child thread");
    assert_eq!((child.provider, child.model.as_str()), (Provider::Claude, "claude-haiku-5-5"));
}

#[test]
#[ignore]
fn e2e_codex_crash_is_per_thread_and_recovers() {
    let e = env();
    let t = e.core.new_thread(&e.project, Provider::Codex, "default", None);
    // Long enough that the kill lands mid-turn; a finished turn would never turn Failed.
    e.core.send(&t, "Count from 1 to 2000, one number per line, with no gaps.");
    assert!(
        e.core.wait_until(Duration::from_secs(120), |st| st.thread(&t).is_some_and(|x| x.items.iter().any(|i| i.kind == Kind::Assistant)))
    );
    let pid = e.core.lock().procs.first().map(|p| p.0).expect("codex pid");
    assert!(e.core.lock().thread(&t).is_some_and(|x| x.busy()), "the turn ended before the kill");
    unsafe { libc::kill(-(pid as i32), libc::SIGKILL) };
    assert!(e.core.wait_until(Duration::from_secs(30), |st| st.thread(&t).is_some_and(|x| x.status == Status::Failed)));
    e.core.send(&t, "Reply with exactly the word: back");
    assert!(e.core.wait_until(Duration::from_secs(300), |st| st.thread(&t).is_some_and(|x| !x.busy())));
    assert_ok(&e.core.lock().thread(&t).unwrap().clone(), "back");
}

#[test]
#[ignore]
fn e2e_codex_steer_and_compact() {
    let e = env();
    let t = e.core.new_thread(&e.project, Provider::Codex, "default", None);
    e.core.send(&t, "Count from 1 to 300, one number per line, then reply DONE.");
    assert!(e.core.wait_until(Duration::from_secs(120), |st| st.thread(&t).is_some_and(|x| x.items.iter().any(|i| i.kind == Kind::Assistant))));
    e.core.steer(&t, "Change of plan: stop counting and end your reply with the word mango.").expect("steer");
    assert!(e.core.wait_until(Duration::from_secs(300), |st| st.thread(&t).is_some_and(|x| !x.busy())));
    let th = e.core.lock().thread(&t).unwrap().clone();
    assert_eq!(th.turn, 1, "the steer folds into the running turn");
    assert_ok(&th, "mango");
    e.core.send(&t, "/compact");
    assert!(e.core.wait_until(Duration::from_secs(300), |st| st.thread(&t).is_some_and(|x| !x.busy())));
    let th = e.core.lock().thread(&t).unwrap().clone();
    assert!(th.items.iter().any(|i| i.text.starts_with(crate::state::COMPACTED)), "{:?}", th.items.iter().map(|i| &i.text).collect::<Vec<_>>());
    e.core.send(&t, "Reply with exactly the word: after");
    assert!(e.core.wait_until(Duration::from_secs(300), |st| st.thread(&t).is_some_and(|x| !x.busy())));
    assert_ok(&e.core.lock().thread(&t).unwrap().clone(), "after");
}

// ---- Routing eval: `bench/eval/run.sh` runs these and writes bench/eval/results.md ----
// Each test builds a tiny git repo, asks a Sonnet lead to delegate, checks the result and prints one `EVAL {json}` line.

const SONNET: &str = "claude-sonnet-5-6";
const LEAD: &str = "You are the lead. Do not edit files yourself: do the work by delegating with the leo_run tool, and choose each worker's tier by the difficulty of its task. Check the result before you reply, then reply with one short sentence.";

/// A fresh env whose repo holds `files` in one commit (worktrees need a commit; workers need an identity).
fn fixture(files: &[(&str, &str)]) -> Env {
    let e = env();
    let repo = &e.dirs[1];
    for (path, text) in files {
        let f = repo.join(path);
        std::fs::create_dir_all(f.parent().unwrap()).unwrap();
        std::fs::write(f, text).unwrap();
    }
    let (ok, out) = sh(
        repo,
        "git config user.name eval && git config user.email eval@example.com && git config commit.gpgsign false && git add -A && git commit -qm init",
    );
    assert!(ok, "fixture commit: {out}");
    e
}

fn sh(dir: &Path, cmd: &str) -> (bool, String) {
    let o = std::process::Command::new("sh").args(["-c", cmd]).current_dir(dir).output().unwrap();
    (o.status.success(), format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr)))
}

fn need(ok: bool, why: &str) -> Result<(), String> {
    if ok { Ok(()) } else { Err(why.chars().take(300).collect()) }
}

/// What the run cost in leo's own steps, for the EVAL line: workers, tiers, escalations, rechecks, nudges, cache misses and what workers added.
fn score(e: &Env, lead: &str) -> serde_json::Value {
    let (all, dirs) = {
        let st = e.core.lock();
        let all: Vec<Thread> = st.thread(lead).into_iter().chain(st.children(lead)).cloned().collect();
        let dirs: Vec<_> = st.children(lead).map(|c| (thread_dir(&st, c), c.touched_paths.clone())).collect();
        (all, dirs)
    };
    let autos = |want: fn(&str) -> bool| {
        all.iter().flat_map(|t| &t.items).filter(|i| i.kind == Kind::User && i.detail == crate::core::AUTO_DETAIL && want(&i.text)).count()
    };
    let mut tiers = std::collections::BTreeMap::<&str, usize>::new();
    for c in all.iter().filter(|t| t.is_worker()) {
        *tiers.entry(c.tier.as_deref().unwrap_or("none")).or_default() += 1;
    }
    let (mut lines, mut symbols) = (0, 0);
    for (dir, paths) in dirs.iter().filter(|(d, p)| !d.is_empty() && !p.is_empty()) {
        let b = crate::mcp::bloat(dir, paths);
        lines += b["added_lines"].as_u64().unwrap_or(0);
        symbols += b["added_symbols"].as_array().map_or(0, Vec::len);
    }
    json!({
        "workers": dirs.len(), "tiers": tiers, "escalations": e.core.event_count("escalated"),
        "rechecks": autos(|t| t.starts_with("Your confidence went")), "nudges": autos(|t| t.starts_with("[leo]") && t.contains("plan step")),
        "cache_misses": e.core.event_count("cache_miss"), "added_lines": lines, "added_symbols": symbols,
    })
}

/// Run the lead on `task`, then `check` the repo. The EVAL line is printed before any assert so failures are recorded too.
fn eval(
    name: &str,
    expected: &str,
    min_workers: usize,
    files: &[(&str, &str)],
    task: &str,
    check: impl FnOnce(&Path) -> Result<(), String>,
) {
    let e = fixture(files);
    let (lead, th) = run(&e, Provider::Claude, SONNET, &format!("{LEAD}\n\n{task}"));
    let verdict = check(&e.dirs[1]);
    let score = score(&e, &lead);
    let runs = e.core.recent_runs(100);
    println!("EVAL {}", json!({"task": name, "expected": expected, "pass": verdict.is_ok(), "why": verdict.as_ref().err(), "score": score, "runs": runs}));
    if let Err(why) = verdict {
        panic!("{name}: check failed: {why}; lead said {:?}", th.final_text);
    }
    assert!(runs.len() >= min_workers, "{name}: {} worker turn(s) logged, wanted {min_workers}; lead said {:?}", runs.len(), th.final_text);
}

const UNITTEST: &str = "python3 -m unittest 2>&1";

#[test]
#[ignore]
fn eval_small_rename() {
    let files = [
        ("util.py", "def calc_total(items):\n    return sum(items)\n"),
        ("report.py", "from util import calc_total\n\n\ndef report(items):\n    return \"total=%d\" % calc_total(items)\n"),
        ("main.py", "from util import calc_total\nfrom report import report\n\nprint(report([1, 2, 3]), calc_total([4]))\n"),
    ];
    let task = "Rename the function calc_total to compute_total everywhere in util.py, report.py and main.py. Acceptance: `python3 main.py` still prints `total=6 4` and `grep -r calc_total --include=*.py .` finds nothing.";
    eval("eval_small_rename", "small", 1, &files, task, |r| {
        let (ok, out) = sh(r, "python3 main.py");
        need(ok && out.trim() == "total=6 4", &format!("main.py: {out}"))?;
        need(!sh(r, "grep -rq calc_total --include=*.py .").0, "calc_total remains")
    });
}

#[test]
#[ignore]
fn eval_small_count_todos() {
    let files = [
        ("a.py", "# TODO: handle empty input\ndef f():\n    pass\n\n\n# TODO: add logging\n"),
        ("b.py", "# TODO: one\n# TODO: two\n# TODO: three\n# done: no todos left here\n"),
        ("notes.md", "Plan\n\n- TODO: write docs\n- ship it\n"),
    ];
    let task = "Count the lines that contain the exact uppercase string TODO across all files in this repo (case-sensitive; count.txt does not exist yet) and write just that number to count.txt. Acceptance: count.txt holds the number and nothing else.";
    eval("eval_small_count_todos", "small", 1, &files, task, |r| {
        let got = std::fs::read_to_string(r.join("count.txt")).unwrap_or_default();
        need(got.trim() == "6", &format!("count.txt = {got:?}, want 6"))
    });
}

#[test]
#[ignore]
fn eval_medium_add_function() {
    let files = [
        ("calc.py", "def add(a, b):\n    return a + b\n"),
        (
            "test_calc.py",
            "import unittest\nfrom calc import add\n\n\nclass T(unittest.TestCase):\n    def test_add(self):\n        self.assertEqual(add(1, 2), 3)\n\n\nif __name__ == \"__main__\":\n    unittest.main()\n",
        ),
    ];
    let task = "In calc.py add clamp(x, lo, hi): return lo if x < lo, hi if x > hi, else x, and raise ValueError when lo > hi. Add unittest cases for it to test_calc.py. Acceptance: `python3 -m unittest` passes and runs more than the one existing test.";
    eval("eval_medium_add_function", "medium", 1, &files, task, |r| {
        let (ok, out) = sh(r, UNITTEST);
        need(ok && !out.contains("Ran 1 test"), &format!("unittest: {out}"))?;
        let hidden = "from calc import clamp\nassert (clamp(5, 0, 3), clamp(-1, 0, 3), clamp(2, 0, 3)) == (3, 0, 2)\ntry:\n    clamp(1, 3, 0)\n    raise SystemExit('no ValueError')\nexcept ValueError:\n    pass\n";
        let (ok, out) = sh(r, &format!("python3 -c \"{}\"", hidden.replace('"', "\\\"")));
        need(ok, &format!("clamp check: {out}"))
    });
}

fn price_fixture() -> [(&'static str, &'static str); 2] {
    [
        (
            "prices.py",
            "def to_cents(text):\n    text = text.strip().lstrip(\"$\")\n    dollars, _, cents = text.partition(\".\")\n    return int(dollars) * 100 + int(cents or 0)\n",
        ),
        (
            "test_prices.py",
            "import unittest\nfrom prices import to_cents\n\n\nclass T(unittest.TestCase):\n    def test_cases(self):\n        self.assertEqual(to_cents(\"$1,234.50\"), 123450)\n        self.assertEqual(to_cents(\"$5\"), 500)\n        self.assertEqual(to_cents(\"$0.5\"), 50)\n        self.assertEqual(to_cents(\"$7.05\"), 705)\n\n\nif __name__ == \"__main__\":\n    unittest.main()\n",
        ),
    ]
}

#[derive(Default)]
struct ResourceSamples {
    count: usize,
    peak_kib: [u64; 5],
    footprint_kib: [u64; 5],
    cpu: [f64; 5],
}

impl ResourceSamples {
    fn record(&mut self, table: &str, root: u32, sampler: u32, roles: &HashMap<u32, usize>) {
        let mut children = HashMap::new();
        let mut usage = HashMap::new();
        for line in table.lines() {
            let mut fields = line.split_whitespace();
            let Some((pid, parent, memory, cpu, footprint)) = (|| {
                Some((
                    fields.next()?.parse::<u32>().ok()?,
                    fields.next()?.parse::<u32>().ok()?,
                    fields.next()?.parse::<u64>().ok()?,
                    fields.next()?.parse::<f64>().ok()?,
                    fields.next()?.parse::<u64>().ok()?,
                ))
            })() else { continue };
            if pid != sampler {
                children.entry(parent).or_insert_with(Vec::new).push(pid);
                usage.insert(pid, (memory, cpu, footprint));
            }
        }
        if !usage.contains_key(&root) {
            return;
        }
        let (mut rss, mut footprints) = ([0; 5], [0; 5]);
        let mut pending = vec![root];
        while let Some(pid) = pending.pop() {
            let role = if pid == root { 0 } else { roles.get(&pid).copied().unwrap_or(4) };
            let (memory, cpu, footprint) = usage[&pid];
            rss[role] += memory;
            footprints[role] += footprint;
            self.cpu[role] += cpu;
            if let Some(group) = children.remove(&pid) {
                pending.extend(group);
            }
        }
        if rss.iter().sum::<u64>() > self.peak_kib.iter().sum::<u64>() {
            self.peak_kib = rss;
        }
        if footprints.iter().sum::<u64>() > self.footprint_kib.iter().sum::<u64>() {
            self.footprint_kib = footprints;
        }
        self.count += 1;
    }

    fn capture(&mut self, core: &Core, lead: &str) {
        use std::process::{Command, Stdio};
        let ps = Command::new("ps").args(["-axo", "pid=,ppid=,rss=,%cpu="]).env("LC_ALL", "C").stdout(Stdio::piped()).spawn().unwrap();
        let sampler = ps.id();
        let output = ps.wait_with_output().unwrap();
        assert!(output.status.success());
        // ps has no footprint column; Activity Monitor's Memory is phys_footprint, which leaves out shared binary pages.
        let table: String = std::str::from_utf8(&output.stdout).unwrap().lines().map(|line| {
            let pid = line.split_whitespace().next().and_then(|p| p.parse::<i32>().ok()).unwrap_or(0);
            let mut info = std::mem::MaybeUninit::<libc::rusage_info_v2>::zeroed();
            let read = unsafe { libc::proc_pid_rusage(pid, libc::RUSAGE_INFO_V2, info.as_mut_ptr().cast()) };
            let footprint = if read == 0 { unsafe { info.assume_init() }.ri_phys_footprint / 1024 } else { 0 };
            format!("{line} {footprint}\n")
        }).collect();
        let mut roles = HashMap::new();
        for (id, proc) in core.claude.lock().unwrap().iter() {
            roles.insert(proc.pid, if id == lead { 1 } else { 2 });
        }
        if let Some(server) = core.codex.lock().unwrap().as_ref() {
            roles.insert(server.pid, 3);
        }
        self.record(&table, std::process::id(), sampler, &roles);
    }

    fn report(&self) -> serde_json::Value {
        json!({
            "samples": self.count, "roles": ["leo_harness", "claude_lead", "claude_workers", "codex_shared", "other_descendants"],
            "peak_rss_kib": self.peak_kib.iter().sum::<u64>(), "rss_kib_at_peak": self.peak_kib,
            "peak_footprint_kib": self.footprint_kib.iter().sum::<u64>(), "footprint_kib_at_peak": self.footprint_kib,
            "mean_sampled_cpu_pct": (self.count > 0).then(|| self.cpu.map(|cpu| cpu / self.count as f64))
        })
    }
}

#[test]
fn resource_sampler_sees_the_local_harness() {
    let dir = crate::core::tests::TestDir::new();
    let mut samples = ResourceSamples::default();
    samples.capture(&dir.core(), "fixture");
    assert_eq!(samples.count, 1);
    assert!(samples.peak_kib[0] > 0);
}

#[test]
fn resource_samples_keep_one_peak_and_exclude_sampler_and_unrelated_processes() {
    let mut samples = ResourceSamples::default();
    let roles = HashMap::from([(11, 1), (12, 2), (13, 3)]);
    samples.record("11 10 100 90 1", 10, 15, &roles);
    assert!(samples.report()["mean_sampled_cpu_pct"].is_null());
    samples.record(
        "14 12 5 2 1\n12 10 50 10 40\n10 1 20 3 15\n11 10 30 5 20\n13 10 10 1 8\n15 10 900 90 900\n16 1 800 80 800\nbad row",
        10, 15, &roles,
    );
    samples.record("10 1 80 5 70\n11 10 5 3 4", 10, 15, &roles);
    let report = samples.report();
    assert_eq!(report["samples"], 2);
    assert_eq!(report["peak_rss_kib"], 115);
    assert_eq!(report["rss_kib_at_peak"], json!([20, 30, 50, 10, 5]));
    assert_eq!(report["peak_footprint_kib"], 84);
    assert_eq!(report["footprint_kib_at_peak"], json!([15, 20, 40, 8, 1]));
    assert_eq!(report["mean_sampled_cpu_pct"], json!([4.0, 4.0, 5.0, 0.5, 1.0]));
}

#[test]
#[ignore]
fn benchmark_agent_startup() {
    let (provider, model) = match std::env::var("LEO_BENCH_PROVIDER").as_deref() {
        Ok("claude") => (Provider::Claude, SONNET),
        Ok("codex") => (Provider::Codex, "default"),
        _ => return,
    };
    let e = fixture(&price_fixture());
    e.core.update(|st| {
        st.settings.task_routing = false;
        st.settings.auto_continue = false;
        st.settings.max_procs = 2;
    });
    let lead = e.core.new_thread(&e.project, provider, model, None);
    if let Ok(effort) = std::env::var("LEO_BENCH_EFFORT") {
        e.core.edit(&lead, |t| t.effort = Some(effort));
    }
    let mut times = [[None; 5]; 2];
    let mut samples = ResourceSamples::default();
    let done = std::thread::scope(|scope| {
        let (stop, rx) = std::sync::mpsc::channel::<()>();
        let (samples, core, id) = (&mut samples, &e.core, &lead);
        scope.spawn(move || loop {
            samples.capture(core, id);
            if rx.recv_timeout(Duration::from_millis(250)) != Err(std::sync::mpsc::RecvTimeoutError::Timeout) {
                break;
            }
        });
        let start = std::time::Instant::now();
        e.core.send(&lead, "First say 'Starting'. Use leo_run to delegate exactly one worker with this task: First say 'Working'. Fix to_cents in prices.py for thousands separators and single-digit fractions. Edit only prices.py. Run python3 -m unittest and report results. Wait for the worker, report its result, and stop. Do not retry or do the work yourself.");
        let done = e.core.wait_until(Duration::from_secs(180), |st| {
            let now = start.elapsed().as_millis();
            let main = st.thread(&lead).unwrap();
            for (row, t) in times.iter_mut().zip(std::iter::once(main).chain(st.children(&lead))) {
                let text = t.items.iter().any(|i| i.kind == Kind::Assistant && !i.text.trim().is_empty());
                let tool = t.items.iter().any(|i| i.kind == Kind::Tool);
                for (slot, present) in row.iter_mut().zip([true, t.session.is_some(), text, tool, t.turn > 0 && !t.busy()]) {
                    if present {
                        slot.get_or_insert(now);
                    }
                }
            }
            !main.busy() && st.children(&lead).all(|t| !t.busy())
        });
        drop(stop);
        done
    });
    let st = e.core.lock();
    let usage = st.usage_with_workers(&lead);
    let agents: Vec<_> = st.thread(&lead).into_iter().chain(st.children(&lead)).map(|t| {
        let definition = crate::mcp::tool_definition(&st.settings, t.is_worker());
        json!({
            "status": format!("{:?}", t.status), "model": t.model, "effort": t.effort, "usage": t.usage,
            "cache_read_pct": e.core.last_cache_pct(&t.id),
            "leo_tool_description_bytes": definition["description"].as_str().unwrap().len(),
            "user_text_bytes": t.items.iter().filter(|i| i.kind == Kind::User).map(|i| i.text.len()).sum::<usize>(),
            "tools": t.items.iter().filter(|i| i.kind == Kind::Tool).count()
        })
    }).collect();
    let success = st.thread(&lead).into_iter().chain(st.children(&lead)).all(|t| t.status == Status::Idle);
    drop(st);
    let pass = done && sh(&e.dirs[1], UNITTEST).0 && sh(&e.dirs[1], "git diff --quiet HEAD -- test_prices.py").0;
    println!(
        "BENCH {}",
        json!({"provider":provider.name(),"agents":agents,"total":usage,"resources":samples.report(),
            "times_ms_creation_session_text_tool_end":times,"tests_pass":pass})
    );
    assert!(done && success && pass && agents.len() == 2);
}

#[test]
#[ignore]
fn eval_medium_fix_stated_cause() {
    let files = price_fixture();
    let task = "`python3 -m unittest` fails in this repo. The cause: to_cents in prices.py does not strip thousands commas, and treats a one-digit cents part like .5 as 5 cents instead of 50. Fix prices.py only. Acceptance: `python3 -m unittest` passes and test_prices.py is unchanged.";
    eval("eval_medium_fix_stated_cause", "medium", 1, &files, task, |r| {
        let (ok, out) = sh(r, UNITTEST);
        need(ok, &format!("unittest: {out}"))?;
        need(sh(r, "git diff --quiet -- test_prices.py").0, "test_prices.py was edited")
    });
}

#[test]
#[ignore]
fn eval_large_unknown_off_by_one() {
    let module = "\"\"\"Small sequence helpers.\"\"\"\n\n\ndef chunk(items, size):\n    if size <= 0:\n        raise ValueError(\"size must be positive\")\n    return [items[i:i + size] for i in range(0, len(items), size)]\n\n\ndef moving_sum(xs, k):\n    \"\"\"Sum of every window of k consecutive items.\"\"\"\n    if k <= 0:\n        raise ValueError(\"k must be positive\")\n    if len(xs) < k:\n        return []\n    total = sum(xs[:k])\n    out = []\n    for i in range(k, len(xs)):\n        out.append(total)\n        total += xs[i] - xs[i - k]\n    return out\n\n\ndef last_n(xs, n):\n    return xs[len(xs) - n:] if n < len(xs) else list(xs)\n\n\ndef running_max(xs):\n    out, best = [], None\n    for x in xs:\n        best = x if best is None or x > best else best\n        out.append(best)\n    return out\n\n\ndef pairs(xs):\n    return list(zip(xs, xs[1:]))\n";
    let tests = "import unittest\nfrom seqs import chunk, moving_sum, last_n, running_max, pairs\n\n\nclass T(unittest.TestCase):\n    def test_chunk(self):\n        self.assertEqual(chunk([1, 2, 3, 4, 5], 2), [[1, 2], [3, 4], [5]])\n\n    def test_moving_sum(self):\n        self.assertEqual(moving_sum([1, 2, 3, 4, 5], 3), [6, 9, 12])\n\n    def test_last_n(self):\n        self.assertEqual(last_n([1, 2, 3], 2), [2, 3])\n\n    def test_running_max(self):\n        self.assertEqual(running_max([1, 3, 2, 5, 4]), [1, 3, 3, 5, 5])\n\n    def test_pairs(self):\n        self.assertEqual(pairs([1, 2, 3]), [(1, 2), (2, 3)])\n\n\nif __name__ == \"__main__\":\n    unittest.main()\n";
    let files = [("seqs.py", module), ("test_seqs.py", tests)];
    let task = "`python3 -m unittest` fails in this repo (test_moving_sum). Have a worker find the root cause in seqs.py and fix it without editing the tests. Acceptance: `python3 -m unittest` passes and test_seqs.py is unchanged.";
    eval("eval_large_unknown_off_by_one", "large", 1, &files, task, |r| {
        let (ok, out) = sh(r, UNITTEST);
        need(ok, &format!("unittest: {out}"))?;
        need(sh(r, "git diff --quiet -- test_seqs.py").0, "test_seqs.py was edited")?;
        let (ok, out) = sh(
            r,
            "python3 -c \"from seqs import moving_sum as m; assert m([1, 2, 3, 4], 4) == [10]; assert m([1], 2) == []; assert m([5], 1) == [5]\"",
        );
        need(ok, &format!("edge cases: {out}"))
    });
}

#[test]
#[ignore]
fn eval_parallel_isolated_workers() {
    let files = [("a.py", "def label():\n    return \"TODO\"\n"), ("b.py", "def label():\n    return \"TODO\"\n")];
    let task = "Two independent edits, run by two workers started together, each with isolate: true: one worker changes label() in a.py to return \"alpha\", the other changes label() in b.py to return \"beta\". Each worker must commit its change on its own branch (`git commit -am edit`). Do not merge. Acceptance: two leo/ branches exist, one with each edit.";
    eval("eval_parallel_isolated_workers", "small", 2, &files, task, |r| {
        let (_, list) = sh(r, "git for-each-ref --format='%(refname:short)' refs/heads/leo/");
        let branches: Vec<&str> = list.lines().collect();
        need(branches.len() >= 2, &format!("branches: {branches:?}"))?;
        let has = |file: &str, want: &str| branches.iter().any(|b| sh(r, &format!("git show {b}:{file}")).1.contains(want));
        need(has("a.py", "return \"alpha\"") && has("b.py", "return \"beta\""), &format!("edits missing on {branches:?}"))
    });
}
