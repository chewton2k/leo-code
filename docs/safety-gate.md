# Safety gate

Leo checks commands and edits submitted to its safety gate. **Command approvals** in Settings → Agents decides what happens to the ones marked Ask:

- **Ask first:** every one waits for you.
- **Run freely:** the ones that could lose work or reach your secrets (deleting files, throwing away uncommitted work, rewriting remote history, publishing, editing agent settings) still wait for you in a thread you started. In a worker or a scheduled run, where nobody is watching, they are refused and the agent is told why. Commands Leo cannot read are refused too. The rest run.

Settings → Rules lists everything below. You can change each rule for every project or for one, and the arrow beside it puts Leo's choice back. Two stay blocked whatever you pick: your SSH keys, logins and shell files, and Leo's own data. Codex reads files inside its own sandbox, which hides your sign-in files but not shell files such as `~/.zshrc`. Captains' jobs, pull request fixes and forks ask or refuse more than this table says; there your changes can only make a rule stricter.

| Verdict | What happens | Examples |
| --- | --- | --- |
| Block | Never runs; the agent is told why and keeps going | `sudo`, `curl ... \| sh`, `dd if=`, `diskutil`, `shutdown`, `launchctl`, `kill -9 -1`, `gh repo delete`, `rm -rf ~` or outside the project, reading `~/.ssh`, editing `~/.zshrc` |
| Ask | Waits for you to approve | `git push --force`, `git reset --hard`, `git rebase`, `git clean -f`, `rm -rf *` in the project, `find -delete`, `DROP TABLE`, `npm publish`, running a script decoded from base64, deleting through Finder, `git config core.hooksPath` and other Git settings that run a program, edits outside the project or to `.git/hooks`, `.env`, `.claude`, `.codex` |
| Allow | Runs | everything else: `cargo test`, `git status`, `git push -u origin feature`, `rm -rf node_modules` and other well-known cache folders by bare name |

The gate is a lexical scan, not a shell parser. Treat it as a backstop, not a guarantee. The provider sandboxes are the stronger boundary. In an ordinary Claude thread, commands may start a server on this Mac and write to package caches such as `~/.npm/_cacache` and `~/.cargo/registry`, so installs and dev servers work. Codex commands may write to the same caches, use local servers and read the web and your home network, but only with GET, HEAD and OPTIONS requests, and cannot read your sign-in files or your login Keychain. That stops uploads, but an address it opens can still carry something it read. Anything more asks you first. Copilot commands have network access there and may commit. A pull request fix may start and reach servers on this Mac, including ones you already run, but has no internet. Captains' jobs and forks get none of this.
