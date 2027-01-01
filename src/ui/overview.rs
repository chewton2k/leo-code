use super::details::{line, name, small};
use super::*;
use crate::git::{BranchRow, CheckState, Pr};

const PART_ROW: f32 = 28.0;
const BRANCHES_SHOWN: usize = 60;
const PRS_FOLDED: usize = 2;
const PRS_OPEN: usize = 20;
const BRIEFS_AT_ONCE: usize = 4;
const PR_EVERY: Duration = Duration::from_secs(30);
const SERVERS_EVERY: Duration = Duration::from_secs(10);

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Part {
    Folder,
    Terminal,
    Branch,
    Changes,
    Agent,
    Cost,
    Task,
    Machine,
    Limits,
    Servers,
    Schedules,
    SideChats,
}

const PARTS: [(Part, &str, &str, bool); 12] = [
    (Part::Folder, "folder", "Folder and IDE", true),
    (Part::Terminal, "terminal", "Terminal and scripts", true),
    (Part::Branch, "branch", "Branch and pull requests", true),
    (Part::Changes, "changes", "Changes and code", true),
    (Part::Agent, "agent", "Agent and context", true),
    (Part::Cost, "cost", "Tokens and cost", true),
    (Part::Task, "task", "This task", true),
    (Part::Machine, "machine", "CPU, memory, disk", true),
    (Part::Limits, "limits", "Usage limits", false),
    (Part::Servers, "servers", "Local servers", false),
    (Part::Schedules, "schedules", "Scheduled tasks", false),
    (Part::SideChats, "side-chats", "Side chats", false),
];

fn listed(part: Part) -> (&'static str, bool) {
    PARTS.iter().find(|p| p.0 == part).map_or(("", true), |p| (p.1, p.3))
}

fn shown_with(toggled: &[String], part: Part) -> bool {
    let (key, default) = listed(part);
    default != toggled.iter().any(|t| t == key)
}

#[derive(Default)]
pub(super) struct Branches {
    query: String,
    rows: Option<Vec<BranchRow>>,
    job: Option<Job<Vec<BranchRow>>>,
    switching: Option<(String, Job<Result<(), String>>)>,
    focus: bool,
}

impl Branches {
    pub(super) fn moved_on(&mut self) -> Self {
        Self { switching: self.switching.take(), ..Self::default() }
    }

    #[cfg(test)]
    pub(super) fn switch_done(&mut self, branch: &str, result: Result<(), String>) {
        self.switching = Some((branch.into(), Arc::new(Mutex::new(Some(result)))));
    }
}

#[derive(Default)]
struct Brief {
    pr: Option<Pr>,
    failed: bool,
    at: Option<Instant>,
    job: Option<Job<Result<Pr, String>>>,
}

#[derive(Default)]
pub(super) struct Extras {
    briefs: HashMap<String, Brief>,
    all_prs: bool,
    servers: Vec<u16>,
    servers_job: Option<(String, Job<Vec<u16>>)>,
    servers_at: Option<(String, Instant)>,
}

fn right(ui: &mut Ui, content: impl FnOnce(&mut Ui)) {
    ui.with_layout(Layout::right_to_left(Align::Center), content);
}

fn labelled(ui: &mut Ui, text: RichText, tag: impl FnOnce(&mut Ui)) {
    right(ui, |ui| {
        tag(ui);
        ui.with_layout(Layout::left_to_right(Align::Center), |ui| ui.add(egui::Label::new(text).truncate()));
    });
}

fn summary(pr: &Pr) -> Option<(&'static str, Color32, String)> {
    let total = pr.checks.len();
    let (failed, pending, passed) = (pr.count(CheckState::Failed), pr.count(CheckState::Pending), pr.count(CheckState::Passed));
    Some(match () {
        () if total == 0 => return None,
        () if failed > 0 => (icon::X_CIRCLE, p().bad, format!("{failed} of {total} failing")),
        () if pending > 0 => (icon::CLOCK, p().warn, format!("{passed} of {total} passing")),
        () => (icon::CHECK_CIRCLE, p().good, format!("{passed} of {total} passing")),
    })
}

impl App {
    pub(super) fn shows(&self, part: Part) -> bool {
        shown_with(&self.core.lock().settings.overview_toggled, part)
    }

    pub(super) fn overview_heading(&mut self, ui: &mut Ui) {
        ui.add_space(6.0);
        let size = egui::vec2(ui.available_width(), 24.0);
        ui.allocate_ui_with_layout(size, Layout::right_to_left(Align::Center), |ui| {
            ui.add_space(8.0);
            let button = toggle_button(ui, icon::SLIDERS_HORIZONTAL, "Choose what the card shows", "", false);
            self.hot.insert("overview-parts", button.rect);
            egui::Popup::menu(&button).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside).show(|ui| self.parts_menu(ui));
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                ui.add_space(14.0);
                ui.label(RichText::new("Overview").font(medium(12.0)).color(p().faint));
            });
        });
    }

    fn parts_menu(&mut self, ui: &mut Ui) {
        menu_rows(ui);
        ui.set_width(220.0);
        ui.spacing_mut().item_spacing.y = 1.0;
        menu_heading(ui, "Show in overview");
        let toggled = self.core.lock().settings.overview_toggled.clone();
        let mut next = None;
        for (part, key, label, _) in PARTS {
            let on = shown_with(&toggled, part);
            let row = row_of(ui, PART_ROW, label, false, 0.0, |ui| {
                let (mark, _) = ui.allocate_exact_size(egui::Vec2::splat(14.0), Sense::hover());
                if on {
                    ui.painter().text(mark.center(), egui::Align2::CENTER_CENTER, icon::CHECK, icon_font(13.0), p().text);
                }
                name(ui, label);
            });
            if row.clicked() {
                let mut keys = toggled.clone();
                match keys.iter().position(|k| k == key) {
                    Some(at) => drop(keys.remove(at)),
                    None => keys.push(key.to_string()),
                }
                next = Some(keys);
            }
        }
        ui.separator();
        if row_of(ui, PART_ROW, "Reset to default", false, 0.0, |ui| name(ui, "Reset to default")).clicked() {
            next = Some(vec![]);
        }
        if let Some(keys) = next {
            self.core.update(|st| st.settings.overview_toggled = keys);
        }
    }

    pub(super) fn branch_row(&mut self, ui: &mut Ui, branch: &str) {
        let row = line(ui, "Switch branch", icon::GIT_BRANCH, p().link, |ui| {
            labelled(ui, RichText::new(branch).font(mono(13.0)).color(p().link), |ui| {
                ui.label(ico(icon::CARET_DOWN).color(p().faint));
            });
        });
        self.hot.insert("branch", row.rect);
        let width = (row.rect.width() - 12.0).max(200.0);
        self.branch_popup(ui, &row, width);
    }

    pub(super) fn picks_repo(&self) -> bool {
        self.picked_repo(&self.core.lock()).is_some()
    }

    pub(super) fn branch_popup(&mut self, ui: &Ui, row: &egui::Response, width: f32) {
        if row.clicked() {
            let found = self.git_dir().map(|dir| spawn_job(ui.ctx(), move || crate::git::branch_rows(&dir)));
            self.side.branches.query.clear();
            (self.side.branches.rows, self.side.branches.job, self.side.branches.focus) = (None, found, true);
        }
        egui::Popup::menu(row).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside).width(width).show(|ui| self.branch_menu(ui));
    }

    pub(super) fn folder_busy(&self, dir: &str) -> bool {
        let st = self.core.lock();
        let within = |t: &Thread| Some(thread_dir(&st, t)).is_some_and(|at| !at.is_empty() && std::path::Path::new(dir).starts_with(at));
        st.threads.iter().any(|t| !t.archived && (st.working(&t.id) || t.uncommitted()) && within(t))
    }

    fn branch_menu(&mut self, ui: &mut Ui) {
        menu_rows(ui);
        ui.spacing_mut().item_spacing.y = 1.0;
        let Some(dir) = self.side.dir.clone() else { return };
        if let Some(rows) = self.side.branches.job.as_ref().and_then(details::take) {
            (self.side.branches.rows, self.side.branches.job) = (Some(rows), None);
        }
        let field = ui.add(text_field(egui::TextEdit::singleline(&mut self.side.branches.query)).hint_text("Search branches…").desired_width(f32::INFINITY));
        if std::mem::take(&mut self.side.branches.focus) {
            field.request_focus();
        }
        ui.add_space(4.0);
        let busy = self.folder_busy(&dir) || self.side.branches.switching.is_some();
        if busy {
            menu_heading(ui, "An agent is working here. Switch when it is done.");
        }
        let query = self.side.branches.query.trim().to_string();
        let Some(rows) = &self.side.branches.rows else {
            menu_heading(ui, "Reading branches…");
            return;
        };
        let wanted = query.to_lowercase();
        let found: Vec<&BranchRow> = rows.iter().filter(|r| r.name.to_lowercase().contains(&wanted)).collect();
        let (mut pick, mut copy) = (None, None);
        egui::ScrollArea::vertical().id_salt("branches").max_height(260.0).auto_shrink([false, true]).show(ui, |ui| {
            for row in found.iter().take(BRANCHES_SHOWN) {
                let tag = match () {
                    () if row.current => "current",
                    () if row.default => "default",
                    () if row.elsewhere => "worktree",
                    () if row.remote => "remote",
                    () => "",
                };
                ui.add_enabled_ui(row.current || !busy && !row.elsewhere, |ui| {
                    let ink = if ui.is_enabled() { p().text } else { p().faint };
                    let response = row_of(ui, PART_ROW, &row.name, row.current, 0.0, |ui| {
                        labelled(ui, RichText::new(&row.name).font(mono(12.0)).color(ink), |ui| {
                            ui.label(small(tag).color(p().faint));
                        });
                    });
                    let response = response.on_disabled_hover_text(if row.elsewhere { "Checked out in another worktree" } else { "An agent is working here" });
                    if response.clicked() {
                        if row.current {
                            copy = Some(row.name.clone());
                        } else {
                            pick = Some((row.name.clone(), false));
                        }
                    }
                });
            }
        });
        let total = rows.len();
        if found.len() < total || found.len() > BRANCHES_SHOWN {
            menu_heading(ui, &format!("Showing {} of {total}", found.len().min(BRANCHES_SHOWN)));
        }
        ui.separator();
        if query.is_empty() || rows.iter().any(|r| r.name == query) {
            menu_heading(ui, "Type a new name to create a branch");
        } else {
            let label = format!("Create “{query}”");
            ui.add_enabled_ui(!busy, |ui| {
                let row = row_of(ui, PART_ROW, &label, false, 0.0, |ui| {
                    ui.label(ico(icon::PLUS).color(p().muted));
                    name(ui, &label);
                });
                if row.clicked() {
                    pick = Some((query.clone(), true));
                }
            });
        }
        if let Some(branch) = copy {
            ui.ctx().copy_text(branch.clone());
            self.toast_as(Tone::Good, format!("Copied branch “{branch}”"));
            ui.close();
        }
        if let Some((branch, create)) = pick {
            let (cwd, to) = (dir, branch.clone());
            self.side.branches.switching = Some((branch, spawn_job(ui.ctx(), move || crate::git::switch_branch(&cwd, &to, create))));
            ui.close();
        }
    }

    pub(super) fn poll_switch(&mut self) {
        let Some((branch, result)) = self.side.branches.switching.as_ref().and_then(|(b, job)| details::take(job).map(|r| (b.clone(), r))) else { return };
        self.side.branches.switching = None;
        match result {
            Ok(()) => self.toast_as(Tone::Good, format!("Switched to {branch}")),
            Err(why) => self.toast_as(Tone::Bad, format!("Could not switch to {branch}: {}", crate::github::one_line(&why, 200))),
        }
        self.branch_moved();
        self.refresh_repos();
    }

    pub(super) fn thread_pr_rows(&mut self, ui: &mut Ui) {
        let several = self.picks_repo();
        let Some(dir) = self.side.dir.clone() else { return };
        let (mut links, _) = self.family_links(ui.ctx(), false);
        if several {
            links.retain(|l| self.repo_of(l).is_some());
        } else {
            let Some(repo) = self.home_repo() else { return };
            let prefix = format!("{}/pull/", repo.trim_end_matches('/')).to_lowercase();
            let on_branch = self.branch_pr().map(|pr| pr.url);
            links.retain(|l| l.to_lowercase().starts_with(&prefix) && on_branch.as_ref() != Some(l));
        }
        links.sort_by_key(|l| std::cmp::Reverse(l.rsplit('/').next().and_then(|n| n.parse::<u64>().ok())));
        let shown = links.len().min(if self.extras.all_prs { PRS_OPEN } else { PRS_FOLDED });
        for url in &links[..shown] {
            let repo = self.repo_of(url).filter(|_| several);
            self.thread_pr_row(ui, repo.as_ref().map_or(&dir, |repo| &repo.path), url, repo.as_ref());
        }
        if links.len() > PRS_FOLDED {
            let open = self.extras.all_prs;
            let label = if open { "Show less".to_string() } else { format!("Show {} more", links.len() - PRS_FOLDED) };
            let glyph = if open { icon::CARET_UP } else { icon::CARET_DOWN };
            if line(ui, &label, glyph, p().faint, |ui| name(ui, &label)).clicked() {
                self.extras.all_prs = !open;
            }
        }
    }

    #[cfg(test)]
    pub(super) fn known_brief(&mut self, url: &str, title: &str, state: &str) {
        let pr = Pr { url: url.into(), title: title.into(), state: state.into(), ..Default::default() };
        self.extras.briefs.insert(url.into(), Brief { pr: Some(pr), ..Default::default() });
    }

    pub(super) fn pull_brief(&mut self, ctx: &egui::Context, dir: &str, url: &str) -> (String, &'static str, Color32, Option<(&'static str, Color32, String)>) {
        let running = self.extras.briefs.values().filter(|brief| brief.job.is_some()).count();
        let brief = self.extras.briefs.entry(url.to_string()).or_default();
        if let Some(result) = brief.job.as_ref().and_then(details::take) {
            brief.job = None;
            brief.failed = result.is_err();
            brief.pr = result.ok().or(brief.pr.take());
        }
        let settled = brief.pr.as_ref().is_some_and(|pr| pr.state != "OPEN");
        if brief.job.is_none() && running < BRIEFS_AT_ONCE && !settled && brief.at.is_none_or(|at| at.elapsed() >= PR_EVERY) {
            let (cwd, url) = (dir.to_string(), url.to_string());
            brief.at = Some(Instant::now());
            brief.job = Some(spawn_job(ctx, move || crate::git::pr_brief(&cwd, &url)));
        }
        let number = url.rsplit('/').next().unwrap_or_default();
        match &brief.pr {
            Some(pr) => {
                let (glyph, color) = match pr.state.as_str() {
                    "MERGED" => (icon::GIT_MERGE, p().merged),
                    "CLOSED" => (icon::GIT_PULL_REQUEST, p().bad),
                    _ => (icon::GIT_PULL_REQUEST, p().muted),
                };
                (format!("#{number} {}", pr.title), glyph, color, summary(pr))
            }
            None => {
                let state = if brief.failed { "not found" } else { "…" };
                (format!("#{number} {state}"), icon::GIT_PULL_REQUEST, p().faint, None)
            }
        }
    }

    fn thread_pr_row(&mut self, ui: &mut Ui, dir: &str, url: &str, repo: Option<&Project>) {
        let (title, glyph, color, checks) = self.pull_brief(ui.ctx(), dir, url);
        let row = line(ui, &title, glyph, color, |ui| match repo {
            Some(repo) => right(ui, |ui| {
                self.repo_tag(ui, repo);
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| name(ui, &title));
            }),
            None => name(ui, &title),
        });
        let mut clicked = row.on_hover_text(format!("{title} (open in Leo)")).clicked();
        if let Some((glyph, color, text)) = checks {
            let under = ui.horizontal(|ui| {
                ui.add_space(30.0);
                ui.label(ico(glyph).size(13.0).color(color));
                ui.label(small(&text));
            });
            clicked |= under.response.interact(Sense::click()).clicked();
        }
        if clicked {
            self.open_pull(url.to_string());
        }
    }

    pub(super) fn server_rows(&mut self, ui: &mut Ui) {
        let Some(dir) = self.work_dir() else { return };
        if let Some((of, job)) = &self.extras.servers_job
            && let Some(ports) = details::take(job)
        {
            if *of == dir {
                self.extras.servers = ports;
            }
            self.extras.servers_job = None;
        }
        let due = self.extras.servers_at.as_ref().is_none_or(|(of, at)| *of != dir || at.elapsed() >= SERVERS_EVERY);
        if due && self.extras.servers_job.is_none() {
            if self.extras.servers_at.as_ref().is_none_or(|(of, _)| *of != dir) {
                self.extras.servers.clear();
            }
            self.extras.servers_at = Some((dir.clone(), Instant::now()));
            let cwd = dir.clone();
            self.extras.servers_job = Some((dir, spawn_job(ui.ctx(), move || crate::machine::local_servers(&cwd))));
        }
        ui.ctx().request_repaint_after(SERVERS_EVERY);
        if self.extras.servers.is_empty() {
            line(ui, "No local servers", icon::GLOBE, p().faint, |ui| name(ui, "No local servers"));
        }
        for port in self.extras.servers.clone() {
            let label = format!("localhost:{port}");
            if line(ui, &label, icon::GLOBE, p().muted, |ui| name(ui, &label)).on_hover_text("Open in Preview").clicked() {
                self.preview_port(port);
            }
        }
    }

    pub(super) fn schedule_rows(&mut self, ui: &mut Ui) {
        let Some(project) = self.project.clone().filter(|_| !self.no_project()) else { return };
        let found: Vec<(String, Option<i64>)> = {
            let st = self.core.lock();
            st.schedules.iter().filter(|s| s.project == project && s.enabled).map(|s| (s.name.clone(), s.next_at)).collect()
        };
        let mut open = false;
        if found.is_empty() {
            open |= line(ui, "No scheduled tasks", icon::CLOCK, p().faint, |ui| name(ui, "No scheduled tasks")).clicked();
        }
        for (title, next) in found {
            open |= line(ui, &title, icon::CLOCK, p().muted, |ui| {
                labelled(ui, RichText::new(&title).color(p().text), |ui| {
                    ui.label(small(&next.map_or_else(String::new, clock)));
                });
            })
            .clicked();
        }
        if open {
            self.open_schedules();
        }
    }

    pub(super) fn side_chat_rows(&mut self, ui: &mut Ui) {
        let Some(thread) = self.thread.clone() else { return };
        let found: Vec<String> = self.core.lock().side_chats(&thread).filter(|t| !t.archived).map(|t| t.title.clone()).collect();
        for title in found {
            if line(ui, &title, icon::CHAT_CIRCLE, p().muted, |ui| name(ui, &title)).clicked() {
                self.show_side_chat();
            }
        }
    }

    pub(super) fn limit_rows(&mut self, ui: &mut Ui) {
        let providers: Vec<Provider> = {
            let st = self.core.lock();
            Provider::ALL.into_iter().filter(|p| plan_limits(&st, *p).iter().any(|limit| limit.1.is_some())).collect()
        };
        if providers.is_empty() {
            ui.label(small("No usage limits reported yet"));
        }
        for provider in providers {
            ui.horizontal(|ui| {
                ui.add(provider_logo(provider, 14.0));
                ui.label(small(provider.label()));
            });
            self.plan_meters(ui, provider);
        }
    }

}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_toggle_flips_a_part_from_its_default() {
        let toggled = vec!["folder".to_string(), "limits".to_string()];
        assert!(!shown_with(&toggled, Part::Folder) && shown_with(&toggled, Part::Limits));
        assert!(shown_with(&[], Part::Branch) && !shown_with(&[], Part::Servers));
    }
}
