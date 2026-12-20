//! Provider hooks reduce shell output before it enters the model context.

use serde_json::{Value, json};
use std::borrow::Cow;
use std::ffi::OsString;
use std::fs::File;
use std::io::{Read, Seek, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::os::unix::process::ExitStatusExt;
use std::process::Command;

const HOOK: &str = "--leo-hook";
const RUN: &str = "--leo-compact";
/// Successful output longer than this keeps only its first and last `KEEP` lines.
const MAX_LINES: usize = 200;
const KEEP: usize = 80;

/// Runs an internal mode named on the command line and returns its exit code; `None` starts the app.
pub fn cli(args: &[OsString]) -> Option<i32> {
    match args.first()?.to_str()? {
        HOOK => {
            let provider = args.get(1).and_then(|a| a.to_str());
            if matches!(provider, Some("claude" | "codex" | "claude-output")) {
                let input: Value = serde_json::from_reader(std::io::stdin().lock()).unwrap_or(Value::Null);
                let reply = match provider {
                    Some("claude-output") => clean_claude_output(&input),
                    Some("codex") => rewrite(&input, true, rtk_rewrite),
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

fn quote(s: &str) -> String {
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

fn wrapper() -> Option<String> {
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

fn rtk_rewrite(original: &str) -> Option<String> {
    let output = Command::new("rtk").args(["rewrite", "--", original]).output().ok()?;
    if !matches!(output.status.code(), Some(0 | 3)) {
        return None;
    }
    let rewritten = std::str::from_utf8(&output.stdout).ok()?.trim_end();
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
    let simple = !cmd.contains(['\n', ';', '&', '|', '<', '>', '(', ')', '`', '$']);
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
    let status = match command.status() {
        Ok(status) => status,
        Err(e) => {
            eprintln!("leo: could not run {}: {e}", program.to_string_lossy());
            return 127;
        }
    };
    let code = status.code().unwrap_or_else(|| 128 + status.signal().unwrap_or(0));
    if let Some(mut file) = capture {
        // Stop at the current length: a background process may still be writing.
        let len = file.metadata().map_or(u64::MAX, |m| m.len());
        let mut raw = Vec::new();
        let _ = file.rewind();
        let _ = file.take(len).read_to_end(&mut raw);
        let mut stdout = std::io::stdout().lock();
        match std::str::from_utf8(&raw) {
            Ok(text) if !text.contains('\0') => {
                let _ = stdout.write_all(compact(text, code == 0).as_bytes());
            }
            _ => {
                let _ = stdout.write_all(&raw);
            }
        }
    }
    code
}

/// Shorten command output. A failing command keeps every distinct line.
pub fn compact(output: &str, success: bool) -> String {
    let plain = if output.contains('\x1b') { Cow::Owned(strip_ansi(output)) } else { Cow::Borrowed(output) };
    let mut lines = Vec::new();
    let mut rest = plain.lines().filter(|l| !(success && noise(l))).peekable();
    while let Some(line) = rest.next() {
        let mut count = 1;
        while rest.next_if_eq(&line).is_some() {
            count += 1;
        }
        lines.push(Cow::Borrowed(line));
        if count > 1 {
            lines.push(Cow::Owned(format!("(repeated {count} times)")));
        }
    }
    if success && lines.len() > MAX_LINES {
        let omitted = lines.len() - 2 * KEEP;
        lines.splice(KEEP..lines.len() - KEEP, [Cow::Owned(format!("[... {omitted} lines omitted ...]"))]);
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

fn strip_ansi(text: &str) -> String {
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

#[cfg(test)]
mod tests {
    use super::*;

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
        assert_eq!((lines[79], lines[80], lines[81]), ("line 79", "[... 41 lines omitted ...]", "line 121"));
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
        for untouched in ["cd src && cargo test", "cargo test 2>&1", "echo $HOME", "git push", "export A=1", "rtk git status"] {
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
    fn run_returns_the_child_exit_code() {
        let argv = ["sh", "-c", "exit 3"].map(OsString::from);
        assert_eq!(run(&argv), 3);
    }
}
