use std::collections::HashMap;
use std::path::Path;

use super::*;
use crate::state::{Checks, ReviewBy};

const EVERY: Duration = Duration::from_secs(10);
const TOOLS: [&str; 24] = [
    "bun", "bundle", "cargo", "composer", "deno", "dotnet", "go", "gradle", "just", "make", "mix", "mvn", "node", "npm", "npx", "pip", "pnpm", "poetry", "pytest",
    "python", "python3", "swift", "uv", "yarn",
];

#[derive(Clone, Default)]
struct Facts {
    agents: bool,
    claude_shares: Option<bool>,
    origin: Option<String>,
    commands: usize,
    missing: Vec<String>,
}

#[derive(Default)]
pub(super) struct Setup {
    read: HashMap<String, (Instant, Facts)>,
    job: Option<(String, Job<Facts>)>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Tone {
    Good,
    Warn,
    Note,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Fix {
    Ask(&'static str),
    CheckCommand,
    Review,
}

struct Line {
    tone: Tone,
    name: &'static str,
    why: String,
    button: Option<(&'static str, Fix)>,
}

const NO_RULES: &str = "Write an AGENTS.md for this project: how to build and test it, and the rules an agent should follow. Keep it short, and check every command you list.";
const SHARE_RULES: &str = "Only CLAUDE.md exists, so Codex does not read this project's rules. Move them to AGENTS.md and make CLAUDE.md a single line, @AGENTS.md.";
const WRONG_COMMANDS: &str = "Some commands in this project's AGENTS.md or CLAUDE.md cannot be run on this computer. Find them and correct the instructions.";

fn facts(dir: &str) -> Facts {
    let root = Path::new(dir);
    let read = |name: &str| {
        let path = root.join(name);
        std::fs::metadata(&path).ok().filter(|m| m.is_file() && m.len() < 200_000)?;
        std::fs::read_to_string(path).ok()
    };
    let agents = read("AGENTS.md");
    let claude = read("CLAUDE.md").or_else(|| read(".claude/CLAUDE.md"));
    let linked = root.join("CLAUDE.md").canonicalize().ok().zip(root.join("AGENTS.md").canonicalize().ok()).is_some_and(|(a, b)| a == b);
    let claude_shares = claude.as_ref().map(|c| linked || c.lines().any(|l| l.trim() == "@AGENTS.md"));
    let mut commands: Vec<&str> = [&agents, &claude]
        .into_iter()
        .flatten()
        .flat_map(|text| text.lines().flat_map(|line| line.split('`').skip(1).step_by(2)))
        .filter(|span| span.split_once(' ').is_some_and(|(program, _)| TOOLS.contains(&program)))
        .collect();
    commands.sort_unstable();
    commands.dedup();
    let mut missing: Vec<String> = commands.iter().filter_map(|c| c.split(' ').next()).map(str::to_string).collect();
    missing.sort_unstable();
    missing.dedup();
    missing.retain(|program| crate::env::resolve(program, "").is_none());
    let mut git = std::process::Command::new("git");
    git.args(["remote", "get-url", "origin"]).current_dir(dir);
    let origin = crate::env::run_capped(&mut git, Duration::from_secs(5), 4096)
        .ok()
        .filter(|(status, ..)| status.success())
        .map(|(_, out, _)| String::from_utf8_lossy(&out).trim().to_string());
    Facts { agents: agents.is_some(), claude_shares, origin, commands: commands.len(), missing }
}

fn lines(facts: &Facts, checks: &Checks, providers: usize, holds_repos: bool) -> Vec<Line> {
    let line = |tone, name, why: &str, button| Line { tone, name, why: why.to_string(), button };
    let rules = "Instructions for agents";
    let mut out = vec![match (facts.agents, facts.claude_shares) {
        (false, None) => line(Tone::Warn, rules, "No AGENTS.md or CLAUDE.md, so agents start without your rules.", Some(("Fix", Fix::Ask(NO_RULES)))),
        (false, Some(_)) => line(Tone::Warn, rules, "Only CLAUDE.md exists, so Codex does not read your rules.", Some(("Fix", Fix::Ask(SHARE_RULES)))),
        (true, Some(false)) => line(Tone::Good, rules, "Claude reads CLAUDE.md and Codex reads AGENTS.md.", None),
        (true, _) => line(Tone::Good, rules, "Claude and Codex both read AGENTS.md.", None),
    }];
    let check = "Check after each turn";
    out.push(if checks.command.is_empty() {
        line(Tone::Warn, check, "Not set. Agents’ work is not tested automatically.", Some(("Set up", Fix::CheckCommand)))
    } else {
        line(Tone::Good, check, &format!("Runs {} when a turn changes files.", checks.command), None)
    });
    if facts.commands > 0 {
        let name = "Commands in your instructions";
        out.push(match facts.missing.as_slice() {
            [] => line(Tone::Good, name, &format!("All {} can be run here.", facts.commands), None),
            missing => line(Tone::Warn, name, &format!("Not installed here: {}.", missing.join(", ")), Some(("Fix", Fix::Ask(WRONG_COMMANDS)))),
        });
    }
    let review = "Second review";
    out.push(match checks.review {
        ReviewBy::Off => line(Tone::Note, review, "Off. Nobody reads the changes after a turn.", Some(("Turn on", Fix::Review))),
        ReviewBy::Auto if providers > 1 => line(Tone::Good, review, "Another provider reviews what one writes.", None),
        ReviewBy::Auto => line(Tone::Good, review, "One provider is enabled, so it reviews its own work.", None),
        by => line(Tone::Good, review, &format!("{} reviews the changes.", by.label()), None),
    });
    if holds_repos && facts.origin.is_none() {
        return out;
    }
    let remote = "Git remote";
    out.push(match &facts.origin {
        Some(url) if url.contains("github.com") => line(Tone::Good, remote, "origin is on GitHub, so pull requests work.", None),
        Some(_) => line(Tone::Note, remote, "origin is not on GitHub, so pull requests do not work.", None),
        None => line(Tone::Note, remote, "No origin remote, so pull requests do not work.", None),
    });
    out
}

impl App {
    fn setup_lines(&mut self, ctx: &egui::Context, project: &str) -> Vec<Line> {
        if let Some((id, job)) = &self.setup.job
            && let Some(facts) = details::take(job)
        {
            let id = id.clone();
            self.setup.read.insert(id, (Instant::now(), facts));
            self.setup.job = None;
        }
        let (dir, checks, providers, holds_repos) = {
            let st = self.core.lock();
            let Some(p) = st.project(project) else { return vec![] };
            let providers = Provider::ALL.into_iter().filter(|p| st.settings.prefs(*p).enabled).count();
            (p.path.clone(), p.checks.clone(), providers, p.holds_repos)
        };
        let read = self.setup.read.get(project);
        if self.setup.job.is_none() && read.is_none_or(|(at, _)| at.elapsed() >= EVERY) {
            self.setup.job = Some((project.to_string(), spawn_job(ctx, move || facts(&dir))));
        }
        read.map_or_else(Vec::new, |(_, facts)| lines(facts, &checks, providers, holds_repos))
    }

    pub(super) fn prefetch_setup(&mut self, ctx: &egui::Context, projects: &[crate::state::Project]) {
        if self.setup.job.is_none()
            && let Some(next) = projects.iter().find(|p| !self.setup.read.contains_key(&p.id))
        {
            self.setup_lines(ctx, &next.id);
        }
    }

    pub(super) fn setup_rows(&mut self, ui: &mut Ui, project: &str) {
        let lines = self.setup_lines(ui.ctx(), project);
        if lines.is_empty() {
            return;
        }
        let open = lines.iter().filter(|l| l.tone == Tone::Warn).count();
        let title = if open == 0 { "Setup".to_string() } else { format!("Setup · {open} to fix") };
        let mut chosen = None;
        section(ui, &title, |ui| {
            for (n, l) in lines.iter().enumerate() {
                if n > 0 {
                    let r = ui.cursor();
                    ui.painter().hline(r.x_range(), r.min.y, Stroke::new(1.0, p().line));
                }
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 10.0;
                    let (glyph, color) = match l.tone {
                        Tone::Good => (icon::CHECK, p().good),
                        Tone::Warn => (icon::WARNING, p().warn),
                        Tone::Note => (icon::MINUS, p().faint),
                    };
                    ui.add_sized([16.0, 34.0], egui::Label::new(ico(glyph).color(color)));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if let Some((label, fix)) = l.button {
                            let button = ui.button(label);
                            self.hot.insert("setup-fix", button.rect);
                            if button.clicked() {
                                chosen = Some(fix);
                            }
                        }
                        ui.with_layout(Layout::top_down(Align::Min), |ui| {
                            ui.spacing_mut().item_spacing.y = 2.0;
                            ui.add(egui::Label::new(RichText::new(l.name).color(p().text)).truncate());
                            ui.add(egui::Label::new(RichText::new(&l.why).size(12.0).color(p().muted)).wrap());
                        });
                    });
                });
                ui.add_space(10.0);
            }
        });
        match chosen {
            Some(Fix::Ask(request)) => {
                self.core.set_project_archived(project, false);
                self.select_project(project.to_string());
                self.new_thread();
                self.sync_draft();
                if !self.draft.trim().is_empty() {
                    self.draft.push_str("\n\n");
                }
                self.draft.push_str(request);
            }
            Some(Fix::CheckCommand) => ui.memory_mut(|m| m.request_focus(egui::Id::new(("project-check", project)))),
            Some(Fix::Review) => {
                let checks = self.core.lock().project(project).map(|p| p.checks.clone());
                if let Some(checks) = checks {
                    self.core.set_project_checks(project, Checks { review: ReviewBy::Auto, ..checks });
                }
            }
            None => {}
        }
    }

    pub(super) fn setup_line(&mut self, ui: &mut Ui) -> Option<egui::Rect> {
        let project = self.focused.as_ref().map(|(_, t)| t.project.clone()).filter(|p| !p.is_empty())?;
        let open = self.setup_lines(ui.ctx(), &project).iter().filter(|l| l.tone == Tone::Warn).count();
        if open == 0 {
            return None;
        }
        let words = format!("{open} setup item{} to fix", if open == 1 { "" } else { "s" });
        let card = Frame::new().stroke(Stroke::new(1.0, Color32::TRANSPARENT)).inner_margin(Margin::symmetric(6, 4));
        let shown = card.show(ui, |ui| {
            ui.set_width(ui.available_width());
            let top = ui.cursor().top() - 2.0;
            ui.painter().hline(ui.max_rect().x_range().shrink(8.0), top, Stroke::new(1.0, p().line));
            ui.add_space(4.0);
            let line = row_of(ui, 30.0, &words, false, 0.0, |ui| {
                ui.style_mut().interaction.selectable_labels = false;
                ui.label(ico(icon::WARNING).color(p().warn));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.label(RichText::new("Open").size(12.0).color(p().muted));
                    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                        ui.add(egui::Label::new(RichText::new(&words).size(12.5).color(p().text)).truncate());
                    });
                });
            });
            self.hot.insert("setup-line", line.rect);
            if line.clicked() {
                let ctx = ui.ctx().clone();
                self.open_project_settings(&ctx, &project);
            }
        });
        Some(shown.response.rect)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_folder_is_read_for_rules_commands_and_what_is_missing() {
        let dir = crate::core::tests::TestDir::new();
        let root = dir.0.to_string_lossy().into_owned();
        std::fs::create_dir_all(&dir.0).unwrap();
        let tones = |facts: &Facts, command: &str| {
            let checks = Checks { command: command.into(), review: ReviewBy::Off };
            lines(facts, &checks, 2, false).iter().filter(|l| l.tone == Tone::Warn).map(|l| l.name).collect::<Vec<_>>()
        };
        let none = facts(&root);
        assert!(!none.agents && none.claude_shares.is_none() && none.commands == 0);
        assert_eq!(tones(&none, ""), ["Instructions for agents", "Check after each turn"]);
        std::fs::write(dir.0.join("CLAUDE.md"), "Build: `cargo build`, `made up words`, `x`\n```\n`npm test`\n```\n").unwrap();
        let claude = facts(&root);
        assert_eq!((claude.claude_shares, claude.commands), (Some(false), 2));
        assert_eq!(tones(&claude, "cargo test")[0], "Instructions for agents");
        std::fs::write(dir.0.join("AGENTS.md"), "Rules\n").unwrap();
        std::fs::write(dir.0.join("CLAUDE.md"), "@AGENTS.md\n").unwrap();
        let shared = facts(&root);
        assert_eq!(shared.claude_shares, Some(true));
        assert!(tones(&shared, "cargo test").is_empty());
    }
}
