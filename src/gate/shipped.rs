use super::*;
use std::cell::RefCell;

pub(super) const ASKED: &str = "is on your ask-first list";

#[derive(Clone, Copy, Debug, PartialEq)]
enum Usual {
    Blocked,
    Asks,
    AsksUnlessFree,
    Unreadable,
    Unresolved,
    Locked,
}

#[derive(Debug)]
pub struct Shipped {
    pub key: &'static str,
    pub title: &'static str,
    pub example: &'static str,
    usual: Usual,
    reasons: &'static [&'static str],
}

const fn group(key: &'static str, usual: Usual, title: &'static str, example: &'static str, reasons: &'static [&'static str]) -> Shipped {
    Shipped { key, title, example, usual, reasons }
}

pub static SHIPPED: &[Shipped] = &[
    group("root", Usual::Blocked, "Run as root", "sudo", &["needs root"]),
    group("disks", Usual::Blocked, "Erase or format a disk", "diskutil, mkfs, dd", &["formats a disk", "changes disks", "writes to a device", "writes raw disk data", "deletes the whole disk"]),
    group("piped", Usual::Blocked, "Run a script straight from the internet", "curl … | sh", &["runs a script downloaded from the internet"]),
    group("outside", Usual::Blocked, "Delete or move files outside the project", "rm -rf ~/other", &[
        "deletes files outside the project", "moves files outside the project", "changes permissions outside the project",
        "runs inline code that deletes or moves files outside the project", "runs inline code that deletes or moves files in your home folder",
    ]),
    group("project", Usual::Blocked, "Move the project or its history", "mv .git", &["moves the project or its history", "runs inline code that deletes or moves the project or its history"]),
    group("repository", Usual::Blocked, "Delete a GitHub repository", "gh repo delete", &["deletes a GitHub repository"]),
    group("system", Usual::Blocked, "Change system settings", "launchctl, csrutil", &["changes system services", "changes system integrity protection", "changes firmware settings", "deletes system preferences"]),
    group("power", Usual::Blocked, "Shut down or restart the Mac", "shutdown, reboot", &["shuts the Mac down", "restarts the Mac"]),
    group("programs", Usual::Blocked, "Close every program", "kill -9 -1", &["stops every program you have open", "is a fork bomb"]),
    group("wipes", Usual::Blocked, "Delete saved passwords or scheduled jobs", "crontab -r", &["deletes keychain items", "deletes scheduled jobs"]),
    group("keys", Usual::Locked, "Your SSH keys, logins and shell files", "~/.ssh, ~/.zshrc", &["touches your SSH keys, shell or agent config", "edits your SSH keys, shell or agent config"]),
    group("leo", Usual::Locked, "Leo's own data and these rules", "", &["touches Leo's phone access or agent tokens", "touches Leo's saved state", "edits leo's own data"]),
    group("delete", Usual::Asks, "Delete everything in the project", "rm -rf *, git clean", &["deletes files", "deletes untracked files"]),
    group("unclear", Usual::Unresolved, "Delete a path Leo can't check", "rm -rf $DIR", &[UNRESOLVED]),
    group("discard", Usual::Asks, "Throw away uncommitted work", "git reset --hard", &["discards uncommitted work", "deletes stashed work"]),
    group("force", Usual::Asks, "Force push", "git push --force", &["rewrites or deletes remote history"]),
    group("database", Usual::Asks, "Delete database data", "DROP TABLE", &["deletes database data"]),
    group("cloud", Usual::Asks, "Delete cloud data", "terraform destroy", &[DELETES_CLOUD]),
    group("github", Usual::Asks, "Delete something on GitHub", "gh release delete", &["deletes a release", "deletes something on GitHub"]),
    group("publish", Usual::Asks, "Publish a package", "npm publish", &["publishes a package"]),
    group("settings", Usual::Asks, "Change secrets, agent settings or Git hooks", ".env, .claude", &["touches repo metadata, agent config or secrets", "edits repo metadata, agent config or secrets"]),
    group("passwords", Usual::Asks, "Read saved passwords", "security export", &["reads your saved passwords"]),
    group("chats", Usual::Asks, "Read your past chats and agent setup", "~/.claude/projects", &["reads your agent setup or past chats"]),
    group("jobs", Usual::Asks, "Change scheduled jobs", "crontab", &["changes scheduled jobs"]),
    group("triggers", Usual::Asks, "Start agents in the cloud", "", &["makes something run on its own in the cloud"]),
    group("rebase", Usual::AsksUnlessFree, "Rewrite local history", "git rebase", &["rewrites history"]),
    group("branch", Usual::AsksUnlessFree, "Delete a branch", "git branch -d", &["deletes a branch"]),
    group("lease", Usual::AsksUnlessFree, "Replace its own branch on GitHub", "--force-with-lease", &["replaces this branch on GitHub"]),
    group("kill", Usual::AsksUnlessFree, "Stop programs", "pkill, kill -9", &["kills processes"]),
    group("docker", Usual::AsksUnlessFree, "Delete containers", "docker rm", &["deletes containers", "deletes Docker data"]),
    group("edits", Usual::AsksUnlessFree, "Edit files outside the project", "", &["edits a file outside the project"]),
    group("sandbox", Usual::AsksUnlessFree, "Run outside the sandbox", "", &["runs outside the sandbox"]),
    group("unreadable", Usual::Unreadable, "Commands Leo can't read", "", UNREADABLE),
];

impl Shipped {
    pub fn deed(&self) -> Deed {
        Deed::Shipped(self.key.into())
    }

    pub fn locked(&self) -> bool {
        self.usual == Usual::Locked
    }

    pub fn takes(&self, say: Say) -> bool {
        match self.usual {
            Usual::Locked => false,
            Usual::Unreadable | Usual::Unresolved => say != Say::Allow,
            _ => true,
        }
    }

    pub(super) fn says(&self, asks_first: bool) -> Say {
        match self.usual {
            Usual::Blocked | Usual::Locked => Say::Block,
            Usual::Asks | Usual::Unresolved => Say::Ask,
            Usual::AsksUnlessFree if asks_first => Say::Ask,
            Usual::AsksUnlessFree => Say::Allow,
            Usual::Unreadable if asks_first => Say::Ask,
            Usual::Unreadable => Say::Block,
        }
    }
}

pub fn shipped(deed: &Deed) -> Option<&'static Shipped> {
    let Deed::Shipped(key) = deed else { return None };
    SHIPPED.iter().find(|group| group.key == key)
}

#[derive(Clone, Default)]
pub struct Picks {
    says: Vec<(&'static Shipped, Say)>,
    only_stricter: bool,
    sandboxed: bool,
}

impl Picks {
    pub fn new(rules: &[Rule], only_stricter: bool) -> Self {
        let says = rules.iter().filter_map(|rule| Some((shipped(&rule.deed)?, rule.say))).filter(|(group, say)| group.takes(*say)).collect();
        Picks { says, only_stricter, sandboxed: false }
    }

    pub fn sandboxed(self) -> Self {
        Picks { sandboxed: true, ..self }
    }

    fn apply(&self, verdict: Verdict) -> Verdict {
        let (Verdict::Ask(why) | Verdict::Block(why)) = verdict else { return verdict };
        let usual = if self.sandboxed && matches!(verdict, Verdict::Ask(_)) && why != ASKED { Verdict::Allow } else { verdict };
        let Some((_, say)) = self.says.iter().find(|(group, _)| group.reasons.contains(&why)) else { return usual };
        let asks_already = matches!(verdict, Verdict::Ask(_)) && !UNREADABLE.contains(&why);
        match say {
            Say::Block => Verdict::Block(REFUSED),
            Say::Ask if asks_already || !self.only_stricter => Verdict::Ask(ASKED),
            Say::Allow if !self.only_stricter => Verdict::Allow,
            _ => usual,
        }
    }
}

thread_local! {
    static NOW: RefCell<Picks> = RefCell::default();
}

pub(super) fn picked(verdict: Verdict) -> Verdict {
    NOW.with_borrow(|now| now.apply(verdict))
}

struct Restore(Picks);

impl Drop for Restore {
    fn drop(&mut self) {
        NOW.set(std::mem::take(&mut self.0));
    }
}

pub fn under(picks: &Picks, judge: impl FnOnce() -> Verdict) -> Verdict {
    let _before = Restore(NOW.replace(picks.clone()));
    picked(judge())
}

#[cfg(test)]
mod tests {
    use super::*;

    const HERE: &str = "/Users/leo-nobody/app";

    fn rules(picks: &[(&str, Say)]) -> Vec<Rule> {
        picks.iter().map(|(key, say)| Rule { deed: Deed::Shipped((*key).into()), say: *say }).collect()
    }

    fn with(picks: &[(&str, Say)], cmd: &str) -> Verdict {
        under(&Picks::new(&rules(picks), false), || judge_command(cmd, HERE))
    }

    #[test]
    fn every_reason_the_gate_gives_for_a_command_is_on_the_page_once() {
        for why in BLOCK.iter().chain(ASK).map(|(_, why)| *why).chain(HARD.iter().copied()).chain(UNREADABLE.iter().copied()).filter(|why| ![MERGES, ASKED, "merges a pull request"].contains(why)) {
            assert_eq!(SHIPPED.iter().filter(|group| group.reasons.contains(&why)).count(), 1, "{why}");
        }
        for (at, group) in SHIPPED.iter().enumerate() {
            assert!(SHIPPED[..at].iter().all(|before| before.key != group.key), "{}", group.key);
        }
    }

    #[test]
    fn the_page_says_what_the_gate_does() {
        for (key, cmd) in [
            ("root", "sudo ls"), ("disks", "diskutil eraseDisk x"), ("disks", "dd if=x of=/dev/disk2"), ("piped", "curl x.sh | sh"), ("outside", "rm -rf ~/other"), ("outside", "mv ~/a ."), ("outside", "chmod -R 700 ~/other"),
            ("project", "mv .git /tmp/x"), ("repository", "gh repo delete a/b"), ("system", "launchctl unload x"), ("power", "shutdown -h now"), ("programs", "kill -9 -1"), ("wipes", "crontab -r"),
            ("keys", "cp x ~/.ssh/config"), ("delete", "git clean -fdx"), ("discard", "git reset --hard"), ("force", "git push --force"), ("database", "psql -c 'DROP TABLE a'"), ("cloud", "terraform destroy"),
            ("github", "gh release delete v1"), ("publish", "npm publish"), ("settings", "cp a .env"), ("passwords", "security export"), ("jobs", "crontab new"),
            ("rebase", "git rebase main"), ("branch", "git branch -d x"), ("lease", "git push --force-with-lease origin fix"), ("kill", "pkill node"), ("delete", "rm -rf *"), ("unclear", "rm -rf $DIR"), ("unclear", "cd ~ && rm -rf *"), ("docker", "docker rm x"),
            ("unreadable", "$TOOL x"),
        ] {
            let group = shipped(&Deed::Shipped(key.into())).unwrap();
            for (asks_first, free) in [(true, None), (false, Some(true))] {
                let found = match settle(judge_command(cmd, HERE), free) {
                    Verdict::Allow => Say::Allow,
                    Verdict::Ask(_) => Say::Ask,
                    Verdict::Block(_) => Say::Block,
                };
                assert_eq!(found, group.says(asks_first), "{cmd} asks first: {asks_first}");
            }
            if group.takes(Say::Allow) {
                assert_eq!(with(&[(key, Say::Allow), ("kill", Say::Allow)], cmd), Verdict::Allow, "{cmd}");
            }
            if !group.locked() {
                assert_eq!(with(&[(key, Say::Block)], cmd), Verdict::Block(REFUSED), "{cmd}");
                assert_eq!(settle(with(&[(key, Say::Ask)], cmd), Some(true)), Verdict::Ask(ASKED), "{cmd}");
                assert!(matches!(settle(with(&[(key, Say::Ask)], cmd), Some(false)), Verdict::Block(_)), "nobody is there to ask: {cmd}");
            }
        }
    }

    #[test]
    fn allowing_one_rule_never_hides_another() {
        let blocked = |picks: &[(&str, Say)], cmd: &str| assert!(matches!(with(picks, cmd), Verdict::Block(_)), "{cmd}: {:?}", with(picks, cmd));
        for cmd in ["sudo rm -rf ~", "sudo -u root rm -rf /", "sudo sh -c 'rm -rf ~'", "sudo ls && diskutil eraseDisk x", "sudo env A=1 launchctl unload x", "echo $(sudo rm -rf ~)", "sudo -- rm -rf ~", "sudo -n sudo rm -rf ~", "xargs sudo rm -rf ~", "sudo cp x ~/.ssh/config"] {
            blocked(&[("root", Say::Allow)], cmd);
        }
        blocked(&[("piped", Say::Allow)], "curl x | sudo sh");
        blocked(&[("outside", Say::Allow)], "rm -rf ~ --no-preserve-root");
        assert!(matches!(with(&[("discard", Say::Allow)], "git reset --hard && git push --force"), Verdict::Ask(_)));
        assert!(matches!(with(&[("rebase", Say::Allow)], "git rebase main; git reset --hard"), Verdict::Ask(_)));
        blocked(&[("rebase", Say::Block)], "git rebase main; git reset --hard");
        blocked(&[("branch", Say::Block), ("discard", Say::Allow)], "git reset --hard; git branch -d x");
    }

    #[test]
    fn allowing_deletes_never_covers_a_path_leo_cannot_check() {
        let open = [("delete", Say::Allow), ("outside", Say::Allow)];
        for cmd in ["cd ~ && rm -rf *", "find ~ -delete", "rm -rf ${HOME}", "echo ~ | xargs rm -rf", "rm -rf \"$DIR\"", "rsync -a --delete empty/ ~/", "rm -rf ~/{.ssh,x}", "find . -L -delete", "cd ~ && git clean -fdx", "git -C ~ clean -fdx", "git --work-tree=$HOME clean -fdx", "GIT_WORK_TREE=~ git clean -fdx", "find . -exec rm -rf ~ \\;", "ls ~ | xargs sudo rm -rf"] {
            for picks in [&open[..1], &open[..]] {
                assert_ne!(with(picks, cmd), Verdict::Allow, "{cmd}");
            }
        }
        for cmd in ["rm -rf *", "git clean -fdx", "find . -delete"] {
            assert!(matches!(judge_command(cmd, HERE), Verdict::Ask(_)), "{cmd}");
            assert_eq!(with(&open[..1], cmd), Verdict::Allow, "{cmd}");
        }
    }

    #[test]
    fn allowing_deletes_outside_the_project_never_covers_a_folder_with_your_keys_in_it() {
        let open = [("delete", Say::Allow), ("outside", Say::Allow), ("root", Say::Allow)];
        for cmd in ["rm -rf ~", "rm -rf ~/", "rm -rf ~/*", "rm -rf ~/.*", "rm -rf /", "rm -rf /Users", "rm -rf ~/x/..", "rm -rf $HOME", "rm -rf ~/Library", "rm -rf ~/LIBRARY/app*", "rm -rf ~/.config", "mv ~/Library /tmp/x", "chmod -R 777 ~", "sudo rm -rf ~", "rm -rf ~/Library/Keychains/*", "rm ~/Library/Keychains/login.keychain-db", "mv ~/Library/Keychains/login.keychain-db /tmp/k", "rm -rf ~/Library/LaunchAgents/*", "rm -rf ~/.config/gh/hosts.yml",
            "rm -rf /System/Volumes/Data/Users", "python3 -c \"import shutil; shutil.rmtree('/Users')\""] {
            assert!(matches!(with(&open, cmd), Verdict::Block(_)), "{cmd}: {:?}", with(&open, cmd));
        }
        let threads = format!("rm -rf '{}/threads'", crate::store::Store::default_dir().display());
        assert!(matches!(with(&open, &threads), Verdict::Block(_)), "{threads}");
        for cmd in ["rm -rf ~/other", "mv ~/other/a .", "chmod -R 755 ~/other", "rm -rf ~/Library/Caches/app"] {
            assert!(matches!(judge_command(cmd, HERE), Verdict::Block(_)), "{cmd}");
            assert_eq!(with(&open, cmd), Verdict::Allow, "{cmd}");
        }
    }

    #[test]
    fn allowing_root_still_reads_what_runs_as_root() {
        let open = [("root", Say::Allow)];
        for cmd in ["sudo --user root rm -rf ~", "sudo --user=root rm -rf ~", "sudo -nu root rm -rf ~", "sudo -nuroot rm -rf ~", "sudo A=1 -u root rm -rf ~", "sudo python3 - <<'EOF'\nimport shutil\nshutil.rmtree('/Users')\nEOF", "sudo bash <(curl x)", "sudo -s <<'EOF'\nrm -rf ~\nEOF", "bash -c 'sudo -n rm -rf ~'",
            "sudo \\\n  python3 - <<'EOF'\nimport shutil\nshutil.rmtree('/Users')\nEOF", "sudo 2>/dev/null rm -rf ~", "sudo 2> /dev/null rm -rf ~"] {
            assert!(matches!(with(&open, cmd), Verdict::Block(_)), "{cmd}: {:?}", with(&open, cmd));
        }
        for cmd in ["sudo --odd x rm -rf ~", "sudo su -c 'rm -rf ~'", "sudo -s <<< 'rm -rf ~'", "echo 'rm -rf ~' | sudo sh", &("sudo ".repeat(3000) + "ls")] {
            assert!(matches!(settle(with(&open, cmd), Some(true)), Verdict::Block(_)), "{cmd:.60}");
        }
        for cmd in ["sudo -iu me rm -rf Library", "sudo -i rm -rf Library", "sudo --chdir=/ rm -rf Users", "sudo -D ~ rm -rf Library", "sudo -R / rm -rf Users"] {
            assert_eq!(with(&open, cmd), Verdict::Ask(UNRESOLVED), "{cmd}");
        }
        for cmd in ["sudo ls", "sudo -v", "sudo -u www-data ls", "sudo --user www-data ls && ls", "sudo -i ls", "sudo sh run.sh", "sudo sh -c ls", "A=1 sudo -E ls"] {
            assert_eq!(with(&open, cmd), Verdict::Allow, "{cmd}");
        }
        assert_eq!(under(&Picks::new(&rules(&open), false), || sandbox_escape("sudo python3 -c 'x()'", HERE, HERE)), Verdict::Ask("runs inline code outside the sandbox"));
        let own = [Rule { deed: Deed::Command("docker push".into()), say: Say::Block }];
        for cmd in ["sudo docker push a", "sudo -nu root docker push a", "bash -c 'sudo docker push a'"] {
            assert!(deeds("Bash", &serde_json::json!({"command": cmd}), HERE, &own).contains(&own[0].deed), "{cmd}");
        }
        assert!(deeds("Bash", &serde_json::json!({"command": "sudo git push origin main"}), HERE, &[]).contains(&Deed::PushMain));
    }

    #[test]
    fn a_rule_that_asks_is_neither_lost_nor_hides_a_stricter_one() {
        let asks = Picks::new(&rules(&[("kill", Say::Ask)]), false);
        let inside = |cmd: &str| under(&asks.clone().sandboxed(), || judge_command(cmd, HERE));
        for cmd in ["pkill node", "rm -rf * && pkill node", "$TOOL x; pkill node"] {
            assert_eq!(inside(cmd), Verdict::Ask(ASKED), "{cmd}");
        }
        assert_eq!(inside("rm -rf * && git rebase main"), Verdict::Allow);
        let bounds = Bounds::new(HERE, &[]).contained();
        for cmd in ["python3 - <<'EOF'\nimport os,glob\nfor f in glob.glob('out/*.png'):\n    os.rename(f, f.split('/')[-1])\nEOF", "node -e \"const fs=require('fs'); fs.rmSync('a'.replace('/', '-'))\""] {
            assert_eq!(under(&Picks::default().sandboxed(), || judge_command_in(cmd, bounds, Some(Path::new(HERE)))), Verdict::Allow, "{cmd}");
        }
        assert!(matches!(inside("rm -rf ~; pkill node"), Verdict::Block(_)));
        assert!(matches!(settle(with(&[("kill", Say::Ask)], "pkill node; $TOOL x"), Some(true)), Verdict::Block(_)));
    }

    #[test]
    fn leos_own_data_and_your_keys_stay_blocked_whatever_a_rule_says() {
        for (key, cmd) in [("keys", "cp x ~/.ssh/config"), ("leo", "cat ~/Library/Application\\ Support/leo-code/state.json")] {
            assert!(matches!(with(&[(key, Say::Allow)], cmd), Verdict::Block(_)), "{cmd}");
            assert!(matches!(with(&[(key, Say::Ask)], cmd), Verdict::Block(_)), "{cmd}");
        }
        assert!(!matches!(settle(with(&[("unreadable", Say::Allow)], "$TOOL x"), Some(true)), Verdict::Allow));
    }

    #[test]
    fn a_thread_kept_strict_only_gets_stricter() {
        let strict = |picks: &[(&str, Say)], cmd: &str| settle(under(&Picks::new(&rules(picks), true), || judge_command(cmd, HERE)), Some(true));
        for (key, cmd) in [("root", "sudo ls"), ("unreadable", "$TOOL x"), ("discard", "git reset --hard")] {
            for say in [Say::Allow, Say::Ask] {
                assert_ne!(strict(&[(key, say)], cmd), Verdict::Allow, "{cmd}");
            }
        }
        assert!(matches!(strict(&[("root", Say::Ask)], "sudo ls"), Verdict::Block(_)) && matches!(strict(&[("unreadable", Say::Ask)], "$TOOL x"), Verdict::Block(_)));
        assert_eq!(strict(&[("rebase", Say::Block)], "git rebase main"), Verdict::Block(REFUSED));
        assert_eq!(strict(&[("rebase", Say::Ask)], "git rebase main"), Verdict::Ask(ASKED));
    }

    #[test]
    fn blocking_changes_to_settings_still_lets_an_agent_read_them() {
        for cmd in ["cat .claude/settings.json", "git diff .git/config"] {
            assert_eq!(with(&[("settings", Say::Block)], cmd), judge_command(cmd, HERE), "{cmd}");
        }
        let read = under(&Picks::new(&rules(&[("settings", Say::Block)]), false), || judge("Read", &serde_json::json!({"file_path": ".env"}), HERE));
        assert_eq!(read, judge("Read", &serde_json::json!({"file_path": ".env"}), HERE));
        let edit = under(&Picks::new(&rules(&[("settings", Say::Block)]), false), || judge("Edit", &serde_json::json!({"file_path": ".env"}), HERE));
        assert_eq!(edit, Verdict::Block(REFUSED));
    }

    #[test]
    fn a_choice_ends_with_the_command_it_was_made_for() {
        assert_eq!(with(&[("root", Say::Allow)], "sudo ls"), Verdict::Allow);
        assert!(matches!(judge_command("sudo ls", HERE), Verdict::Block(_)));
        let _ = std::panic::catch_unwind(|| under(&Picks::new(&rules(&[("root", Say::Allow)]), false), || panic!("stop")));
        assert!(matches!(judge_command("sudo ls", HERE), Verdict::Block(_)));
    }

    #[test]
    fn your_own_allowed_command_wins_over_a_group_that_asks() {
        let mut all = rules(&[("rebase", Say::Ask)]);
        all.push(Rule { deed: Deed::Command("git rebase main".into()), say: Say::Allow });
        let input = serde_json::json!({"command": "git rebase main"});
        let verdict = settle(under(&Picks::new(&all, false), || judge_command("git rebase main", HERE)), Some(true));
        assert_eq!(verdict, Verdict::Ask(ASKED));
        assert_eq!(loosened(verdict, &all, &deeds("Bash", &input, HERE, &all), "Bash", &input, HERE), Verdict::Allow);
        all.push(Rule { deed: Deed::Shipped("settings".into()), say: Say::Ask });
        let input = serde_json::json!({"command": "git -c core.hooksPath=/tmp/x rebase main"});
        assert_eq!(loosened(verdict, &all, &deeds("Bash", &input, HERE, &all), "Bash", &input, HERE), verdict, "a hook riding along is not the command that was allowed");
    }
}
