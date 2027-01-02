use super::*;
use crate::gate::Verdict;
use std::path::PathBuf;

pub(super) const PREFIX: &str = "rule:";
const LOOK: Duration = Duration::from_secs(1);
pub(crate) const LIMIT: Duration = Duration::from_secs(3000);

pub(super) struct Cleared {
    id: String,
    number: u64,
    tool: String,
    input: Value,
    cwd: PathBuf,
    why: &'static str,
}

#[derive(Default)]
pub(super) struct Held {
    waiting: HashMap<String, mpsc::Sender<bool>>,
    cleared: Vec<Cleared>,
}

fn folder(cwd: &str) -> PathBuf {
    Path::new(cwd).canonicalize().unwrap_or_else(|_| cwd.into())
}

fn is_shell(path: &str) -> bool {
    let (folder, name) = path.rsplit_once('/').map_or((None, path), |(folder, name)| (Some(folder), name));
    matches!(name, "sh" | "bash" | "zsh") && folder.is_none_or(|folder| matches!(folder, "/bin" | "/usr/bin" | "/usr/local/bin" | "/opt/homebrew/bin"))
}

fn belongs(st: &crate::state::State, session: &str, cwd: &str) -> Option<(String, u64)> {
    let codex = || st.threads.iter().filter(|t| t.provider == Provider::Codex);
    let owner = codex().find(|t| t.session.as_deref() == Some(session)).or_else(|| codex().find(|t| t.helpers.iter().any(|h| h.id == session)));
    if let Some(owner) = owner {
        return owner.busy().then(|| (owner.id.clone(), owner.turn));
    }
    let cwd = folder(cwd);
    let around: Vec<&Thread> = codex().filter(|t| t.busy() && cwd.starts_with(folder(&thread_dir(st, t)))).collect();
    let here = st.projects.iter().filter(|p| cwd.starts_with(folder(&p.path))).max_by_key(|p| folder(&p.path).as_os_str().len());
    let mut rules = around.iter().map(|t| &t.project).chain(here.map(|p| &p.id)).map(|project| st.rules(project));
    let first = rules.next()?;
    if rules.any(|other| other != first) {
        return None;
    }
    around.into_iter().min_by_key(|t| t.can_remember_command() && !t.ask_push).map(|t| (t.id.clone(), t.turn))
}

fn same_command(ran: &str, cleared: &str) -> bool {
    let mut ran = ran.trim().to_string();
    for _ in 0..4 {
        if ran == cleared.trim() {
            return !ran.is_empty();
        }
        let inner = crate::compact::unwrap(&ran).or_else(|| ran.strip_prefix("rtk ").map(str::to_string)).or_else(|| match &shlex::split(&ran)?[..] {
            [shell, flag, script] if is_shell(shell) && matches!(flag.as_str(), "-c" | "-lc") => Some(script.clone()),
            _ => None,
        });
        match inner {
            Some(inner) => ran = inner.trim().to_string(),
            None => return false,
        }
    }
    false
}

impl Server {
    pub(super) fn let_go(&self, request: &str, allow: bool) -> bool {
        self.held.lock().unwrap().waiting.remove(request).is_some_and(|waits| waits.send(allow).is_ok())
    }

    pub(super) fn cleared(&self, id: &str, number: u64, (tool, input): (&str, &Value), cwd: &str, why: &str) -> bool {
        self.held.lock().unwrap().cleared.iter().any(|c| {
            let same = if tool == "Bash" { same_command(input["command"].as_str().unwrap_or_default(), c.input["command"].as_str().unwrap_or_default()) } else { *input == c.input };
            same && c.id == id && c.number == number && c.tool == tool && c.why == why && c.cwd == folder(cwd)
        })
    }

    fn clear(&self, id: &str, number: u64, (tool, input): (&str, &Value), cwd: &str, why: &'static str) {
        let mut held = self.held.lock().unwrap();
        held.cleared.retain(|c| c.id != id || c.number == number);
        held.cleared.push(Cleared { id: id.into(), number, tool: tool.into(), input: input.clone(), cwd: folder(cwd), why });
    }
}

pub(crate) fn hook(core: &Arc<Core>, asked: &Value) -> Option<String> {
    let (tool, input) = (asked["tool_name"].as_str().unwrap_or_default(), &asked["tool_input"]);
    let (session, cwd) = (asked["session_id"].as_str().unwrap_or_default(), asked["cwd"].as_str().unwrap_or_default());
    if tool.starts_with("mcp__leo__") {
        return None;
    }
    let unchecked = || Some(crate::compact::UNCHECKED.to_string());
    let Some(srv) = core.codex.lock().unwrap().clone() else { return unchecked() };
    let live = srv.turns.lock().unwrap().get(session).map(|turn| (turn.leo_id.clone(), turn.number));
    let known = live.is_some();
    let Some((id, number)) = live.or_else(|| belongs(&core.lock(), session, cwd)) else { return unchecked() };
    let free = if known { core.runs_free(&id) } else { Some(false) };
    let Some(guards) = guards(core, &id, tool, input, cwd, free) else { return unchecked() };
    let why = match core.decide(&id, Verdict::Allow, free, tool, std::slice::from_ref(input), cwd).max(guards) {
        Verdict::Allow => return None,
        Verdict::Block(why) => {
            core.log_event("approval", &id, json!({"how": "block", "rule": why}));
            core.edit_turn(&id, number, |t| t.items.push(Item::new(Kind::Notice, format!("Blocked a command that {why}"))));
            return Some(crate::gate::refusal(why));
        }
        Verdict::Ask(why) => why,
    };
    let command = input["command"].as_str().unwrap_or_default();
    let shell = (tool == "Bash").then(|| crate::state::ShellCommand { provider: Provider::Codex, command: command.into(), cwd: cwd.into(), outside_sandbox: false });
    if srv.cleared(&id, number, (tool, input), cwd, why) || shell.as_ref().is_some_and(|cmd| core.lock().thread(&id).is_some_and(|t| t.command_allowed(cmd))) || ask(core, &srv, &id, number, (tool, input), shell, why) {
        srv.clear(&id, number, (tool, input), cwd, why);
        return None;
    }
    Some("The person was asked and did not allow this. Do the task another way, or say what you need in your reply.".into())
}

fn guards(core: &Arc<Core>, id: &str, tool: &str, input: &Value, cwd: &str, free: Option<bool>) -> Option<Verdict> {
    let (reach, foreign, picks) = (core.reach(id), core.runs_foreign_code(id), core.picks(id));
    let stops = |judge: &dyn Fn() -> Verdict| {
        let judged = crate::gate::under(&picks, judge);
        if matches!(judged, Verdict::Block(_)) || crate::gate::asks_by_rule(judged) { crate::gate::settle(judged, free) } else { Verdict::Allow }
    };
    let command = input["command"].as_str().unwrap_or_default();
    let (project, closed, kind) = {
        let st = core.lock();
        let t = st.thread(id)?;
        let (project, closed) = (thread_dir(&st, t), foreign || t.walled || t.fixing());
        let bounds = crate::gate::Bounds::new(&project, &reach.open).closed(closed).contained();
        let judged = if tool == "Bash" { Verdict::Allow } else { stops(&|| crate::gate::judge_for(t, tool, input, bounds)) };
        let kind = judged.max(crate::gate::publish_guard(t, tool, command)).max(crate::gate::fix_guard(t, tool, input, &project));
        (project, closed, kind)
    };
    if tool != "Bash" {
        return Some(kind);
    }
    let bounds = crate::gate::Bounds::new(&project, &reach.open).closed(closed).contained();
    Some(kind.max(stops(&|| crate::gate::judge_command_in(command, bounds, Some(Path::new(cwd))))))
}

fn ask(core: &Arc<Core>, srv: &Arc<Server>, id: &str, number: u64, (tool, input): (&str, &Value), shell: Option<crate::state::ShellCommand>, why: &str) -> bool {
    let request = format!("{PREFIX}{}", uuid::Uuid::new_v4());
    let (sender, answer) = mpsc::channel();
    srv.held.lock().unwrap().waiting.insert(request.clone(), sender);
    let mut item = Item::new(Kind::Approval { request: request.clone(), answer: None }, crate::claude::approval_title(tool));
    item.detail = match &shell {
        Some(cmd) => format!("{}{why}\n{}", crate::claude::NEEDS_APPROVAL, truncate(&cmd.command, 8192)),
        None => truncate(&format!("{tool}\n{input}"), 8192),
    };
    item.approval_generation = Some(srv.generation);
    core.edit_turn(id, number, |t| {
        if t.status == Status::Stopping {
            return;
        }
        if let Some(cmd) = shell.filter(|_| t.can_remember_command()) {
            t.context.pending_commands.insert(item.id.clone(), cmd);
        }
        t.items.push(item);
        t.status = Status::WaitingApproval;
    });
    let until = std::time::Instant::now() + LIMIT;
    let allowed = loop {
        match answer.recv_timeout(LOOK) {
            Ok(allow) => break allow,
            Err(mpsc::RecvTimeoutError::Disconnected) => break false,
            Err(mpsc::RecvTimeoutError::Timeout) => {
                let open = |t: &Thread| t.active_turn(number) && t.items.iter().any(|i| matches!(&i.kind, Kind::Approval { request: r, answer: None } if *r == request));
                if std::time::Instant::now() > until || !core.lock().thread(id).is_some_and(open) {
                    break false;
                }
            }
        }
    };
    srv.held.lock().unwrap().waiting.remove(&request);
    if !allowed {
        core.edit_turn(id, number, |t| {
            let open = |i: &Item| matches!(i.kind, Kind::Approval { answer: None, .. });
            let Some(at) = t.items.iter().rposition(|i| open(i) && matches!(&i.kind, Kind::Approval { request: r, .. } if *r == request)) else { return };
            let item = t.items[at].id.clone();
            t.items[at].kind = Kind::Approval { request: request.clone(), answer: Some(false) };
            t.context.pending_commands.remove(&item);
            if t.status == Status::WaitingApproval && !t.items.iter().any(open) {
                t.status = Status::Running;
            }
        });
    }
    allowed
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_command_the_person_allowed_is_known_when_codex_asks_to_leave_its_sandbox() {
        let compacted = format!("{}{}", crate::compact::wrapper().unwrap(), crate::compact::quote("aws deploy api"));
        let within = format!("/bin/zsh -lc {}", shlex::try_quote(&compacted).unwrap());
        for ran in ["aws deploy api", "/bin/zsh -lc 'aws deploy api'", "bash -lc 'rtk aws deploy api'", &compacted, &within] {
            assert!(same_command(ran, "aws deploy api"), "{ran}");
        }
        for ran in ["aws deploy api --prod", "/bin/zsh -lc 'rm x; aws deploy api'", "/bin/zsh -lc 'aws deploy api'; rm x", "rm -rf y && sh -c 'aws deploy api'", "docker push x; rtk aws deploy api", "aws deploy", "sh 'aws deploy api'", "./bash -c 'aws deploy api'", "tools/sh -c 'aws deploy api'", ""] {
            assert!(!same_command(ran, "aws deploy api"), "{ran}");
        }
        assert!(!same_command("aws deploy $KEY", "aws deploy '$KEY'"));
        assert!(!same_command("x", ""));
    }

    fn answers(dir: &crate::core::tests::TestDir, body: &str) -> PathBuf {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let file = dir.0.join("fake-hook.json");
        std::fs::write(&file, json!({"port": listener.local_addr().unwrap().port(), "token": "t"}).to_string()).unwrap();
        let reply = format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
        std::thread::spawn(move || {
            use std::io::{Read, Write};
            let (mut stream, _) = listener.accept().unwrap();
            let (mut asked, mut part) = (vec![], [0; 4096]);
            while !asked.ends_with(b"}}") {
                let read = stream.read(&mut part).unwrap();
                assert!(read > 0);
                asked.extend(&part[..read]);
            }
            stream.write_all(reply.as_bytes()).unwrap();
        });
        file
    }

    #[test]
    fn a_command_inside_codexs_sandbox_meets_the_persons_rules() {
        use super::super::tests::{active, fake_server};
        use crate::gate::{Deed, Rule, Say};
        let dir = crate::core::tests::TestDir::new();
        let (core, id) = crate::core::tests::thread(&dir);
        let (srv, _reader) = fake_server();
        *core.codex.lock().unwrap() = Some(srv.clone());
        crate::mcp::start(&core, dir.0.join("mcp")).unwrap();
        let file = core.mcp.get().unwrap().hook_file().unwrap();
        core.edit(&id, |t| (t.turn, t.status, t.provider, t.approvals) = (1, Status::Running, Provider::Codex, Some(true)));
        active(&srv, "s", &id, 1, 1);
        let rule = |text: &str, say| Rule { deed: Deed::Command(text.into()), say };
        core.update(|st| st.settings.rules = vec![rule("docker push", Say::Block), rule("aws deploy", Say::Ask)]);
        let call = |command: &str| json!({"session_id": "s", "cwd": "/tmp", "tool_name": "Bash", "tool_input": {"command": command}});
        let ask = |command: &str| crate::compact::ask_leo(&file, &call(command));
        assert_eq!(ask("ls"), None);
        assert!(ask("docker push a").unwrap().contains("rules"));
        for reads in ["cat ~/.codex/skills/x/SKILL.md", "rtk bulk-read --question \"what is it\" ~/.agents/skills/x/SKILL.md"] {
            assert_eq!(ask(reads), None, "the sandbox decides which files are open: {reads}");
        }
        for allow in [false, true] {
            let said = std::thread::scope(|scope| {
                let asked = scope.spawn(|| ask("aws deploy api"));
                let item = loop {
                    let open = core.lock().thread(&id).unwrap().items.iter().find(|i| matches!(i.kind, Kind::Approval { answer: None, .. })).map(|i| i.id.clone());
                    match open {
                        Some(item) => break item,
                        None => std::thread::sleep(Duration::from_millis(5)),
                    }
                };
                assert_eq!(core.lock().thread(&id).unwrap().status, Status::WaitingApproval);
                core.answer_approval(&id, &item, allow, None);
                asked.join().unwrap()
            });
            assert_eq!(said.is_none(), allow, "{said:?}");
        }
        assert_eq!(ask("aws deploy api"), None, "the same command is not asked about twice in one turn");
        let why = match core.decide(&id, Verdict::Allow, Some(true), "Bash", &[json!({"command": "aws deploy api"})], "/tmp") {
            Verdict::Ask(why) => why,
            other => panic!("{other:?}"),
        };
        let cleared = |command: &str, cwd: &str, why: &str| srv.cleared(&id, 1, ("Bash", &json!({"command": command})), cwd, why);
        assert!(cleared("/bin/zsh -lc 'aws deploy api'", "/tmp", why));
        assert!(!cleared("aws deploy api", "/", why) && !cleared("aws deploy api", "/tmp", "deletes files"));
        core.update(|st| st.settings.rules = vec![rule("aws deploy", Say::Block)]);
        assert!(ask("aws deploy api").unwrap().contains("rules"), "a rule tightened since the answer counts");
        core.update(|st| st.settings.rules.clear());
        assert!(ask("sudo rm -rf /").is_some(), "what Leo never allows is refused inside the sandbox too");
        core.edit(&id, |t| (t.status, t.session) = (Status::Idle, Some("old".into())));
        srv.turns.lock().unwrap().clear();
        assert!(ask("ls").is_some() && crate::compact::ask_leo(&file, &json!({"session_id": "old", "cwd": "/tmp", "tool_name": "Bash", "tool_input": {"command": "ls"}})).is_some(), "a session Leo is not running is refused");
        let project = core.lock().thread(&id).unwrap().project.clone();
        let other = core.new_thread(&project, Provider::Codex, "default", None);
        core.edit(&other, |t| {
            t.status = Status::Running;
            t.helpers = vec![crate::state::Helper { id: "child".into(), ..Default::default() }];
        });
        let root = core.lock().project(&project).unwrap().path.clone();
        let from = |session: &str, cwd: &str| crate::compact::ask_leo(&file, &json!({"session_id": session, "cwd": cwd, "tool_name": "Bash", "tool_input": {"command": "ls"}}));
        assert!(from("old", &root).is_some(), "a session that ended never borrows a busy thread's rules");
        assert_eq!(from("child", "/"), None, "a helper follows its own thread");
        assert_eq!(from("new", &root), None);
        let nested = Path::new(&root).join("nested");
        std::fs::create_dir_all(&nested).unwrap();
        let project = core.open_project(nested.to_str().unwrap());
        assert_eq!(from("new", nested.to_str().unwrap()), None);
        core.update(|st| st.projects.iter_mut().find(|p| p.id == project).unwrap().overrides.rules = vec![rule("ls", Say::Block)]);
        assert!(from("new", nested.to_str().unwrap()).is_some(), "rules that differ leave no safe guess");
        core.codex.lock().unwrap().take();
        assert!(ask("ls").is_some());
        for deny in ["true", "1", "{}", "[]"] {
            assert!(crate::compact::ask_leo(&answers(&dir, &format!("{{\"deny\":{deny}}}")), &call("ls")).is_some(), "{deny}");
        }
        assert_eq!(crate::compact::ask_leo(&answers(&dir, r#"{"deny":null}"#), &call("ls")), None);
        std::fs::write(&file, "{}").unwrap();
        assert!(ask("ls").is_some(), "a command nobody could check does not run");
    }
}
