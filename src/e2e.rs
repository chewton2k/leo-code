//! Real-provider checks. They spend a few cheap tokens, so they only run on request:
//! `cargo test e2e -- --ignored --test-threads=1`

use crate::core::Core;
use crate::state::*;
use crate::store::Store;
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
    crate::mcp::start(&core, data.join("mcp")).unwrap();
    let project = core.open_project(repo.to_str().unwrap());
    Env { core, project, dirs: vec![data, repo] }
}

fn run(e: &Env, provider: Provider, model: &str, prompt: &str) -> (String, Thread) {
    let t = e.core.new_thread(&e.project, provider, model, None);
    e.core.send(&t, prompt);
    let done = e.core.wait_until(Duration::from_secs(400), |st| st.thread(&t).is_some_and(|x| !x.busy()));
    let th = e.core.lock().thread(&t).unwrap().clone();
    assert!(done, "turn did not finish: {:?}", th.items.iter().map(|i| &i.text).collect::<Vec<_>>());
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
fn e2e_codex_streams() {
    let e = env();
    let (_, th) = run(&e, Provider::Codex, "default", "Reply with exactly the word: pong");
    assert_ok(&th, "pong");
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
    assert_eq!(child.items.first().map(|i| i.text.as_str()), Some("Reply with exactly the word kiwi and nothing else. Do not run any tools or edit any files for this task."), "child sees only the task");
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
    e.core.send(&t, "Count slowly from 1 to 40, one number per line.");
    assert!(
        e.core.wait_until(Duration::from_secs(120), |st| st.thread(&t).is_some_and(|x| x.items.iter().any(|i| i.kind == Kind::Assistant)))
    );
    let pid = e.core.lock().procs.first().map(|p| p.0).expect("codex pid");
    unsafe { libc::kill(-(pid as i32), libc::SIGKILL) };
    assert!(e.core.wait_until(Duration::from_secs(30), |st| st.thread(&t).is_some_and(|x| x.status == Status::Failed)));
    e.core.send(&t, "Reply with exactly the word: back");
    assert!(e.core.wait_until(Duration::from_secs(300), |st| st.thread(&t).is_some_and(|x| !x.busy())));
    assert_ok(&e.core.lock().thread(&t).unwrap().clone(), "back");
}
