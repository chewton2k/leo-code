use super::*;
use crate::gate::Verdict;

pub(super) const PREFIX: &str = "rule:";
const LOOK: Duration = Duration::from_secs(1);
pub(crate) const LIMIT: Duration = Duration::from_secs(3000);

pub(super) struct Cleared {
    id: String,
    number: u64,
    tool: String,
    input: Value,
}

#[derive(Default)]
pub(super) struct Held {
    waiting: HashMap<String, mpsc::Sender<bool>>,
    cleared: Vec<Cleared>,
}

fn plain(command: &str) -> String {
    command.chars().filter(|c| !matches!(c, '\'' | '"' | '\\')).collect::<String>().trim().to_string()
}

fn same_command(ran: &str, cleared: &str) -> bool {
    let (ran, cleared) = (plain(ran), plain(cleared));
    !cleared.is_empty() && ran.strip_suffix(&cleared).is_some_and(|before| before.is_empty() || [" -c ", " -lc ", "rtk "].iter().any(|end| before.ends_with(end)))
}

impl Server {
    pub(super) fn let_go(&self, request: &str, allow: bool) -> bool {
        self.held.lock().unwrap().waiting.remove(request).is_some_and(|waits| waits.send(allow).is_ok())
    }

    pub(super) fn cleared(&self, id: &str, number: u64, tool: &str, input: &Value) -> bool {
        self.held.lock().unwrap().cleared.iter().any(|c| {
            let same = if tool == "Bash" { same_command(input["command"].as_str().unwrap_or_default(), c.input["command"].as_str().unwrap_or_default()) } else { *input == c.input };
            same && c.id == id && c.number == number && c.tool == tool
        })
    }

    fn clear(&self, id: &str, number: u64, tool: &str, input: &Value) {
        let mut held = self.held.lock().unwrap();
        held.cleared.retain(|c| c.id != id || c.number == number);
        held.cleared.push(Cleared { id: id.into(), number, tool: tool.into(), input: input.clone() });
    }
}

pub(crate) fn hook(core: &Arc<Core>, asked: &Value) -> Option<String> {
    let (tool, input) = (asked["tool_name"].as_str().unwrap_or_default(), &asked["tool_input"]);
    let (session, cwd) = (asked["session_id"].as_str().unwrap_or_default(), asked["cwd"].as_str().unwrap_or_default());
    let srv = core.codex.lock().unwrap().clone()?;
    let live = srv.turns.lock().unwrap().get(session).map(|turn| (turn.leo_id.clone(), turn.number));
    let known = live.is_some();
    let (id, number) = live.or_else(|| {
        let st = core.lock();
        let inside = |t: &&Thread| t.provider == Provider::Codex && t.busy() && Path::new(cwd).starts_with(thread_dir(&st, t));
        st.threads.iter().find(|t| t.session.as_deref() == Some(session)).or_else(|| st.threads.iter().find(inside)).map(|t| (t.id.clone(), t.turn))
    })?;
    if tool.starts_with("mcp__leo__") || srv.cleared(&id, number, tool, input) {
        return None;
    }
    let free = if known { core.runs_free(&id) } else { Some(false) };
    let why = match core.decide(&id, Verdict::Allow, free, tool, std::slice::from_ref(input), cwd) {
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
    if shell.as_ref().is_some_and(|cmd| core.lock().thread(&id).is_some_and(|t| t.command_allowed(cmd))) || ask(core, &srv, &id, number, (tool, input), shell, why) {
        srv.clear(&id, number, tool, input);
        return None;
    }
    Some("The person was asked and did not allow this. Do the task another way, or say what you need in your reply.".into())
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
    allowed
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_command_the_person_allowed_is_known_when_codex_asks_to_leave_its_sandbox() {
        for ran in ["aws deploy api", "/bin/zsh -lc 'aws deploy api'", "/bin/zsh -lc \"'/Leo' --leo-compact -- sh -c 'aws deploy api'\"", "bash -lc 'rtk aws deploy api'"] {
            assert!(same_command(ran, "aws deploy api"), "{ran}");
        }
        for ran in ["aws deploy api --prod", "/bin/zsh -lc 'rm x; aws deploy api'", "aws deploy", ""] {
            assert!(!same_command(ran, "aws deploy api"), "{ran}");
        }
        assert!(!same_command("x", ""));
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
        assert!(srv.cleared(&id, 1, "Bash", &json!({"command": "/bin/zsh -lc 'aws deploy api'"})));
        std::fs::write(&file, "{}").unwrap();
        assert!(ask("ls").is_some(), "a command nobody could check does not run");
    }
}
