//! Provider hooks reduce shell output before it enters the model context.

use serde_json::{Value, json};
use std::borrow::Cow;
use std::ffi::OsString;
use std::fs::File;
use std::io::{Read, Seek, Write};
use std::os::unix::fs::{FileExt, OpenOptionsExt};
use std::os::unix::process::ExitStatusExt;
use std::path::Path;
use std::process::{Child, Command, ExitStatus};
use std::sync::mpsc;
use std::time::Duration;

const HOOK: &str = "--leo-hook";
const RUN: &str = "--leo-compact";
/// Successful output longer than this keeps only its first and last `KEEP` lines.
const MAX_LINES: usize = 200;
const KEEP: usize = 80;
pub(crate) const UNCHECKED: &str = "Leo could not check this against the person's rules. Try it once more; if it fails again, say so in your reply.";
const MAX_COMPACT: u64 = 64 << 20;
const HOLD: Duration = Duration::from_secs(55);
const LATEST: Duration = Duration::from_secs(120);
const RTK_TIMEOUT: Duration = Duration::from_secs(3);
const RTK_MAX: usize = 4 << 20;

/// Runs an internal mode named on the command line and returns its exit code; `None` starts the app.
pub fn cli(args: &[OsString]) -> Option<i32> {
    match args.first()?.to_str()? {
        HOOK => {
            let provider = args.get(1).and_then(|a| a.to_str());
            if matches!(provider, Some("claude" | "codex" | "claude-output")) {
                let input: Value = serde_json::from_reader(std::io::stdin().lock()).unwrap_or(Value::Null);
                let reply = match provider {
                    Some("claude-output") => clean_claude_output(&input),
                    Some("codex") => match args.get(2).map_or_else(|| Some(UNCHECKED.to_string()), |file| ask_leo(Path::new(file), &input)) {
                        Some(why) => Some(json!({"hookSpecificOutput": {"hookEventName": "PreToolUse", "permissionDecision": "deny", "permissionDecisionReason": why}})),
                        None => rewrite(&input, true, |command| rtk_rewrite("rtk", command)),
                    },
                    _ => rewrite(&input, false, |_| None),
                };
                if let Some(reply) = reply {
                    let _ = writeln!(std::io::stdout(), "{reply}");
                }
            }
            Some(0)
        }
        RUN => {
            let rest = &args[1..];
            Some(run(if rest.first().is_some_and(|a| a == "--") { &rest[1..] } else { rest }))
        }
        _ => None,
    }
}

pub(crate) fn ask_leo(file: &Path, input: &Value) -> Option<String> {
    let asked = || -> Option<Value> {
        let to: Value = serde_json::from_slice(&std::fs::read(file).ok()?).ok()?;
        let body = input.to_string();
        let mut stream = std::net::TcpStream::connect(("127.0.0.1", to["port"].as_u64()? as u16)).ok()?;
        stream.set_read_timeout(Some(crate::codex::held::LIMIT + Duration::from_secs(60))).ok()?;
        write!(stream, "POST /hook HTTP/1.1\r\nHost: 127.0.0.1\r\nAuthorization: Bearer {}\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}", to["token"].as_str()?, body.len()).ok()?;
        let mut reply = String::new();
        stream.read_to_string(&mut reply).ok()?;
        let (head, body) = reply.split_once("\r\n\r\n")?;
        head.starts_with("HTTP/1.1 200").then(|| serde_json::from_str::<Value>(body).ok()).flatten().filter(|reply| matches!(reply.get("deny"), Some(Value::Null | Value::String(_))))
    };
    match asked() {
        Some(reply) => reply["deny"].as_str().map(str::to_string),
        None => Some(UNCHECKED.into()),
    }
}

pub(crate) fn quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

fn this_exe() -> Option<String> {
    Some(quote(std::env::current_exe().ok()?.to_str()?))
}

/// The Claude `PreToolUse` hook command that runs this binary.
pub fn hook_command() -> Option<String> {
    hook_command_for("claude")
}

/// The `PreToolUse` hook command for `provider` ("claude" or "codex").
pub fn hook_command_for(provider: &str) -> Option<String> {
    Some(format!("{} {HOOK} {provider}", this_exe()?))
}

pub(crate) fn wrapper() -> Option<String> {
    Some(format!("{} {RUN} -- sh -c ", this_exe()?))
}

/// The original command, only when `command` is exactly this binary's wrapper around one quoted word.
pub fn unwrap(command: &str) -> Option<String> {
    let rest = command.strip_prefix(&wrapper()?)?;
    let original = rest.strip_prefix('\'')?.strip_suffix('\'')?.replace("'\\''", "'");
    // Quoting it again must give the same text, so nothing can follow or escape the quoted word.
    (quote(&original) == rest).then_some(original)
}

/// The hook's reply. Claude gets no `permissionDecision`, so leo's gate still judges the command.
/// Codex needs `allow` beside a rewrite, so it only rewrites what the gate allows anyway.
fn rewrite(input: &Value, codex: bool, rtk: impl FnOnce(&str) -> Option<String>) -> Option<Value> {
    let tool = &input["tool_input"];
    // A background command's output is read while it runs, so it must not be held back.
    if input["tool_name"] != "Bash" || tool["run_in_background"] == true {
        return None;
    }
    let original = tool["command"].as_str()?;
    if !worth_compacting(original) {
        return None;
    }
    let allowed = |command: &str| input["cwd"].as_str().is_some_and(|cwd| crate::gate::judge_command(command, cwd) == crate::gate::Verdict::Allow);
    if codex && !allowed(original) {
        return None;
    }
    let command = match rtk(original).filter(|command| !codex || allowed(command)) {
        Some(command) => command,
        None => format!("{}{}", wrapper()?, quote(original)),
    };
    let mut updated = tool.clone();
    updated["command"] = json!(command);
    let mut output = json!({"hookEventName": "PreToolUse", "updatedInput": updated});
    if codex {
        output["permissionDecision"] = json!("allow");
    }
    Some(json!({ "hookSpecificOutput": output }))
}

pub(crate) fn worker_input(cwd: &str, input: &Value) -> Option<Value> {
    let call = json!({"tool_name":"Bash", "tool_input":input, "cwd":cwd});
    let mut result = rewrite(&call, true, |cmd| rtk_rewrite("rtk", cmd))?;
    Some(result["hookSpecificOutput"]["updatedInput"].take())
}

fn rtk_rewrite(program: &str, original: &str) -> Option<String> {
    let (status, stdout, _) = crate::env::run_capped(Command::new(program).args(["rewrite", "--", original]), RTK_TIMEOUT, RTK_MAX).ok()?;
    if !matches!(status.code(), Some(0 | 3)) || stdout.len() == RTK_MAX {
        return None;
    }
    let rewritten = std::str::from_utf8(&stdout).ok()?.trim_end();
    (rewritten.starts_with("rtk ") && !rewritten.contains(['\n', '\r']) && rewritten != original).then(|| rewritten.to_string())
}

fn clean_claude_output(input: &Value) -> Option<Value> {
    let response = &input["tool_response"];
    if input["tool_name"] != "Bash"
        || input["hook_event_name"] != "PostToolUse"
        || input["tool_input"]["run_in_background"] == true
        || response["isImage"] == true
        || response["interrupted"] == true
        || response["exitCode"].as_i64().is_some_and(|code| code != 0)
        || !response["stderr"].as_str()?.is_empty()
    {
        return None;
    }
    let stdout = response["stdout"].as_str()?;
    if stdout.len() < 8_192 || stdout.contains('\0') {
        return None;
    }
    let command = input["tool_input"]["command"].as_str().unwrap_or_default();
    if plain_read(&unwrap(command).unwrap_or_else(|| command.into())) {
        return None;
    }
    let compacted = compact(stdout, true);
    if compacted.len() >= stdout.len() {
        return None;
    }
    let mut output = response.clone();
    output["stdout"] = json!(compacted);
    Some(json!({"hookSpecificOutput": {"hookEventName": "PostToolUse", "updatedToolOutput": output}}))
}

/// One plain command from a tool known for long output. Anything else runs untouched: `sh -c`
/// would drop the Bash tool's persistent `cd` and exports, and its zsh-only syntax.
fn worth_compacting(cmd: &str) -> bool {
    let mut words = cmd.split_whitespace();
    let simple = !cmd.contains(['\n', ';', '&', '|', '<', '>', '(', ')', '`', '$']) && !cmd.contains("**");
    simple
        && match words.next().unwrap_or("") {
            "rg" | "grep" | "cat" | "head" | "tail" | "ls" | "wc" |
            "cargo" | "npm" | "pnpm" | "yarn" | "bun" | "pytest" | "go" | "make" | "gradle" | "mvn" | "tsc" | "jest" | "vitest" | "swift"
            | "xcodebuild" | "pip" | "uv" => true,
            "git" => matches!(words.next(), Some("log" | "diff" | "show" | "status")),
            // The common source-reading form; other sed scripts can write files or execute commands.
            "sed" => words.next() == Some("-n") && words.next().is_some_and(|script| {
                script.trim_matches(['\'', '"']).strip_suffix('p')
                    .is_some_and(|range| !range.is_empty() && range.bytes().all(|c| c.is_ascii_digit() || c == b','))
            }),
            _ => false,
        }
}

fn plain_read(cmd: &str) -> bool {
    let mut reads = false;
    let plain = cmd.split(['\n', ';']).flat_map(|part| part.split("&&")).map(str::trim).filter(|part| !part.is_empty()).all(|part| {
        let mut words = part.split_whitespace();
        let read = !part.contains(['&', '|', '<', '>', '(', ')', '`'])
            && match words.next().unwrap_or("") {
                "cat" | "head" | "tail" => true,
                "sed" => words.next() == Some("-n"),
                "rtk" => words.next() == Some("read"),
                "git" => matches!(words.next(), Some("diff" | "show")),
                "cd" => return true,
                _ => false,
            };
        reads |= read;
        read
    });
    plain && reads
}

/// An already unlinked file for both output streams: it keeps their order, and a background
/// process holding it open cannot stall us as a pipe would.
fn scratch() -> std::io::Result<(File, File, File)> {
    let path = std::env::temp_dir().join(format!("leo-compact-{}", uuid::Uuid::new_v4()));
    let file = File::options().read(true).append(true).create_new(true).mode(0o600).open(&path)?;
    std::fs::remove_file(&path)?;
    let (out, err) = (file.try_clone()?, file.try_clone()?);
    Ok((file, out, err))
}

/// Run `argv`, print its compacted output and return its exit code.
fn run(argv: &[OsString]) -> i32 {
    let Some((program, args)) = argv.split_first() else { return 2 };
    let mut command = Command::new(program);
    command.args(args);
    // Without a scratch file the command writes straight through, uncompacted.
    let capture = scratch().ok().map(|(file, out, err)| {
        command.stdout(out).stderr(err);
        file
    });
    let read = argv.last().and_then(|command| command.to_str()).is_some_and(plain_read);
    let status = command.spawn().and_then(|mut child| match capture {
        Some(file) => show(&mut child, file, HOLD, read, &mut std::io::stdout().lock()),
        None => child.wait(),
    });
    match status {
        Ok(status) => status.code().unwrap_or_else(|| 128 + status.signal().unwrap_or(0)),
        Err(e) => {
            eprintln!("leo: could not run {}: {e}", program.to_string_lossy());
            127
        }
    }
}

fn show(child: &mut Child, file: File, hold: Duration, whole: bool, out: &mut impl Write) -> std::io::Result<ExitStatus> {
    let (done, finished) = mpsc::channel();
    std::thread::scope(|scope| {
        scope.spawn(move || done.send(child.wait()));
        let (mut wait, mut total, mut seen) = (hold, hold, 0);
        let status = loop {
            if let Ok(status) = finished.recv_timeout(wait) {
                break status?;
            }
            let len = file.metadata().map_or(seen, |m| m.len());
            if len > seen {
                seen = len;
                let _ = writeln!(out, "[still running after {} s; latest output:]\n{}", total.as_secs(), latest(&file, len));
                let _ = out.flush();
            }
            wait = total.min(LATEST);
            total += wait;
        };
        if seen > 0 {
            let _ = writeln!(out, "[finished; output from the start:]");
        }
        print_capture(file, status.success(), whole, out);
        Ok(status)
    })
}

fn latest(file: &File, len: u64) -> String {
    let size = len.min(2 * TAIL_BYTES as u64);
    let mut tail = vec![0; size as usize];
    let read = file.read_at(&mut tail, len - size).unwrap_or(0);
    last_lines(&String::from_utf8_lossy(&tail[..read]), 40).join("\n")
}

fn print_capture(mut file: File, success: bool, whole: bool, out: &mut impl Write) {
    // Stop at the current length: a background process may still be writing.
    let len = file.metadata().map_or(u64::MAX, |m| m.len());
    let _ = file.rewind();
    let mut file = file.take(len);
    if whole || len > MAX_COMPACT {
        let _ = std::io::copy(&mut file, out);
        return;
    }
    let mut raw = Vec::new();
    let _ = file.read_to_end(&mut raw);
    match std::str::from_utf8(&raw) {
        Ok(text) if !text.contains('\0') => {
            let _ = out.write_all(compact(text, success).as_bytes());
        }
        _ => {
            let _ = out.write_all(&raw);
        }
    }
}

/// Shorten command output. A failing command keeps every distinct line.
pub fn compact(output: &str, success: bool) -> String {
    let plain = if output.contains('\x1b') { Cow::Owned(strip_ansi(output)) } else { Cow::Borrowed(output) };
    let (mut lines, mut numbers) = (Vec::new(), Vec::new());
    let mut rest = plain.lines().zip(1..).filter(|(l, _)| !(success && noise(l))).peekable();
    while let Some((line, number)) = rest.next() {
        let (mut count, mut last) = (1, number);
        while let Some((_, next)) = rest.next_if(|(l, _)| *l == line) {
            (count, last) = (count + 1, next);
        }
        lines.push(Cow::Borrowed(line));
        numbers.push(number);
        if count > 1 {
            lines.push(Cow::Owned(format!("(repeated {count} times)")));
            numbers.push(last);
        }
    }
    if success && lines.len() > MAX_LINES {
        let tail = lines.len() - KEEP;
        let (from, to): (usize, usize) = (numbers[KEEP], numbers[tail - 1]);
        lines.splice(KEEP..tail, [Cow::Owned(format!("[... lines {from}-{to} omitted; add | sed -n '{from},{}p' to read on ...]", to.min(from + 199)))]);
    }
    let mut out = lines.join("\n");
    if !lines.is_empty() && plain.ends_with('\n') {
        out.push('\n');
    }
    out
}

/// Progress chatter: redrawn lines, cargo's status lines and npm's progress.
fn noise(line: &str) -> bool {
    let text = line.trim_start();
    // Cargo right-aligns its status words, so a real one is indented.
    let cargo = text.len() < line.len() && ["Compiling ", "Downloading ", "Downloaded "].iter().any(|p| text.starts_with(p));
    let npm = text.starts_with("npm http fetch ") || text.starts_with(|c: char| c == '⸨' || ('\u{2800}'..='\u{28ff}').contains(&c));
    line.contains('\r') || cargo || npm
}

pub(crate) fn strip_ansi(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        if c != '\x1b' {
            out.push(c);
            continue;
        }
        match chars.next() {
            // CSI: parameters, then one final byte.
            Some('[') => {
                chars.find(|c| ('@'..='~').contains(c));
            }
            // OSC (titles, links) ends at BEL or ESC \; an unterminated one stops at the line end.
            Some(']') => match chars.find(|c| matches!(*c, '\x07' | '\x1b' | '\n')) {
                Some('\x1b') => {
                    chars.next();
                }
                Some('\n') => out.push('\n'),
                _ => {}
            },
            // Charset selection such as ESC ( B has one more byte.
            Some(' '..='/') => {
                chars.next();
            }
            _ => {}
        }
    }
    out
}

const TAIL_BYTES: usize = 2048;

pub(crate) fn last_lines(output: &str, count: usize) -> Vec<String> {
    let start = output.ceil_char_boundary(output.len().saturating_sub(TAIL_BYTES));
    let tail = &output[start..];
    let tail = if start > 0 { tail.split_once('\n').map_or(tail, |(_, whole)| whole) } else { tail };
    let plain = strip_ansi(tail);
    let mut lines: Vec<String> = plain
        .lines()
        .rev()
        .map(|line| line.trim_end_matches('\r').rsplit('\r').next().unwrap_or_default())
        .map(|line| line.replace('\t', "  ").chars().filter(|c| !c.is_control()).take(400).collect::<String>())
        .filter(|line| !line.trim().is_empty())
        .take(count)
        .collect();
    lines.reverse();
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_last_lines_skip_colors_blanks_and_overwritten_progress() {
        assert_eq!(last_lines("one\n\x1b[32mtwo\x1b[0m\n\n10%\r50%\r90%\r\nthree\n\n", 3), ["two", "90%", "three"]);
        assert_eq!(last_lines("", 3), Vec::<String>::new());
        let long = format!("{}\nend\n", "é".repeat(5000));
        assert_eq!(last_lines(&long, 3), ["end"]);
        assert_eq!(last_lines(&"x".repeat(9000), 3), ["x".repeat(400)]);
    }

    fn numbered(n: usize) -> String {
        (0..n).map(|i| format!("line {i}\n")).collect()
    }

    #[test]
    fn strips_ansi_escapes() {
        let text = "\x1b[1;32mok\x1b[0m \x1b]0;title\x07done\x1b(B\n\x1b]8;;x\x1b\\link\n";
        for success in [true, false] {
            assert_eq!(compact(text, success), "ok done\nlink\n");
        }
    }

    #[test]
    fn collapses_runs_of_identical_lines() {
        assert_eq!(compact("a\nb\nb\nb\na\n", true), "a\nb\n(repeated 3 times)\na\n");
        assert_eq!(compact("x\nx", false), "x\n(repeated 2 times)");
        assert_eq!(compact("", true), "");
    }

    #[test]
    fn drops_progress_noise_only_on_success() {
        let text = "   Compiling leo v0.1\n Downloading crates ...\n  Downloaded serde v1\n10%\r90%\nnpm http fetch GET 200 x\n⠋ idealTree\nCompiling notes\nkept\r\n";
        assert_eq!(compact(text, true), "Compiling notes\nkept\n");
        assert_eq!(compact(text, false).lines().count(), 8);
    }

    #[test]
    fn truncates_long_output_only_on_success() {
        assert_eq!(compact(&numbered(200), true), numbered(200));
        let short = compact(&numbered(201), true);
        let lines: Vec<&str> = short.lines().collect();
        assert_eq!(lines.len(), 161);
        assert_eq!((lines[79], lines[80], lines[81]), ("line 79", "[... lines 81-121 omitted; add | sed -n '81,121p' to read on ...]", "line 121"));
        assert_eq!(compact(&numbered(201), false), numbered(201));
    }

    #[test]
    fn hook_wraps_bash_and_unwrap_restores_it() {
        let command = "cargo test -- 'it'\\''s case'";
        let reply = rewrite(&json!({"tool_name": "Bash", "tool_input": {"command": command, "timeout": 5}}), false, |_| None).unwrap();
        let output = &reply["hookSpecificOutput"];
        assert_eq!(output["hookEventName"], "PreToolUse");
        assert!(output.get("permissionDecision").is_none());
        assert_eq!(output["updatedInput"]["timeout"], 5);
        let wrapped = output["updatedInput"]["command"].as_str().unwrap();
        assert_eq!(unwrap(wrapped).as_deref(), Some(command));
        assert_eq!(unwrap(&format!("{wrapped}; rm -rf /")), None);
        assert_eq!(unwrap(&format!("{wrapped}; echo 'x'")), None);
        assert_eq!(unwrap(command), None);
        assert!(rewrite(&json!({"tool_name": "Read", "tool_input": {"file_path": "a"}}), false, |_| None).is_none());
        for untouched in ["cd src && cargo test", "cargo test 2>&1", "echo $HOME", "git push", "export A=1", "rtk git status", "ls src/**/*.rs"] {
            assert!(rewrite(&json!({"tool_name": "Bash", "tool_input": {"command": untouched}}), false, |_| None).is_none(), "{untouched}");
        }
        assert!(rewrite(&json!({"tool_name": "Bash", "tool_input": {"command": "cargo test", "run_in_background": true}}), false, |_| None).is_none());
        let codex = |command: &str, cwd: Option<&str>| rewrite(&json!({"tool_name": "Bash", "cwd": cwd, "tool_input": {"command": command}}), true, |_| None);
        assert_eq!(codex("cargo test", Some("/tmp")).unwrap()["hookSpecificOutput"]["permissionDecision"], "allow");
        assert!(codex("cargo test", None).is_none(), "no cwd, no allow");
        assert!(codex("cargo publish", Some("/tmp")).is_none(), "what the gate would stop is never allowed by the hook");
        assert!(codex("sed -n '1,300p' src/core.rs", Some("/tmp")).is_some());
        assert!(codex("sed -n 'w changed.txt' src/core.rs", Some("/tmp")).is_none());
    }

    #[test]
    fn codex_uses_rtk_when_it_can_rewrite_a_supported_command() {
        let input = json!({"tool_name": "Bash", "cwd": "/tmp", "tool_input": {"command": "git status --short"}});
        let rtk = |original: &str| Some(format!("rtk {original}"));
        let rewritten = rewrite(&input, true, rtk).unwrap();
        assert_eq!(rewritten["hookSpecificOutput"]["updatedInput"]["command"], "rtk git status --short");
        let fallback = rewrite(&input, true, |_| None).unwrap();
        assert_eq!(unwrap(fallback["hookSpecificOutput"]["updatedInput"]["command"].as_str().unwrap()).as_deref(), Some("git status --short"));
        let mut dangerous = input;
        dangerous["tool_input"]["command"] = json!("cargo publish");
        assert!(rewrite(&dangerous, true, |_| panic!("RTK must not run for a blocked command")).is_none());
    }

    #[test]
    fn huge_output_is_copied_in_pieces_instead_of_loaded() {
        struct Seen {
            total: u64,
            largest: usize,
        }
        impl Write for Seen {
            fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
                self.total += bytes.len() as u64;
                self.largest = self.largest.max(bytes.len());
                Ok(bytes.len())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        let huge = (64 << 20) + 1;
        let (file, ..) = scratch().unwrap();
        file.set_len(huge).unwrap();
        let mut seen = Seen { total: 0, largest: 0 };
        print_capture(file, true, false, &mut seen);
        assert_eq!(seen.total, huge);
        assert!(seen.largest <= 1 << 20, "{} bytes were held at once", seen.largest);

        let (file, mut writer, _) = scratch().unwrap();
        writer.write_all(numbered(500).as_bytes()).unwrap();
        let mut small = Vec::new();
        print_capture(file, true, false, &mut small);
        assert!(String::from_utf8(small).unwrap().contains("[... lines 81-420 omitted; add | sed -n '81,280p' to read on ...]"));
    }

    #[test]
    fn a_plain_file_read_keeps_every_line_and_other_output_does_not() {
        let text = numbered(1200);
        let cleaned = |command: &str| {
            let response = json!({"stdout": text, "stderr": "", "interrupted": false, "isImage": false});
            clean_claude_output(&json!({"tool_name": "Bash", "hook_event_name": "PostToolUse", "tool_input": {"command": command}, "tool_response": response}))
        };
        let wrapped = format!("{}{}", wrapper().unwrap(), quote("cat 'a b.rs'"));
        for read in ["cat src/a.rs", "head -900 a", "tail -n 900 a", "sed -n '1,900p' a", "cd src && cat a.rs; cat b.rs", "rtk read a.rs", "git diff main", "git show HEAD:a.rs", &wrapped] {
            assert!(cleaned(read).is_none(), "{read}");
        }
        for other in ["cargo test", "git log", "cat a | grep line", "rg line", "cd src", "cat a && cargo test", ""] {
            let reply = cleaned(other).unwrap_or_else(|| panic!("{other}"));
            let kept = reply["hookSpecificOutput"]["updatedToolOutput"]["stdout"].as_str().unwrap();
            assert!(kept.contains("line 79\n[... lines 81-1120 omitted; add | sed -n '81,280p' to read on ...]\nline 1120\n"), "{other}");
        }
    }

    #[test]
    fn the_marker_names_lines_of_the_original_output() {
        let text = format!("   Compiling a\nsame\nsame\n{}", numbered(300));
        assert!(compact(&text, true).contains("line 77\n[... lines 82-223 omitted; add | sed -n '82,223p' to read on ...]\nline 220\n"), "{}", compact(&text, true));
    }

    #[test]
    fn a_hung_rtk_falls_back_instead_of_holding_the_command() {
        use std::os::unix::fs::PermissionsExt;
        struct Script(std::path::PathBuf);
        impl Drop for Script {
            fn drop(&mut self) {
                let _ = std::fs::remove_file(&self.0);
            }
        }
        let script = |body: &str| {
            let script = Script(std::env::temp_dir().join(format!("leo-rtk-{}", uuid::Uuid::new_v4())));
            std::fs::write(&script.0, format!("#!/bin/sh\n{body}\n")).unwrap();
            std::fs::set_permissions(&script.0, std::fs::Permissions::from_mode(0o755)).unwrap();
            script
        };
        let working = script("echo rtk git status");
        assert_eq!(rtk_rewrite(working.0.to_str().unwrap(), "git status").as_deref(), Some("rtk git status"));
        let hung = script("exec sleep 12");
        let started = std::time::Instant::now();
        assert_eq!(rtk_rewrite(hung.0.to_str().unwrap(), "git status"), None);
        assert!(started.elapsed() < std::time::Duration::from_secs(9), "{:?}", started.elapsed());
    }

    #[test]
    fn claude_replaces_only_large_completed_text_output() {
        let stdout = "long tool output repeated many times\n".repeat(300);
        let mut input = json!({
            "tool_name": "Bash", "hook_event_name": "PostToolUse",
            "tool_response": {"stdout": stdout, "stderr": "", "interrupted": false, "isImage": false, "exitCode": 0}
        });
        let reply = clean_claude_output(&input).unwrap();
        let output = &reply["hookSpecificOutput"]["updatedToolOutput"];
        assert!(output["stdout"].as_str().unwrap().contains("(repeated 300 times)"));
        assert_eq!(output["exitCode"], 0);
        assert_eq!(output["stderr"], "");
        for (field, value) in [("stderr", json!("permission denied")), ("interrupted", json!(true)), ("isImage", json!(true)), ("exitCode", json!(1)), ("stdout", json!("small"))] {
            let mut skipped = input.clone();
            skipped["tool_response"][field] = value;
            assert!(clean_claude_output(&skipped).is_none(), "{field}");
        }
        input["tool_input"] = json!({"run_in_background": true});
        assert!(clean_claude_output(&input).is_none());
    }

    #[test]
    fn the_shell_reads_a_quoted_word_back_unchanged() {
        let text = "a 'b' \"c\" $d `e` \\f\ng";
        let out = Command::new("sh").args(["-c", &format!("printf %s {}", quote(text))]).output().unwrap();
        assert_eq!(String::from_utf8_lossy(&out.stdout), text);
    }

    #[test]
    fn a_long_command_shows_its_latest_lines_while_it_runs_and_the_short_form_at_the_end() {
        struct Opens(std::path::PathBuf, Vec<u8>);
        impl Write for Opens {
            fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
                File::create(&self.0)?;
                self.1.extend_from_slice(bytes);
                Ok(bytes.len())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        let dir = crate::core::tests::TestDir::new();
        let seen = std::path::PathBuf::from(dir.file("other", b"")).with_file_name("seen");
        let (file, out, err) = scratch().unwrap();
        let waits = "seq 1 5000; echo started; n=0; while [ ! -e \"$0\" ]; do n=$((n+1)); [ $n -gt 100 ] && exit 9; sleep 0.05; done; echo end";
        let mut child = Command::new("sh").args(["-c", waits]).arg(&seen).stdout(out).stderr(err).spawn().unwrap();
        let mut shown = Opens(seen, vec![]);
        let status = show(&mut child, file, Duration::from_millis(300), false, &mut shown).unwrap();
        let text = String::from_utf8(shown.1).unwrap();
        let (running, finished) = text.split_once("[finished; output from the start:]\n").unwrap();
        assert!(status.success() && running.starts_with("[still running after 0 s; latest output:]\n") && running.ends_with("5000\nstarted\n"), "{running}");
        assert_eq!(running.lines().count(), 41);
        assert!(finished.starts_with("1\n2\n") && finished.contains(" omitted; ") && finished.ends_with("5000\nstarted\nend\n"), "{finished}");
        assert!(finished.lines().count() < 170);
    }

    #[test]
    fn run_returns_the_child_exit_code() {
        let argv = ["sh", "-c", "exit 3"].map(OsString::from);
        assert_eq!(run(&argv), 3);
    }
}
