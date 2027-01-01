use super::*;
use std::path::PathBuf;

pub const ORDER: [Provider; Provider::ALL.len()] = [Provider::Claude, Provider::Codex, Provider::Copilot, Provider::Agy];
const UPDATE_LIMIT: Duration = Duration::from_secs(600);
const HOLD_LIMIT: Duration = Duration::from_secs(900);
const ASK_LIMIT: Duration = Duration::from_secs(20);
const TOLD: usize = 1 << 20;

#[derive(Clone, Debug, PartialEq)]
pub enum How {
    Brew { brew: PathBuf, name: &'static str, cask: bool },
    Npm { npm: PathBuf, package: &'static str },
    Own,
    App(String),
    Unknown,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Program {
    pub binary: PathBuf,
    pub version: String,
    pub newest: Option<String>,
    pub how: How,
}

impl Program {
    pub fn can_update(&self) -> bool {
        !matches!(self.how, How::App(_) | How::Unknown)
    }

    pub fn outdated(&self) -> bool {
        let read = |text: &str| crate::update::version(text);
        self.newest.as_deref().and_then(read).zip(read(&self.version)).is_some_and(|(newest, now)| newest > now)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Stage {
    Updating,
    Failed,
    Done,
}

#[derive(Default)]
pub(super) struct Programs {
    found: HashMap<Provider, Program>,
    stage: HashMap<Provider, Stage>,
    held: HashSet<Provider>,
    using: HashMap<Provider, usize>,
    looking: bool,
}

pub(crate) struct Using<'a>(&'a Core, Provider);

impl Drop for Using<'_> {
    fn drop(&mut self) {
        let mut programs = self.0.programs();
        if let Some(count) = programs.using.get_mut(&self.1) {
            *count = count.saturating_sub(1);
        }
    }
}

struct Hold(Arc<Core>, Provider);

impl Drop for Hold {
    fn drop(&mut self) {
        let mut programs = self.0.programs();
        programs.held.remove(&self.1);
        if programs.stage.get(&self.1) == Some(&Stage::Updating) {
            programs.stage.insert(self.1, Stage::Failed);
        }
        drop(programs);
        self.0.program_free.notify_all();
        (self.0.repaint)();
    }
}

fn package(provider: Provider) -> Option<&'static str> {
    match provider {
        Provider::Claude => Some("@anthropic-ai/claude-code"),
        Provider::Codex => Some("@openai/codex"),
        Provider::Copilot => Some("@github/copilot"),
        Provider::Agy => None,
    }
}

fn brew_names(provider: Provider) -> &'static [&'static str] {
    match provider {
        Provider::Claude => &["claude-code", "claude-code@latest"],
        Provider::Codex => &["codex"],
        Provider::Copilot => &["copilot-cli"],
        Provider::Agy => &[],
    }
}

fn writable(path: &Path) -> bool {
    use std::os::unix::ffi::OsStrExt;
    std::ffi::CString::new(path.as_os_str().as_bytes()).is_ok_and(|path| unsafe { libc::access(path.as_ptr(), libc::W_OK) } == 0)
}

fn installed_by(provider: Provider, real: &Path, home: &Path) -> How {
    if let Some(app) = real.ancestors().find(|dir| dir.extension().is_some_and(|end| end == "app") && real.starts_with(dir.join("Contents"))) {
        return How::App(app.file_stem().unwrap_or_default().to_string_lossy().into_owned());
    }
    let shown = real.to_string_lossy();
    for (folder, cask) in [("/Caskroom/", true), ("/Cellar/", false)] {
        let Some((prefix, rest)) = shown.split_once(folder) else { continue };
        let brew = Path::new(prefix).join("bin/brew");
        let wanted = rest.split('/').next().unwrap_or_default();
        return match brew_names(provider).iter().find(|name| **name == wanted) {
            Some(&name) if brew.is_file() && writable(Path::new(&format!("{prefix}{folder}{name}"))) => How::Brew { brew, name, cask },
            _ => How::Unknown,
        };
    }
    if let Some((prefix, rest)) = shown.split_once("/lib/node_modules/") {
        let npm = Path::new(prefix).join("bin/npm");
        return match package(provider).filter(|package| rest.starts_with(&format!("{package}/"))) {
            Some(package) if npm.is_file() && writable(&Path::new(prefix).join("lib/node_modules")) => How::Npm { npm, package },
            _ => How::Unknown,
        };
    }
    let own = match provider {
        Provider::Claude => real.starts_with(home.join(".local/share/claude/versions")),
        Provider::Codex => real.starts_with(home.join(".codex/packages/standalone")),
        Provider::Copilot => real == home.join(".local/bin/copilot"),
        Provider::Agy => real == home.join(".local/bin/agy"),
    };
    if own && real.parent().is_some_and(writable) { How::Own } else { How::Unknown }
}

fn update_command(provider: Provider, program: &Program) -> Option<Command> {
    let (tool, args): (&Path, Vec<&str>) = match (&program.how, provider) {
        (How::Brew { brew, name, cask: true }, _) => (brew.as_path(), vec!["upgrade", "--cask", *name]),
        (How::Brew { brew, name, cask: false }, _) => (brew.as_path(), vec!["upgrade", *name]),
        (How::Npm { npm, .. }, Provider::Claude) => (npm.as_path(), vec!["install", "-g", "@anthropic-ai/claude-code@latest"]),
        (How::Npm { npm, .. }, Provider::Codex) => (npm.as_path(), vec!["install", "-g", "@openai/codex"]),
        (How::Npm { npm, .. }, Provider::Copilot) => (npm.as_path(), vec!["install", "-g", "@github/copilot@latest"]),
        (How::Own, Provider::Codex) => (Path::new("/bin/sh"), vec![]),
        (How::Own, _) => (program.binary.as_path(), vec!["update"]),
        _ => return None,
    };
    let mut command = Command::new(tool);
    let beside = tool.parent().map(|dir| dir.to_string_lossy().into_owned()).unwrap_or_default();
    command.args(args).env("PATH", format!("{beside}:{}", crate::env::login_path())).env("CODEX_NON_INTERACTIVE", "1").current_dir("/");
    if let How::Npm { npm, .. } = &program.how {
        command.arg("--prefix").arg(npm.parent()?.parent()?);
    }
    Some(command)
}

fn words(text: &str) -> Option<String> {
    let bare = |word: &str| word.trim_matches(|c: char| !c.is_ascii_digit()).to_string();
    text.split_whitespace().map(bare).find(|word| crate::update::version(word).is_some())
}

fn version_of(binary: &Path) -> Option<String> {
    let (status, out, _) = crate::env::run_capped(Command::new(binary).arg("--version").env("PATH", crate::env::login_path()), ASK_LIMIT, 1 << 16).ok()?;
    words(&String::from_utf8_lossy(&out)).filter(|_| status.success())
}

fn newest(provider: Provider, how: &How) -> Option<String> {
    let mut ask = match how {
        How::Brew { brew, name, cask } => {
            let mut info = Command::new(brew);
            info.args(["info", "--json=v2", if *cask { "--cask" } else { "--formula" }, *name]).env("PATH", crate::env::login_path());
            info
        }
        _ => crate::update::curl(&format!("https://registry.npmjs.org/{}/latest", package(provider)?), 15, TOLD as u64),
    };
    let (status, out, _) = crate::env::run_capped(&mut ask, ASK_LIMIT, TOLD).ok()?;
    let told: serde_json::Value = serde_json::from_slice(&out).ok().filter(|_| status.success())?;
    let version = match how {
        How::Brew { cask: true, .. } => &told["casks"][0]["version"],
        How::Brew { cask: false, .. } => &told["formulae"][0]["versions"]["stable"],
        _ => &told["version"],
    };
    let version = version.as_str()?.split(',').next()?;
    crate::update::version(version).map(|_| version.to_string())
}

fn run_update(provider: Provider, program: &Program) -> Result<(), String> {
    let mut command = update_command(provider, program).ok_or("no update command")?;
    let ran = if provider == Provider::Codex && program.how == How::Own {
        let script = "https://chatgpt.com/codex/install.sh";
        let (status, script, _) = crate::env::run_capped(&mut crate::update::curl(script, 30, TOLD as u64), ASK_LIMIT * 2, TOLD).map_err(|e| e.to_string())?;
        if !status.success() || script.is_empty() {
            return Err("its install script did not download".into());
        }
        crate::env::run_fed(&mut command, &script, UPDATE_LIMIT, 1 << 16)
    } else {
        crate::env::run_capped(&mut command, UPDATE_LIMIT, 1 << 16)
    };
    let (status, _, err) = ran.map_err(|e| e.to_string())?;
    if status.success() { Ok(()) } else { Err(format!("{status} {}", String::from_utf8_lossy(&err).trim())) }
}

fn look_up(provider: Provider, path: &str) -> Option<Program> {
    let name = provider.name();
    let binary = crate::env::resolve(name, path).or_else(|| crate::env::resolve(name, &format!("~/.local/bin/{name}")))?;
    let version = version_of(&binary)?;
    let real = binary.canonicalize().ok()?;
    let how = installed_by(provider, &real, Path::new(&std::env::var_os("HOME")?));
    Some(Program { newest: newest(provider, &how), binary, version, how })
}

impl Core {
    fn programs(&self) -> MutexGuard<'_, Programs> {
        self.programs.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn program(&self, provider: Provider) -> Option<Program> {
        self.programs().found.get(&provider).cloned()
    }

    pub fn program_stage(&self, provider: Provider) -> Option<Stage> {
        self.programs().stage.get(&provider).copied()
    }

    pub(crate) fn program_held(&self, provider: Provider) -> bool {
        self.programs().held.contains(&provider)
    }

    #[cfg(test)]
    pub(crate) fn set_program(&self, provider: Provider, program: Program) {
        self.programs().found.insert(provider, program);
    }

    pub fn look_for_updates(self: &Arc<Self>) {
        if cfg!(test) || std::mem::replace(&mut self.programs().looking, true) {
            return;
        }
        let core = self.clone();
        std::thread::spawn(move || {
            let paths: Vec<(Provider, String)> = {
                let st = core.lock();
                ORDER.into_iter().filter(|p| st.settings.prefs(*p).enabled).map(|p| (p, st.settings.prefs(p).path.clone())).collect()
            };
            for (provider, path) in paths {
                let found = std::panic::catch_unwind(|| look_up(provider, &path)).ok().flatten();
                let mut programs = core.programs();
                if programs.held.contains(&provider) {
                    continue;
                }
                match found {
                    Some(program) => programs.found.insert(provider, program),
                    None => programs.found.remove(&provider),
                };
                if programs.stage.get(&provider) == Some(&Stage::Done) {
                    programs.stage.remove(&provider);
                }
            }
            core.programs().looking = false;
            (core.repaint)();
        });
    }

    pub fn provider_busy(&self, provider: Provider) -> bool {
        if self.programs().using.get(&provider).is_some_and(|n| *n > 0) {
            return true;
        }
        let ids: Vec<String> = {
            let st = self.lock();
            if st.threads.iter().any(|t| t.provider == provider && t.busy()) {
                return true;
            }
            st.threads.iter().filter(|t| t.provider == provider).map(|t| t.id.clone()).collect()
        };
        match provider {
            Provider::Claude => {
                let claude = self.claude.lock().unwrap();
                ids.iter().any(|id| claude.get(id).is_some_and(|proc| proc.has_background()))
            }
            Provider::Agy => ids.iter().any(|id| !crate::agy::background(self, id).is_empty()),
            Provider::Codex | Provider::Copilot => false,
        }
    }

    pub(crate) fn use_program(&self, provider: Provider) -> Using<'_> {
        let waited = self.program_free.wait_timeout_while(self.programs(), HOLD_LIMIT, |programs| programs.held.contains(&provider));
        let mut programs = waited.unwrap_or_else(|e| e.into_inner()).0;
        *programs.using.entry(provider).or_default() += 1;
        drop(programs);
        Using(self, provider)
    }

    pub(super) fn wait_for_program(self: &Arc<Self>, provider: Provider, thread: &str, turn: u64) -> bool {
        let wanted = || {
            !self.closing.load(Ordering::Acquire) && self.lock().thread(thread).is_some_and(|t| t.turn == turn && t.status == Status::Running)
        };
        if self.program_held(provider) && wanted() {
            self.notice(thread, format!("{} is updating. This starts when it is done.", provider.spoken()));
            let end = Instant::now() + HOLD_LIMIT;
            while self.program_held(provider) && wanted() && Instant::now() < end {
                std::thread::sleep(Duration::from_millis(100));
            }
            self.edit(thread, |_| {});
        }
        if wanted() {
            return true;
        }
        if self.lock().thread(thread).is_some_and(|t| t.turn == turn && t.status == Status::Stopping) {
            self.end_turn(thread, turn, TurnEnd::Stopped(None));
        }
        false
    }

    fn hold_program(self: &Arc<Self>, provider: Provider) -> Option<Hold> {
        let mut programs = self.programs();
        if !programs.held.insert(provider) {
            return None;
        }
        drop(programs);
        let hold = Hold(self.clone(), provider);
        (!self.provider_busy(provider)).then_some(hold)
    }

    pub fn update_program(self: &Arc<Self>, provider: Provider) -> bool {
        let Some(program) = self.program(provider).filter(Program::can_update) else { return false };
        self.update_with(provider, program, |provider, program| {
            run_update(provider, program)?;
            version_of(&program.binary).ok_or_else(|| "it did not start after the update".to_string())
        })
    }

    fn update_with(self: &Arc<Self>, provider: Provider, program: Program, update: impl FnOnce(Provider, &Program) -> Result<String, String> + Send + 'static) -> bool {
        if self.provider_busy(provider) {
            return false;
        }
        let Some(hold) = self.hold_program(provider) else { return false };
        self.programs().stage.insert(provider, Stage::Updating);
        std::thread::spawn(move || {
            let hold = hold;
            let core = hold.0.clone();
            core.end_idle(provider);
            let result = update(provider, &program).and_then(|version| {
                let moved = version != program.version || program.how == How::Own;
                moved.then_some(version).ok_or_else(|| "the version did not change".to_string())
            });
            core.end_idle(provider);
            let mut programs = core.programs();
            match result {
                Ok(version) => {
                    programs.found.insert(provider, Program { newest: program.newest.as_ref().map(|_| version.clone()), version, ..program });
                    programs.stage.insert(provider, Stage::Done);
                }
                Err(why) => {
                    programs.stage.insert(provider, Stage::Failed);
                    drop(programs);
                    core.log_event("program_update_failed", "", serde_json::json!({"provider": provider.name(), "error": why}));
                }
            }
        });
        true
    }

    fn end_idle(self: &Arc<Self>, provider: Provider) {
        if provider == Provider::Codex {
            return codex::reap_idle(self, Duration::ZERO);
        }
        let ids: Vec<String> = self.lock().threads.iter().filter(|t| t.provider == provider).map(|t| t.id.clone()).collect();
        ids.iter().for_each(|id| self.kill_agent(id));
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::TestDir;
    use super::*;

    fn program(how: How) -> Program {
        Program { binary: "/bin/echo".into(), version: "1.0.0".into(), newest: Some("1.10.0".into()), how }
    }

    fn until(ready: impl Fn() -> bool) {
        let end = Instant::now() + Duration::from_secs(5);
        while !ready() {
            assert!(Instant::now() < end, "timed out");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn the_install_is_read_from_the_real_path() {
        let dir = TestDir::new();
        std::fs::create_dir_all(&dir.0).unwrap();
        let root = dir.0.canonicalize().unwrap();
        for made in ["bin", "lib/node_modules", "Caskroom/claude-code@latest", "Cellar/copilot-cli", ".local/bin", ".local/share/claude/versions"] {
            std::fs::create_dir_all(root.join(made)).unwrap();
        }
        let at = |provider, path: &str| installed_by(provider, &root.join(path), &root);
        assert_eq!(at(Provider::Claude, "lib/node_modules/@anthropic-ai/claude-code/cli.js"), How::Unknown, "no npm beside it");
        std::fs::write(root.join("bin/npm"), "").unwrap();
        std::fs::write(root.join("bin/brew"), "").unwrap();
        let (npm, brew) = (root.join("bin/npm"), root.join("bin/brew"));
        assert_eq!(at(Provider::Claude, "lib/node_modules/@anthropic-ai/claude-code/cli.js"), How::Npm { npm, package: "@anthropic-ai/claude-code" });
        assert_eq!(at(Provider::Codex, "lib/node_modules/@someone/codex/cli.js"), How::Unknown);
        assert_eq!(at(Provider::Claude, "Caskroom/claude-code@latest/2.0.0/claude"), How::Brew { brew: brew.clone(), name: "claude-code@latest", cask: true });
        assert_eq!(at(Provider::Copilot, "Cellar/copilot-cli/1.0.0/bin/copilot"), How::Brew { brew, name: "copilot-cli", cask: false });
        assert_eq!(at(Provider::Claude, "Caskroom/claude-code@latest; rm/claude"), How::Unknown);
        assert_eq!(at(Provider::Claude, "Claude.app/Contents/MacOS/claude"), How::App("Claude".into()));
        assert_eq!(at(Provider::Claude, ".local/share/claude/versions/2.0.0"), How::Own);
        assert_eq!(at(Provider::Agy, ".local/bin/agy"), How::Own);
        assert_eq!(at(Provider::Codex, ".bun/install/global/node_modules/@openai/codex/bin/codex.js"), How::Unknown);
    }

    #[test]
    fn each_install_runs_its_own_fixed_command() {
        let said = |provider, how| {
            let command = update_command(provider, &program(how))?;
            Some(std::iter::once(command.get_program()).chain(command.get_args()).map(|part| part.to_string_lossy().into_owned()).collect::<Vec<_>>().join(" "))
        };
        let npm = || How::Npm { npm: "/n/bin/npm".into(), package: "" };
        assert_eq!(said(Provider::Claude, npm()).unwrap(), "/n/bin/npm install -g @anthropic-ai/claude-code@latest --prefix /n");
        assert_eq!(said(Provider::Codex, npm()).unwrap(), "/n/bin/npm install -g @openai/codex --prefix /n");
        assert_eq!(said(Provider::Copilot, npm()).unwrap(), "/n/bin/npm install -g @github/copilot@latest --prefix /n");
        assert_eq!(said(Provider::Codex, How::Brew { brew: "/b/brew".into(), name: "codex", cask: true }).unwrap(), "/b/brew upgrade --cask codex");
        assert_eq!(said(Provider::Codex, How::Own).unwrap(), "/bin/sh");
        for provider in [Provider::Claude, Provider::Agy, Provider::Copilot] {
            assert_eq!(said(provider, How::Own).unwrap(), "/bin/echo update");
        }
        for how in [How::Unknown, How::App("Claude".into())] {
            assert!(Provider::ALL.into_iter().all(|provider| said(provider, how.clone()).is_none()));
        }
    }

    #[test]
    fn versions_compare_by_number_and_unreadable_ones_claim_nothing() {
        assert!(program(How::Own).outdated());
        for newest in [None, Some("1.0.0"), Some("0.9.9"), Some("2.0.0-beta.1")] {
            assert!(!Program { newest: newest.map(str::to_string), ..program(How::Own) }.outdated(), "{newest:?}");
        }
        for (told, version) in [("2.1.358 (Claude Code)", "2.1.358"), ("codex-cli 0.180.0", "0.180.0"), ("GitHub Copilot CLI 1.0.14.", "1.0.14"), ("v1.6.7", "1.6.7")] {
            assert_eq!(words(told).as_deref(), Some(version));
        }
    }

    #[test]
    fn a_command_antigravity_left_running_holds_back_its_update() {
        use std::os::unix::fs::PermissionsExt;
        const FAKE: &str = r#"#!/bin/sh
options='[{"id":"model","currentValue":"gemini-helium","options":[{"value":"gemini-helium"}]}]'
while IFS= read -r line; do
  id=${line#*\"id\":}; id=${id%%[,\}]*}
  case $line in
    *'"method":"session/prompt"'*)
      printf '%s\n' '{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s","update":{"sessionUpdate":"tool_call_update","toolCallId":"b","name":"run_command","rawInput":{"CommandLine":"sleep 900"},"status":"in_progress"}}}'
      result='{"stopReason":"end_turn","usage":{}}';;
    *'"method":"session/'*) result="{\"sessionId\":\"s\",\"modes\":{\"availableModes\":[{\"id\":\"default\"},{\"id\":\"auto\"}]},\"configOptions\":$options}";;
    *) result='{}';;
  esac
  printf '{"jsonrpc":"2.0","id":%s,"result":%s}\n' "$id" "$result"
done
"#;
        let (dir, folder) = (TestDir::new(), TestDir::new());
        let core = dir.core();
        let script = folder.file("agy", FAKE.as_bytes());
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        core.update(|st| (st.settings.agy.enabled, st.settings.agy.path) = (true, script));
        let project = core.open_project(folder.0.to_str().unwrap());
        let id = core.new_thread(&project, Provider::Agy, "default", None);
        assert!(!core.provider_busy(Provider::Agy));
        core.send(&id, "serve it");
        assert!(core.wait_until(Duration::from_secs(20), |st| st.thread(&id).is_some_and(|t| t.turn > 0 && !t.busy())));
        assert!(core.provider_busy(Provider::Agy), "{:?}", core.lock().thread(&id).unwrap().items);
        assert!(!core.update_with(Provider::Agy, program(How::Own), |_, _| Ok("1.10.0".into())));
        core.kill_agent(&id);
        assert!(!core.provider_busy(Provider::Agy));
    }

    #[test]
    fn turns_wait_while_their_program_updates_and_always_go_on() {
        let dir = TestDir::new();
        let core = Core::new(crate::store::Store::open(dir.0.clone()), || {});
        let project = core.open_project(dir.0.to_str().unwrap());
        let id = core.new_thread(&project, Provider::Claude, "default", None);
        let running = |on: bool| core.edit(&id, |t| (t.turn, t.status) = (1, if on { Status::Running } else { Status::Idle }));
        let start = |work: fn(Provider, &Program) -> Result<String, String>| core.update_with(Provider::Claude, program(How::Own), work);

        running(true);
        assert!(!start(|_, _| Ok("1.10.0".into())), "a working agent is never updated");
        assert!(!core.program_held(Provider::Claude));
        running(false);
        let reading = core.use_program(Provider::Claude);
        assert!(!start(|_, _| Ok("1.10.0".into())), "nor one that writes a review or a commit message");
        drop(reading);

        let (release, wait) = std::sync::mpsc::channel::<()>();
        let hold = move |_: Provider, _: &Program| {
            let _ = wait.recv_timeout(Duration::from_secs(5));
            Ok("1.10.0".into())
        };
        assert!(core.update_with(Provider::Claude, program(How::Own), hold));
        assert_eq!(core.program_stage(Provider::Claude), Some(Stage::Updating));
        assert!(!start(|_, _| Ok(String::new())), "one update at a time");
        running(true);
        let (waiting, thread) = (core.clone(), id.clone());
        let turn = std::thread::spawn(move || waiting.wait_for_program(Provider::Claude, &thread, 1));
        until(|| core.lock().thread(&id).unwrap().items.iter().any(|i| i.text.starts_with("Claude is updating")));
        assert!(!turn.is_finished() && core.wait_for_program(Provider::Codex, &id, 1), "another provider goes on");
        release.send(()).unwrap();
        assert!(turn.join().unwrap());
        assert_eq!(core.program_stage(Provider::Claude), Some(Stage::Done));
        assert_eq!(core.program(Provider::Claude).unwrap().version, "1.10.0");

        running(false);
        for broken in [(|_, _| Err("offline".into())) as fn(Provider, &Program) -> Result<String, String>, |_, _| panic!("crash")] {
            assert!(start(broken));
            until(|| !core.program_held(Provider::Claude));
            assert_eq!(core.program_stage(Provider::Claude), Some(Stage::Failed));
            drop(core.use_program(Provider::Claude));
        }

        let hold = core.hold_program(Provider::Claude).unwrap();
        core.edit(&id, |t| (t.turn, t.status) = (2, Status::Stopping));
        assert!(!core.wait_for_program(Provider::Claude, &id, 2), "Stop ends the wait");
        assert!(!core.lock().thread(&id).unwrap().busy());
        drop(hold);
    }
}
