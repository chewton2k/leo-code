use std::sync::OnceLock;

/// PATH from the user's login shell. Apps opened from Finder get only /usr/bin:/bin,
/// which would hide `claude`, `codex`, `git` and `gh` installed via Homebrew, npm or ~/.local.
pub fn login_path() -> &'static str {
    static PATH: OnceLock<String> = OnceLock::new();
    PATH.get_or_init(|| {
        let shell = std::env::var("SHELL").unwrap_or_else(|_| "/bin/zsh".into());
        let out =
            std::process::Command::new(shell).args(["-lic", "printf '\\n__LEO__%s' \"$PATH\""]).stdin(std::process::Stdio::null()).output();
        let from_shell = out.ok().and_then(|o| {
            let s = String::from_utf8_lossy(&o.stdout).into_owned();
            s.rsplit_once("__LEO__").map(|(_, p)| p.trim().to_string())
        });
        from_shell.filter(|p| !p.is_empty()).unwrap_or_else(|| std::env::var("PATH").unwrap_or_default())
    })
}

pub fn which(program: &str) -> bool {
    login_path().split(':').any(|d| std::path::Path::new(d).join(program).is_file())
}
