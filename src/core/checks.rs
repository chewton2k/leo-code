use super::*;
use super::CHECK_FIX;
use crate::state::{Checked, Checks, ReviewBy};

const CHECK_LIMIT: Duration = Duration::from_secs(600);

pub(super) fn plan(st: &State, t: &Thread) -> Option<Checks> {
    if t.is_worker() || t.scout || t.walled || t.fixing() || t.worktree_pending || t.archived {
        return None;
    }
    let project = st.project(&t.project)?;
    t.harness.once.clone().or_else(|| Some(project.checks.clone())).filter(|c| !c.is_off())
}

fn reviewer(st: &State, by: ReviewBy, author: &Thread) -> Option<Provider> {
    match by {
        ReviewBy::Off => None,
        ReviewBy::Auto => super::auto_reviewer(st, author.provider, |p| author.independent(p, &st.settings.copilot.model))
            .or_else(|| (author.provider != Provider::Copilot).then(|| super::review::reviewer_for(author.provider))),
        ReviewBy::Claude => Some(Provider::Claude),
        ReviewBy::Codex => Some(Provider::Codex),
        ReviewBy::Agy => Some(Provider::Agy),
        ReviewBy::Copilot => Some(Provider::Copilot),
    }.filter(|&p| author.independent(p, &st.settings.copilot.model))
}

pub(crate) fn fix_request(cmd: &str, output: &str) -> String {
    format!("{CHECK_FIX} `{cmd}`\n```\n{}\n```\nFix it.", output.trim())
}

#[derive(Clone, Debug, PartialEq)]
pub struct Ran<'a> {
    pub command: &'a str,
    pub output: &'a str,
    pub failed: bool,
    pub stale: bool,
}

fn ran_checks(items: &[Item], provider: Provider) -> Vec<Ran<'_>> {
    let from = items.iter().rposition(|i| i.kind == Kind::User && i.detail != STEER_DETAIL && i.detail != AUTO_DETAIL).map_or(0, |n| n + 1);
    let mut ran: Vec<Ran> = Vec::new();
    let mut edited = false;
    for item in &items[from..] {
        if matches!(item.kind, Kind::Check { .. }) {
            return vec![];
        }
        if item.kind != Kind::Tool || !item.done {
            continue;
        }
        let (tool, rest) = item.text.split_once(' ').unwrap_or((item.text.as_str(), ""));
        if matches!(tool, "Edit" | "Write" | "MultiEdit" | "NotebookEdit") && !item.failed(provider) {
            edited = true;
            ran.iter_mut().for_each(|r| r.stale = true);
        } else if matches!(tool, "$" | "Bash") && is_check(rest) {
            ran.retain(|r| r.command != rest);
            let output = item.detail.trim_start_matches("[tool failed]\n");
            ran.push(Ran { command: rest, output, failed: item.failed(provider), stale: false });
        }
    }
    if !edited {
        ran.clear();
    }
    ran
}

pub fn shown_ran_checks(t: &Thread) -> Vec<Ran<'_>> {
    if t.busy() || t.is_worker() || t.harness.checking.as_ref().is_some_and(|c| !c.command.is_empty()) {
        return vec![];
    }
    ran_checks(&t.items, t.provider)
}

pub fn ran_follow_up(ran: &[Ran]) -> Option<String> {
    if let Some(failed) = ran.iter().find(|r| r.failed && !r.stale) {
        return Some(fix_request(failed.command, failed.output));
    }
    let stale: Vec<&str> = ran.iter().filter(|r| r.stale).map(|r| r.command).collect();
    (!stale.is_empty()).then(|| format!("Files changed after these checks ran. Run them again and fix what fails:\n```\n{}\n```", stale.join("\n")))
}

fn is_check(command: &str) -> bool {
    command.split(['&', ';', '|']).any(|part| {
        let mut words = part.split_whitespace().skip_while(|w| w.contains('=') || matches!(*w, "rtk" | "proxy" | "time"));
        let Some(program) = words.next() else { return false };
        match program.rsplit('/').next().unwrap_or(program) {
            "pytest" | "jest" | "vitest" | "tsc" | "eslint" | "mypy" | "ruff" | "tox" => true,
            "cargo" | "go" | "swift" | "npm" | "pnpm" | "yarn" | "bun" | "npx" | "deno" | "make" | "just" | "gradle" | "gradlew" | "mvn" | "dotnet" => words
                .filter(|w| !w.starts_with(['-', '+']))
                .take(2)
                .any(|w| matches!(w, "test" | "tests" | "nextest" | "clippy" | "check" | "build" | "vet" | "lint" | "typecheck" | "verify" | "pytest" | "jest" | "vitest" | "tsc" | "eslint")),
            _ => false,
        }
    })
}

impl Core {
    pub fn checking(&self, item: &str) -> bool {
        self.checking.lock().unwrap().values().any(|running| running == item)
    }

    pub fn cancel_check(&self, thread: &str) {
        self.checking.lock().unwrap().remove(thread);
    }

    pub fn set_checks_once(&self, thread: &str, once: Option<Checks>) {
        self.edit(thread, |t| t.harness.once = once);
    }

    pub fn set_project_checks(&self, project: &str, checks: Checks) {
        self.update(|st| {
            if let Some(p) = st.projects.iter_mut().find(|p| p.id == project) {
                p.checks = checks;
                self.store.save_meta(st);
            }
        });
    }

    pub(super) fn run_checks(self: &Arc<Self>, thread: &str, turn: u64) {
        let (plan, dir, base, edited, then) = {
            let st = self.lock();
            let Some(t) = st.thread(thread).filter(|t| t.turn == turn) else { return };
            let Some(plan) = t.harness.checking.clone() else { return };
            let dir = thread_dir(&st, t);
            if dir.is_empty() || fix_in(&st, &dir) {
                return;
            }
            let base = last_request(&t.items).and_then(|i| i.snapshot.as_deref()).and_then(|s| s.split('@').next()).map(str::to_owned);
            let then = reviewer(&st, plan.review, t);
            (plan, dir, base, t.harness.edited, then)
        };
        let (core, thread) = (self.clone(), thread.to_string());
        std::thread::spawn(move || {
            let files = base.and_then(|base| crate::git::changed_since(&dir, &base).ok());
            if files.as_ref().map_or(!edited, Vec::is_empty) || !core.still(&thread, turn) {
                return;
            }
            if !plan.command.is_empty() && !core.run_check(&thread, turn, &dir, None, &plan.command, then) {
                return;
            }
            if then.is_none() && plan.review != ReviewBy::Off && core.still(&thread, turn) {
                core.notice(&thread, "Review skipped. No enabled reviewer with a verified different model family.");
            }
            if let (Some(by), Some(files)) = (then, files)
                && core.still(&thread, turn)
            {
                core.second_review(&thread, by, String::new(), files, false);
            }
        });
    }

    fn still(&self, thread: &str, turn: u64) -> bool {
        self.lock().thread(thread).is_some_and(|t| t.turn == turn && !t.busy() && !t.archived)
    }

    fn run_check(&self, thread: &str, turn: u64, dir: &str, item: Option<String>, command: &str, then: Option<Provider>) -> bool {
        self.ensure_loaded(thread);
        let running = Kind::Check { state: Checked::Running, ms: 0, then };
        let fresh = Item::new(running.clone(), command);
        let id = item.unwrap_or_else(|| fresh.id.clone());
        self.checking.lock().unwrap().insert(thread.to_string(), id.clone());
        self.update(|st| {
            let Some(t) = st.thread_mut(thread) else { return };
            match t.item_mut(&id) {
                Some(i) => (i.kind, i.detail) = (running, String::new()),
                None => t.items.push(fresh),
            }
            self.save_thread(t);
        });
        let started = Instant::now();
        let mut pid = None;
        let outcome = run_shell(command, dir, &[], true, CHECK_LIMIT, |spawned| {
            pid = Some(spawned);
            self.add_pid(spawned);
        }, || self.checking.lock().unwrap().get(thread) != Some(&id) || !self.still(thread, turn));
        if let Some(pid) = pid {
            self.remove_pid(pid);
        }
        let (state, detail) = match outcome {
            Ok(out) => (Checked::Passed, out),
            Err((why, out)) if why == "stopped" => (Checked::Stopped, out),
            Err((why, out)) => (Checked::Failed, format!("{why}\n{out}")),
        };
        let ms = started.elapsed().as_millis() as u64;
        self.ensure_loaded(thread);
        self.update(|st| {
            let Some(t) = st.thread_mut(thread) else { return };
            if let Some(i) = t.item_mut(&id) {
                (i.kind, i.detail) = (Kind::Check { state, ms, then }, detail);
                self.save_thread(t);
            }
        });
        let mut checking = self.checking.lock().unwrap();
        if checking.get(thread) == Some(&id) {
            checking.remove(thread);
        }
        state == Checked::Passed
    }

    pub fn rerun_check(self: &Arc<Self>, thread: &str, item: &str) {
        self.ensure_loaded(thread);
        let found = {
            let st = self.lock();
            st.thread(thread).filter(|t| !t.busy() && !t.fixing() && !t.walled && !t.archived).and_then(|t| {
                let at = t.items.iter().position(|i| i.id == item)?;
                let Kind::Check { then, .. } = t.items[at].kind else { return None };
                let dir = thread_dir(&st, t);
                let reviewed = t.items.get(at + 1).is_some_and(|i| matches!(i.kind, Kind::Review { .. }));
                let base = t.items[..at].iter().rev().find(|i| i.kind == Kind::User && i.snapshot.is_some()).and_then(|i| i.snapshot.as_deref()).and_then(|s| s.split('@').next()).map(str::to_owned);
                (!fix_in(&st, &dir)).then(|| (dir, t.turn, t.items[at].text.clone(), then, reviewed, base))
            })
        };
        let Some((dir, turn, command, then, reviewed, base)) = found else { return };
        let (core, thread, item) = (self.clone(), thread.to_string(), item.to_string());
        std::thread::spawn(move || {
            if core.run_check(&thread, turn, &dir, Some(item), &command, then)
                && !reviewed
                && let Some(by) = then
                && let Some(files) = base.and_then(|base| crate::git::changed_since(&dir, &base).ok()).filter(|f| !f.is_empty())
                && core.still(&thread, turn)
            {
                core.second_review(&thread, by, String::new(), files, false);
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tool(text: &str, detail: &str) -> Item {
        let mut i = Item::new(Kind::Tool, text);
        (i.done, i.detail) = (true, detail.into());
        i
    }

    #[test]
    fn auto_review_runs_with_one_provider_and_stays_independent_for_copilot() {
        let dir = crate::core::tests::TestDir::new();
        let core = dir.core();
        let project = core.open_project(dir.0.to_str().unwrap());
        core.update(|st| {
            st.settings.codex.enabled = false;
            st.settings.agy.enabled = false;
        });
        let claude = core.new_thread(&project, Provider::Claude, "claude-sonnet-5-6", None);
        let copilot = core.new_thread(&project, Provider::Copilot, "copilot:auto", None);
        let ask = |id: &str| {
            let st = core.lock();
            reviewer(&st, ReviewBy::Auto, st.thread(id).unwrap())
        };
        assert_eq!(ask(&claude), Some(Provider::Claude));
        assert_eq!(ask(&copilot), None);
        core.edit(&copilot, |t| t.served_models = vec!["gpt-5".into()]);
        assert_eq!(ask(&copilot), Some(Provider::Claude));
        core.edit(&copilot, |t| t.served_models.push("claude-sonnet".into()));
        assert_eq!(ask(&copilot), None);
        let fixed = |id: &str| {
            let st = core.lock();
            reviewer(&st, ReviewBy::Copilot, st.thread(id).unwrap())
        };
        assert_eq!((fixed(&claude), fixed(&copilot)), (None, None));
        core.update(|st| st.settings.copilot.model = "copilot:gpt-5".into());
        assert_eq!((fixed(&claude), fixed(&copilot)), (Some(Provider::Copilot), None));
        core.edit(&copilot, |t| t.served_models = vec!["claude-sonnet".into()]);
        assert_eq!(fixed(&copilot), Some(Provider::Copilot));
        core.edit(&claude, |t| t.walled = true);
        assert_eq!(fixed(&claude), Some(Provider::Copilot));
    }

    #[test]
    fn test_and_build_commands_are_recognised() {
        for yes in ["cargo test -- --test-threads=2", "cd web && npm run lint", "RUST_LOG=1 cargo +nightly clippy", "rtk cargo check", ".venv/bin/pytest -q", "go vet ./..."] {
            assert!(is_check(yes), "{yes}");
        }
        for no in ["git diff", "cargo run", "ls tests", "grep -rn test src", "npm install"] {
            assert!(!is_check(no), "{no}");
        }
    }

    #[test]
    fn a_check_goes_stale_when_files_change_after_it() {
        let asked = Item::new(Kind::User, "fix it");
        let items = vec![asked.clone(), tool("Edit a.rs", ""), tool("Bash cargo test", "ok"), tool("Edit b.rs", "")];
        let ran = ran_checks(&items, Provider::Claude);
        assert_eq!((ran.len(), ran[0].stale, ran[0].failed), (1, true, false));
        let again = [items, vec![tool("Bash cargo test", "[tool failed]\nboom")]].concat();
        let ran = ran_checks(&again, Provider::Claude);
        assert_eq!((ran.len(), ran[0].stale, ran[0].failed, ran[0].output), (1, false, true, "boom"));
        assert!(ran_checks(&[asked, tool("$ cargo test", "ok\nexit 0")], Provider::Codex).is_empty(), "nothing changed");
    }

    #[test]
    fn a_turn_that_changes_files_runs_the_project_check() {
        use crate::core::tests::{thread, TestDir};
        let dir = TestDir::new();
        let repo = dir.0.join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        let cwd = repo.to_str().unwrap().to_string();
        assert!(Command::new("git").args(["init", "-q"]).current_dir(&repo).status().unwrap().success());
        std::fs::write(repo.join("a.txt"), "start").unwrap();
        let (core, id) = thread(&dir);
        core.edit(&id, |t| t.cwd = Some(cwd.clone()));
        let project = core.lock().thread(&id).unwrap().project.clone();
        core.set_project_checks(&project, Checks { command: "grep good a.txt".into(), review: ReviewBy::Off });

        let turn = |text: &str, write: Option<&str>| {
            let tree = crate::git::snapshot(&cwd, Duration::from_secs(10)).unwrap();
            core.edit(&id, |t| {
                let mut asked = Item::new(Kind::User, text);
                asked.snapshot = Some(format!("{tree}@0"));
                t.items.push(asked);
                start_turn(t, text.into());
            });
            if let Some(content) = write {
                std::fs::write(repo.join("a.txt"), content).unwrap();
            }
            let turn = core.lock().thread(&id).unwrap().turn;
            core.end_turn(&id, turn, TurnEnd::Completed(None));
        };
        let checks = || -> Vec<(Checked, String, String)> {
            core.lock().thread(&id).unwrap().items.iter().filter_map(|i| match i.kind {
                Kind::Check { state, .. } => Some((state, i.id.clone(), i.detail.clone())),
                _ => None,
            }).collect()
        };
        let settled = |count: usize| {
            let end = Instant::now() + Duration::from_secs(20);
            while (checks().len() < count || checks().last().is_some_and(|c| c.0 == Checked::Running)) && Instant::now() < end {
                std::thread::sleep(Duration::from_millis(20));
            }
            checks()
        };

        turn("break it", Some("bad"));
        let failed = settled(1);
        assert_eq!((failed.len(), failed[0].0), (1, Checked::Failed), "{failed:?}");
        assert!(failed[0].2.starts_with("exit 1\n"), "{}", failed[0].2);

        std::fs::write(repo.join("a.txt"), "good").unwrap();
        core.rerun_check(&id, &failed[0].1);
        let end = Instant::now() + Duration::from_secs(20);
        while checks()[0].0 != Checked::Passed && Instant::now() < end {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert_eq!((checks().len(), checks()[0].0, checks()[0].2.trim()), (1, Checked::Passed, "good"));

        turn("just a question", None);
        std::thread::sleep(Duration::from_millis(1500));
        assert_eq!(checks().len(), 1, "nothing changed, so nothing runs");
    }
}
