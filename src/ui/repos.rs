use super::details::{counts, name, take};
use super::*;
use crate::git::RepoState;
use crate::github::{PullInfo, PullList};

const READ_EVERY: Duration = Duration::from_secs(10);
const HEAD: f32 = 32.0;
const PULLS_EACH: usize = 50;
const PULLS_EVERY: Duration = Duration::from_secs(60);

#[derive(Default)]
struct Pulls {
    rows: Vec<(String, PullInfo)>,
    failed: Vec<(String, String)>,
    counts: (usize, usize, i64),
    more: bool,
}

#[derive(Default)]
pub(super) struct Repos {
    states: HashMap<String, RepoState>,
    job: Option<Job<Vec<(String, RepoState)>>>,
    at: Option<Instant>,
    picks: HashMap<String, String>,
    latest: Option<(String, String)>,
    pub(super) narrowed: bool,
    pub(super) unpicked: bool,
    pub(super) pulls_at: Option<Instant>,
    pulls: Option<(String, Pulls)>,
    pulls_job: Option<(String, Job<Pulls>)>,
    more_pulls: usize,
}

impl Repos {
    pub(super) fn pull_counts(&self) -> Option<(usize, usize, i64)> {
        self.pulls.as_ref().filter(|(_, pulls)| !pulls.rows.is_empty()).map(|(_, pulls)| pulls.counts)
    }
}

fn changed_last<'a>(repos: &'a [Project], states: &HashMap<String, RepoState>) -> Option<&'a Project> {
    let at = |p: &Project| states.get(&p.id).and_then(|s| s.changed_at);
    repos.iter().rev().max_by_key(|p| at(p))
}

fn read_pulls(repos: Vec<(String, String, String)>, limit: usize) -> Pulls {
    let read = |(id, name, path): &(String, String, String)| {
        crate::github::pull_list(path, limit).map(|found| (id.clone(), found)).map_err(|why| (name.clone(), why))
    };
    let mut out = Pulls { counts: (0, 0, crate::core::unix_now()), ..Default::default() };
    for few in repos.chunks(4) {
        let results: Vec<_> = std::thread::scope(|s| {
            let jobs: Vec<_> = few.iter().map(|repo| s.spawn(move || read(repo))).collect();
            jobs.into_iter().filter_map(|job| job.join().ok()).collect()
        });
        for result in results {
            match result {
                Ok((id, PullList { pulls, open, total, more, .. })) => {
                    out.rows.extend(pulls.into_iter().map(|p| (id.clone(), p)));
                    (out.counts.0, out.counts.1) = (out.counts.0 + open, out.counts.1 + total);
                    out.more |= more;
                }
                Err(why) => out.failed.push(why),
            }
        }
    }
    out.rows.sort_by_key(|(_, p)| std::cmp::Reverse(p.updated));
    out
}

impl App {
    pub(super) fn project_repos(&self) -> Vec<Project> {
        let st = self.core.lock();
        let Some(own) = self.own_project(&st) else { return vec![] };
        let main = st.main_project(own);
        if !st.holds_repos(main) {
            return vec![];
        }
        st.repos(main).filter(|p| !p.archived).cloned().collect()
    }

    fn own_project<'a>(&'a self, st: &'a State) -> Option<&'a str> {
        match &self.thread {
            Some(id) => st.thread(id).map(|t| t.project.as_str()),
            None => self.project.as_deref(),
        }
    }

    pub(super) fn picked_repo<'a>(&'a self, st: &'a State) -> Option<&'a Project> {
        let own = self.own_project(st).filter(|_| !self.repos.unpicked)?;
        let main = st.main_project(own);
        if !st.holds_repos(main) {
            return None;
        }
        let key = self.draft_key()?;
        let open = |id: &String| st.repos(main).find(|p| p.id == *id && !p.archived);
        match self.repos.picks.get(key).and_then(open) {
            Some(picked) => (picked.id != own).then_some(picked),
            None if own != main => None,
            None => self.repos.latest.as_ref().filter(|(at, _)| at == key).and_then(|(_, id)| open(id)).or_else(|| st.repos(main).find(|p| !p.archived)),
        }
    }

    pub(super) fn git_project_id(&self) -> Option<String> {
        self.picked_repo(&self.core.lock()).map(|p| p.id.clone()).or_else(|| self.project.clone())
    }

    pub(super) fn pick_repo(&mut self, id: &str) {
        if let Some(key) = self.draft_key().map(str::to_owned) {
            self.repos.picks.insert(key, id.into());
        }
    }

    pub(super) fn pick_repo_of(&mut self, url: &str) {
        if let Some(id) = self.repo_of(url).map(|p| p.id) {
            self.pick_repo(&id);
        }
    }

    pub(super) fn repo_urls(&self) -> Vec<String> {
        self.project_repos().iter().filter_map(|p| self.repos.states.get(&p.id)?.url.clone()).map(crate::github::known).collect()
    }

    pub(super) fn repo_of(&self, url: &str) -> Option<Project> {
        let url = url.to_lowercase();
        self.project_repos().into_iter().find(|p| {
            let home = self.repos.states.get(&p.id).and_then(|s| s.url.clone()).map(crate::github::known);
            home.is_some_and(|home| url.strip_prefix(&home.to_lowercase()).is_some_and(|rest| rest.starts_with('/')))
        })
    }

    pub(super) fn refresh_repos(&mut self) {
        self.repos.at = None;
    }

    pub(super) fn poll_repos(&mut self, ctx: &egui::Context) {
        if let Some(read) = self.repos.job.as_ref().and_then(take) {
            self.repos.job = None;
            self.repos.states.extend(read);
        }
        let repos = self.project_repos();
        let Some(key) = self.draft_key().map(str::to_owned).filter(|_| !repos.is_empty()) else { return };
        let known = repos.iter().all(|p| self.repos.states.contains_key(&p.id));
        if known && self.repos.latest.as_ref().is_none_or(|(at, _)| *at != key) {
            self.repos.latest = changed_last(&repos, &self.repos.states).map(|p| (key, p.id.clone()));
        }
        let focused = ctx.input(|i| i.viewport().focused != Some(false));
        let every = self.git_every(READ_EVERY);
        let due = self.repos.at.is_none_or(|at| at.elapsed() >= every) || !known;
        if focused && due && self.repos.job.is_none() {
            self.repos.at = Some(Instant::now());
            self.repos.job = Some(spawn_job(ctx, move || {
                repos.into_iter().map(|p| (p.id, crate::git::repo_state(&p.path))).collect()
            }));
        }
        ctx.request_repaint_after(every);
    }

    pub(super) fn repo_tag(&mut self, ui: &mut Ui, repo: &Project) {
        ui.scope(|ui| {
            ui.spacing_mut().item_spacing.x = 5.0;
            let width = ui.painter().layout_no_wrap(repo.name.clone(), egui::FontId::proportional(12.0), p().muted).size().x.min(90.0);
            ui.allocate_ui_with_layout(egui::vec2(width + 19.0, 20.0), Layout::left_to_right(Align::Center), |ui| {
                self.project_badge(ui, repo, 14.0, Sense::hover());
                ui.add(egui::Label::new(RichText::new(&repo.name).size(12.0).color(p().muted)).truncate());
            });
        });
    }

    pub(super) fn repos_changed(&self) -> Option<(usize, usize)> {
        let repos = self.project_repos();
        let states = repos.iter().filter_map(|p| self.repos.states.get(&p.id));
        (!repos.is_empty()).then(|| states.fold((0, 0), |(added, removed), s| (added + s.added, removed + s.removed)))
    }

    pub(super) fn repo_marks(&self, root: &str) -> HashMap<String, char> {
        let mut marks = HashMap::new();
        for repo in self.project_repos() {
            let Ok(inner) = std::path::Path::new(&repo.path).strip_prefix(root) else { continue };
            for (path, status) in self.repos.states.get(&repo.id).into_iter().flat_map(|s| &s.files) {
                marks.insert(inner.join(path).to_string_lossy().into_owned(), *status);
            }
        }
        marks
    }

    fn repo_details(&self, ui: &mut Ui, repo: &Project) {
        let Some(state) = self.repos.states.get(&repo.id) else { return };
        if !state.files.is_empty() {
            counts(ui, state.added, state.removed);
        }
        if let Some(branch) = &state.branch {
            ui.add(egui::Label::new(RichText::new(branch).font(mono(12.0)).color(p().muted)).truncate()).on_hover_text(branch);
        }
    }

    pub(super) fn repo_rows(&mut self, ui: &mut Ui) {
        for repo in self.project_repos() {
            let row = row_of(ui, 30.0, &repo.name, false, 0.0, |ui| {
                self.project_badge(ui, &repo, 16.0, Sense::hover());
                self.repo_line(ui, &repo);
            });
            self.hot.entry("repo-row").or_insert(row.rect);
            if row.on_hover_text("Show its changes").clicked() {
                self.pick_repo(&repo.id);
                self.editor.tab = changes::RightTab::Changes;
                self.set_panel(true);
            }
        }
    }

    fn repo_line(&self, ui: &mut Ui, repo: &Project) {
        self.repo_name(ui, repo);
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| self.repo_details(ui, repo));
    }

    fn repo_name(&self, ui: &mut Ui, repo: &Project) {
        let title = ui.painter().layout_no_wrap(repo.name.clone(), egui::TextStyle::Body.resolve(ui.style()), p().text).size().x;
        let room = title.min(ui.available_width() * 0.6);
        ui.allocate_ui_with_layout(egui::vec2(room.ceil() + 1.0, 20.0), Layout::left_to_right(Align::Center), |ui| name(ui, &repo.name));
    }

    pub(super) fn repo_heads(&self) -> (Vec<Project>, Vec<Project>) {
        let mut repos = self.project_repos();
        let open = self.git_project_id();
        let is_open = |p: &Project| Some(&p.id) == open.as_ref();
        repos.retain(|p| is_open(p) || self.repos.states.get(&p.id).is_some_and(|s| !s.files.is_empty()));
        let after = repos.split_off(repos.iter().position(is_open).map_or(0, |at| at + 1));
        (repos, after)
    }

    pub(super) fn repo_head(&mut self, ui: &mut Ui, repo: &Project, open: bool) {
        let mut branch_at = None;
        let row = row_of(ui, HEAD, &repo.name, false, 0.0, |ui| {
            let (caret, _) = ui.allocate_exact_size(egui::Vec2::splat(12.0), Sense::hover());
            disclosure_caret(ui, caret, if open { 1.0 } else { 0.0 }, p().faint, 12.0);
            self.project_badge(ui, repo, 16.0, Sense::hover());
            if !open {
                return self.repo_line(ui, repo);
            }
            self.repo_name(ui, repo);
            let branch = self.poll_branch(ui.ctx()).map(str::to_owned);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if let Some(branch) = branch {
                    let text = RichText::new(&branch).font(mono(12.0)).color(p().link);
                    branch_at = Some(ui.add(egui::Button::new((text, ico(icon::CARET_DOWN).size(11.0).color(p().faint))).frame_when_inactive(false).truncate()));
                }
            });
        });
        self.hot.entry(if open { "repo-open" } else { "repo-head" }).or_insert(row.rect);
        if let Some(button) = branch_at {
            self.branch_popup(ui, &button.on_hover_text("Switch branch"), 260.0);
        }
        if row.clicked() && !open {
            self.pick_repo(&repo.id);
            ui.ctx().request_repaint();
        }
    }

    pub(super) fn repo_picker(&mut self, ui: &mut Ui, all: bool) {
        let repos = self.project_repos();
        let shown = self.git_project_id().filter(|_| !(all && !self.repos.narrowed));
        let shown = repos.iter().find(|p| Some(&p.id) == shown.as_ref()).cloned();
        let label = shown.as_ref().map_or("All repos", |p| p.name.as_str()).to_string();
        let width = ui.painter().layout_no_wrap(label.clone(), medium(13.0), p().text).size().x.min(180.0) + if shown.is_some() { 64.0 } else { 40.0 };
        let width = width.min(ui.available_width());
        ui.allocate_ui(egui::vec2(width, 30.0), |ui| {
            ui.painter().rect_filled(ui.max_rect(), 8, p().tint);
            let button = row_of(ui, 30.0, "Choose a repo", false, 0.0, |ui| {
                if let Some(repo) = &shown {
                    self.project_badge(ui, repo, 16.0, Sense::hover());
                }
                ui.add(egui::Label::new(RichText::new(&label).font(medium(13.0)).color(p().text)).truncate());
                ui.label(ico(icon::CARET_DOWN).size(12.0).color(p().faint));
            });
            self.hot.insert("repo-picker", button.rect);
            egui::Popup::menu(&button).width(280.0).show(|ui| {
                menu_rows(ui);
                ui.set_width(280.0);
                ui.spacing_mut().item_spacing.y = 1.0;
                if all && row_of(ui, 32.0, "All repos", shown.is_none(), 0.0, |ui| name(ui, "All repos")).clicked() {
                    self.repos.narrowed = false;
                    ui.close();
                }
                egui::ScrollArea::vertical().max_height(320.0).show(ui, |ui| {
                    for repo in &repos {
                        let on = shown.as_ref().is_some_and(|p| p.id == repo.id);
                        let row = row_of(ui, 32.0, &repo.name, on, 0.0, |ui| {
                            self.project_badge(ui, repo, 16.0, Sense::hover());
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if on {
                                    ui.label(ico(icon::CHECK).size(13.0).color(p().text));
                                }
                                ui.with_layout(Layout::left_to_right(Align::Center), |ui| self.repo_line(ui, repo));
                            });
                        });
                        if row.clicked() {
                            self.pick_repo(&repo.id);
                            self.repos.narrowed = true;
                            ui.close();
                        }
                    }
                });
            });
        });
    }

    pub(super) fn all_pulls(&mut self, ui: &mut Ui) -> Option<(String, String)> {
        let repos = self.project_repos();
        let main = repos.first()?.parent.clone()?;
        if let Some((owner, found)) = self.repos.pulls_job.as_ref().and_then(|(owner, job)| Some((owner.clone(), take(job)?))) {
            (self.repos.pulls, self.repos.pulls_job) = (Some((owner, found)), None);
        }
        let mut picked = None;
        let mut refresh = false;
        ui.horizontal(|ui| {
            self.repo_picker(ui, true);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let idle = self.repos.pulls_job.is_none();
                refresh = reloading(ui, icon::ARROWS_CLOCKWISE, !idle, |ui| icon_button(ui, icon::ARROWS_CLOCKWISE, "Refresh pull requests", false, idle)).on_hover_text("Refresh").clicked();
            });
        });
        ui.add_space(4.0);
        let kept = self.repos.pulls.take_if(|(owner, _)| *owner == main);
        if kept.is_none() && self.repos.pulls_job.is_none() {
            self.repos.more_pulls = 0;
        }
        let due = self.repos.pulls_at.is_none_or(|at| at.elapsed() >= PULLS_EVERY);
        ui.ctx().request_repaint_after(PULLS_EVERY);
        if (kept.is_none() || refresh || due) && self.repos.pulls_job.is_none() {
            self.repos.pulls_at = Some(Instant::now());
            let limit = PULLS_EACH + self.repos.more_pulls;
            let asked = repos.iter().map(|p| (p.id.clone(), p.name.clone(), p.path.clone())).collect();
            self.repos.pulls_job = Some((main, spawn_job(ui.ctx(), move || read_pulls(asked, limit))));
        }
        let Some((_, Pulls { rows: pulls, failed, more, .. })) = &kept else {
            pr_helper::pull_rows_loading(ui, Skeleton::new(ui, ui.id().with("all-pulls")), &[0.76, 0.64, 0.82]);
            return None;
        };
        let mut reasons: Vec<&str> = failed.iter().map(|(_, why)| why.as_str()).collect();
        reasons.sort_unstable();
        reasons.dedup();
        for why in reasons {
            let names: Vec<&str> = failed.iter().filter(|(_, w)| w == why).map(|(name, _)| name.as_str()).collect();
            ui.add(egui::Label::new(RichText::new(format!("Could not read {}. {}", names.join(", "), crate::github::one_line(why, 200))).size(12.0).color(p().muted)).wrap());
            ui.add_space(4.0);
        }
        if failed.len() == repos.len() {
            self.repos.pulls = kept;
            return None;
        }
        let (open, closed): (Vec<_>, Vec<_>) = pulls.iter().partition(|(_, pull)| pull.pr.state == "OPEN");
        for (title, rows, none) in [("Open", open, "No open pull requests."), ("Merged and closed", closed, "None yet.")] {
            activity::row_heading(ui, title);
            if rows.is_empty() {
                activity::row_note(ui, RichText::new(none));
            }
            for (id, pull) in rows {
                let repo = repos.iter().find(|p| p.id == *id);
                if pr_helper::pull_row(ui, pull, |ui| if let Some(repo) = repo { self.repo_tag(ui, repo) }) {
                    picked = Some((id.clone(), pull.pr.url.clone()));
                }
            }
        }
        if *more && pr_helper::more_pulls(ui) && self.repos.pulls_job.is_none() {
            self.repos.more_pulls += pr_helper::MORE_PULLS;
            self.repos.pulls_at = None;
        }
        self.repos.pulls = kept;
        picked
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn seeded(dir: &crate::core::tests::TestDir) -> (App, String, [String; 2]) {
        let root = dir.0.join("shop");
        let paths = ["api", "web"].map(|name| root.join(name).to_string_lossy().into_owned());
        for path in &paths {
            std::fs::create_dir_all(format!("{path}/.git")).unwrap();
        }
        let store = crate::store::Store::open(dir.0.join("data"));
        let lock = store.lock().unwrap();
        let app = App::new(Core::new(store, || {}), lock, Default::default());
        let main = app.core.open_main_project(&root.to_string_lossy());
        app.core.find_repos(&main, true);
        (app, main, paths)
    }

    #[test]
    fn git_views_follow_the_picked_repo_and_the_terminal_stays_in_the_project() {
        let dir = crate::core::tests::TestDir::new();
        let (mut app, main, [api, web]) = seeded(&dir);
        let root = dir.0.join("shop").to_string_lossy().into_owned();
        let repos = app.core.lock().repos(&main).map(|p| p.id.clone()).collect::<Vec<_>>();
        let whole = app.core.new_thread(&main, Provider::Claude, "default", None);
        app.open_thread(main.clone(), whole.clone());
        assert_eq!((app.git_dir(), app.terminal_path()), (Some(api.clone()), Some(root.clone())));
        app.pick_repo(&repos[1]);
        assert_eq!((app.git_dir(), app.terminal_path()), (Some(web.clone()), Some(root)));
        assert_eq!(app.git_project_id().as_ref(), Some(&repos[1]));

        let own = app.core.new_thread(&repos[0], Provider::Claude, "default", None);
        app.open_thread(repos[0].clone(), own);
        assert_eq!((app.git_dir(), app.terminal_path()), (Some(api.clone()), Some(api.clone())));
        app.pick_repo(&repos[1]);
        assert_eq!((app.git_dir(), app.terminal_path()), (Some(web), Some(api.clone())));
        app.pick_repo(&repos[0]);
        assert_eq!(app.git_dir(), Some(api));
        app.core.set_project_archived(&repos[1], true);
        app.pick_repo(&repos[1]);
        assert!(app.picked_repo(&app.core.lock()).is_none());
    }

    #[test]
    fn a_link_finds_its_repo_and_not_one_with_a_longer_name() {
        let dir = crate::core::tests::TestDir::new();
        let (mut app, main, _) = seeded(&dir);
        let repos = app.core.lock().repos(&main).map(|p| p.id.clone()).collect::<Vec<_>>();
        app.project = Some(main);
        for (id, url) in repos.iter().zip(["https://github.com/o/shop", "https://github.com/o/shop-web"]) {
            app.repos.states.insert(id.clone(), RepoState { url: Some(url.into()), ..Default::default() });
        }
        let of = |url: &str| app.repo_of(url).map(|p| p.id);
        assert_eq!(of("https://github.com/O/shop-web/pull/3").as_ref(), Some(&repos[1]));
        assert_eq!(of("https://github.com/o/shop/pull/3").as_ref(), Some(&repos[0]));
        assert_eq!(of("https://github.com/o/other/pull/3"), None);
        crate::github::moved("https://github.com/o/shop-web", "o/storefront").unwrap();
        assert_eq!(of("https://github.com/o/storefront/pull/3").as_ref(), Some(&repos[1]), "renamed on GitHub");
        assert!(app.repo_urls().contains(&"https://github.com/o/storefront".to_string()));
    }

    #[test]
    fn the_repo_that_changed_last_opens_first() {
        let dir = crate::core::tests::TestDir::new();
        let (app, main, _) = seeded(&dir);
        let repos: Vec<Project> = app.core.lock().repos(&main).cloned().collect();
        let at = |secs| RepoState { changed_at: Some(std::time::UNIX_EPOCH + Duration::from_secs(secs)), ..Default::default() };
        assert_eq!(changed_last(&repos, &HashMap::new()).map(|p| &p.id), Some(&repos[0].id));
        let states = HashMap::from([(repos[0].id.clone(), at(5)), (repos[1].id.clone(), at(9))]);
        assert_eq!(changed_last(&repos, &states).map(|p| &p.id), Some(&repos[1].id));
    }

    #[test]
    fn a_whole_project_agent_holds_its_repos_branch_and_a_switch_reports_with_the_panel_open() {
        let dir = crate::core::tests::TestDir::new();
        let (mut app, main, [api, web]) = seeded(&dir);
        let repos = app.core.lock().repos(&main).map(|p| p.id.clone()).collect::<Vec<_>>();
        let whole = app.core.new_thread(&main, Provider::Claude, "default", None);
        assert!(!app.folder_busy(&api));
        app.core.edit(&whole, |t| t.status = Status::Running);
        assert!(app.folder_busy(&api) && app.folder_busy(&web));
        app.core.edit(&whole, |t| t.status = Status::Idle);
        let own = app.core.new_thread(&repos[0], Provider::Claude, "default", None);
        app.core.edit(&own, |t| t.status = Status::Running);
        assert!(app.folder_busy(&api) && !app.folder_busy(&web));

        app.open_thread(main, whole);
        app.show_changes = true;
        app.side.branches.switch_done("topic", Err("local changes".into()));
        app.update_git(&egui::Context::default());
        assert!(app.shown_toast("Could not switch to topic"));
    }

    #[test]
    fn a_listed_pull_request_ignores_the_repo_picked_elsewhere() {
        let dir = crate::core::tests::TestDir::new();
        let (mut app, main, [api, web]) = seeded(&dir);
        let repos = app.core.lock().repos(&main).map(|p| p.id.clone()).collect::<Vec<_>>();
        app.project = Some(repos[0].clone());
        app.pick_repo(&repos[1]);
        assert_eq!(app.git_dir(), Some(web));
        app.repos.unpicked = true;
        assert_eq!((app.git_project_id().as_ref(), app.git_dir()), (Some(&repos[0]), Some(api)));
        assert!(app.can_copy());
        app.project = Some(main);
        assert!(!app.can_copy());
    }
}
