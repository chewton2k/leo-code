use super::*;
use crate::github::{self, Entry, Glance, Listing, Picked};

const ISSUE_ROW_HEIGHT: f32 = 34.0;

fn glance_loading(ui: &mut Ui, skeleton: Skeleton) {
    skeleton.label(ui, ui.available_width() * 0.64, egui::FontId::proportional(12.0));
    ui.add_space(12.0);
    let font = egui::TextStyle::Body.resolve(ui.style());
    for fraction in [0.94, 0.78, 0.55] {
        skeleton.label(ui, ui.available_width() * fraction, font.clone());
    }
}

const FIELD: &str = "issues-query";
const BODY: f32 = 236.0;
const WIDE: f32 = 700.0;
const FULL: f32 = 860.0;
const LIST: f32 = 470.0;

pub(super) struct Issues {
    project: String,
    dir: String,
    query: String,
    sel: usize,
    job: Option<Job<Result<Listing, String>>>,
    list: Option<Result<Listing, String>>,
    picking: Option<(Entry, Job<Result<Picked, String>>)>,
    /// The pick GitHub did not give, and why.
    failed: Option<(Entry, String)>,
    /// Only issues (`false`) or only pull requests (`true`).
    only: Option<bool>,
    glances: std::collections::HashMap<String, Result<Glance, String>>,
    glancing: Option<(String, Job<Result<Glance, String>>)>,
    both: bool,
    ask: Option<Ask>,
}

pub(super) struct Ask {
    pub(super) pull: crate::git::Pr,
    pub(super) request: String,
    pub(super) fixing: Option<Box<dyn FnOnce(String) + Send>>,
}

fn take<T>(job: &Job<T>) -> Option<T> {
    job.lock().unwrap_or_else(|e| e.into_inner()).take()
}

fn matches(entry: &Entry, needle: &str) -> bool {
    needle.is_empty() || entry.title.to_lowercase().contains(needle) || format!("#{}", entry.number).contains(needle) || entry.tag.to_lowercase().contains(needle)
}

fn starter(pull: bool) -> &'static str {
    if pull { "Pick this up and get it ready to merge." } else { "Find the cause and fix it." }
}

fn tag_color(entry: &Entry) -> Color32 {
    if !entry.pull {
        return p().muted;
    }
    let tag = entry.tag.as_str();
    if tag.ends_with("failed") || tag == "Conflicts" || tag.eq_ignore_ascii_case("checks failing") {
        p().bad
    } else if tag == "Changes requested" || tag == "Checks running" || tag.eq_ignore_ascii_case("review requested") {
        p().warn
    } else if tag == "Ready to merge" {
        p().good
    } else if tag == "Draft" {
        p().faint
    } else {
        p().muted
    }
}

fn glance_meta(number: u64, glance: &Glance, now: i64) -> String {
    let age = glance.created.map_or_else(String::new, |at| history::age(now, at).to_lowercase());
    let opened = if age.is_empty() { age } else { format!(" · opened {age}") };
    let comments = match glance.comments {
        0 => String::new(),
        1 => " · 1 comment".into(),
        n => format!(" · {n} comments"),
    };
    format!("#{number}{opened}{comments}")
}

impl App {
    /// The pick a new thread in this project starts from.
    pub(super) fn picked(&self) -> Option<&Picked> {
        self.picked.get(self.project.as_ref().filter(|_| self.thread.is_none())?)
    }

    pub(super) fn issues_button(&mut self, ui: &mut Ui) {
        let tip = "Start from an issue or pull request";
        let open = toggle_button(ui, icon::GITHUB_LOGO, tip, "", self.picked().is_some());
        self.hot.insert("issues", open.rect);
        if open.clicked()
            && let (Some(project), Some(dir)) = (self.project.clone(), self.project_path())
        {
            self.open_issues(ui.ctx(), project, dir);
        }
    }

    pub(super) fn open_issues(&mut self, ctx: &egui::Context, project: String, dir: String) {
        let cwd = dir.clone();
        let job = Some(spawn_job(ctx, move || github::list(&cwd)));
        self.issues = Some(Issues {
            project,
            dir,
            query: String::new(),
            sel: 0,
            job,
            list: None,
            picking: None,
            failed: None,
            only: None,
            glances: Default::default(),
            glancing: None,
            both: false,
            ask: None,
        });
    }

    /// A new thread in this project that starts from `entry`.
    pub(super) fn start_from(&mut self, ctx: &egui::Context, entry: Entry) {
        let (Some(project), Some(dir)) = (self.project.clone(), self.project_path()) else { return };
        self.new_thread();
        self.sync_draft();
        self.open_issues(ctx, project, dir.clone());
        if let Some(issues) = &mut self.issues {
            let picked = entry.clone();
            issues.picking = Some((entry, spawn_job(ctx, move || github::pick(&dir, &picked))));
        }
    }

    pub(super) fn start_asking(&mut self, ctx: &egui::Context, entry: Entry, ask: Ask) {
        let Some(project) = self.git_project_id() else { return };
        let Some(dir) = self.core.lock().project(&project).map(|p| p.path.clone()) else { return };
        if !self.core.lock().settings.prefs(self.choice_for(&project).0).enabled {
            self.toast_as(Tone::Warn, "Enable the provider in Settings before sending.");
            return;
        }
        self.open_issues(ctx, project, dir.clone());
        if let Some(issues) = &mut self.issues {
            let picked = entry.clone();
            issues.picking = Some((entry, spawn_job(ctx, move || github::pick(&dir, &picked))));
            issues.ask = Some(ask);
        }
    }

    fn choice_for(&self, project: &str) -> (Provider, String, String) {
        let over = self.core.lock().model_override(project).cloned();
        over.or_else(|| self.own_choice.clone()).unwrap_or_else(|| (self.provider, self.model.clone(), self.effort.clone()))
    }

    fn start_asked(&mut self, project: &str, picked: Picked, ask: Ask) {
        let (provider, model, effort) = self.choice_for(project);
        let (id, here) = (self.core.new_thread(project, provider, &model, None), picked.here);
        self.core.edit(&id, |t| {
            t.effort = Some(effort).filter(|e| !e.is_empty());
            (t.title, t.worktree_pending, t.harness.from) = (picked.title, !here, Some(picked.from));
        });
        let Some(started) = ask.fixing else {
            self.core.send(&id, &ask.request);
            self.toast_as(Tone::Good, "Started an agent on this branch");
            self.open_thread(project.into(), id);
            return;
        };
        if here {
            let dir = self.core.lock().project(project).map(|p| p.path.clone()).unwrap_or_default();
            let thread = id.clone();
            self.core.fix_pull_finding(&id, &dir, &ask.pull, &ask.request, move || started(thread));
        } else {
            self.core.fix_in_new_copy(&id, &ask.pull, &ask.request);
            started(id);
        }
        self.toast_as(Tone::Good, "Started an agent on this branch");
    }

    /// The pick above the message, with a way to drop it.
    pub(super) fn picked_row(&mut self, ui: &mut Ui) {
        let Some((pull, block)) = self.picked().map(|p| (p.from.pull.is_some(), p.block.clone())) else { return };
        let title = github::parts(&block).into_iter().find_map(|p| if let github::Part::Data { title, .. } = p { Some(title.to_string()) } else { None }).unwrap_or_default();
        let glyph = if pull { icon::GIT_PULL_REQUEST } else { icon::GITHUB_LOGO };
        let (_, drop) = super::composer::attachment_chip(ui, glyph, &title, p().link, &format!("Remove {title}"));
        if drop && let Some(project) = &self.project {
            self.picked.remove(project);
            if self.draft == starter(pull) {
                self.draft.clear();
            }
        }
    }

    /// The branch a pick will work on, in place of "Try two".
    pub(super) fn picked_branch(&self) -> Option<String> {
        let (from, project) = (&self.picked()?.from, self.project.as_ref()?);
        Some(if from.pull.is_some() { from.name.clone() } else { format!("{}{}", self.core.lock().branch_prefix(project), from.name) })
    }

    fn take_pick(&mut self, project: String, picked: Picked) {
        if self.draft.trim().is_empty() || self.draft == starter(true) || self.draft == starter(false) {
            self.draft = starter(picked.from.pull.is_some()).into();
        }
        self.copy_picks.remove(&project);
        (self.worktree, self.second, self.focus_composer) = (!picked.here, None, true);
        self.picked.insert(project, picked);
    }

    pub(super) fn issues_ui(&mut self, ctx: &egui::Context) {
        let Some(mut issues) = self.issues.take() else { return };
        if let Some(list) = issues.job.as_ref().and_then(take) {
            (issues.list, issues.job) = (Some(list), None);
        }
        if let Some((entry, result)) = issues.picking.as_ref().and_then(|(entry, job)| Some((entry.clone(), take(job)?))) {
            issues.picking = None;
            match result {
                Ok(picked) => {
                    if let Some(ask) = issues.ask {
                        if ask.pull.url == entry.url {
                            return self.start_asked(&issues.project, picked, ask);
                        }
                        self.select_project(issues.project.clone());
                        self.new_thread();
                        self.sync_draft();
                    }
                    self.take_pick(issues.project.clone(), picked);
                    if issues.both {
                        self.second = Some(self.default_second());
                    }
                    return;
                }
                Err(why) => issues.failed = Some((entry, why)),
            }
        }
        let listing = issues.list.as_ref().and_then(|l| l.as_ref().ok()).cloned().unwrap_or_default();
        let needle = issues.query.trim().to_lowercase();
        let shown = |e: &Entry| issues.only.is_none_or(|pull| e.pull == pull) && matches(e, &needle);
        let (mut rows, mut refused) = (vec![], None);
        match github::pasted(&issues.query, &listing.url) {
            Some(Ok(link)) => rows.push(listing.entries.iter().find(|e| e.url == link.url).cloned().unwrap_or(link)),
            Some(Err(why)) => refused = Some(why),
            None => rows.extend(listing.entries.iter().filter(|e| shown(e)).cloned()),
        }
        let count = rows.len();
        let (mut down, mut up, mut enter, mut leave) = (false, false, false, false);
        ctx.input_mut(|i| {
            enter = i.consume_key(egui::Modifiers::NONE, Key::Enter);
            down = i.consume_key(egui::Modifiers::NONE, Key::ArrowDown);
            up = i.consume_key(egui::Modifiers::NONE, Key::ArrowUp);
            leave = i.consume_key(egui::Modifiers::NONE, Key::Escape);
        });
        if count > 0 {
            issues.sel = (issues.sel + usize::from(down) + if up { count - 1 } else { 0 }) % count;
        }
        let mut chosen = rows.get(issues.sel).filter(|_| enter).cloned();
        let (mut sign_in, mut again, mut both) = (false, false, false);
        let width = (ctx.content_rect().width() - 80.0).clamp(280.0, FULL);
        let wide = width >= WIDE;
        let height = (ctx.content_rect().height() - 320.0).clamp(BODY, 400.0);
        let frame = Frame::new().fill(p().raised).stroke(Stroke::new(1.0, p().line)).corner_radius(16).shadow(pop());
        let id = egui::Id::new("issues");
        let area = egui::Modal::default_area(id).anchor(egui::Align2::CENTER_TOP, egui::vec2(0.0, 96.0));
        let modal = egui::Modal::new(id).area(area).frame(frame).show(ctx, |ui| {
            ui.set_width(width);
            ui.spacing_mut().item_spacing.y = 0.0;
            Frame::new().inner_margin(Margin::symmetric(16, 10)).show(ui, |ui| {
                let edit = ui.allocate_ui_with_layout(egui::vec2(ui.available_width(), 34.0), Layout::right_to_left(Align::Center), |ui| {
                    leave |= toggle_button(ui, icon::X, "Close issue picker", "", false).clicked();
                    if wide && choice(ui, &mut issues.only, &[(None, "All"), (Some(false), "Issues"), (Some(true), "Pull requests")]) {
                        issues.sel = 0;
                    }
                    ui.add(text_field(egui::TextEdit::singleline(&mut issues.query)).id(egui::Id::new(FIELD))
                        .hint_text("Search issues and pull requests or paste a link").desired_width(f32::INFINITY))
                }).inner;
                if ui.memory(|m| m.focused().is_none()) {
                    edit.request_focus();
                }
                if edit.changed() {
                    (issues.sel, issues.failed) = (0, None);
                }
            });
            let line = ui.cursor();
            ui.painter().hline(line.x_range(), line.min.y, Stroke::new(1.0, p().line));
            let loading = issues.list.is_none() && issues.picking.is_none() && issues.failed.is_none();
            let split = wide && (loading || !rows.is_empty() && issues.picking.is_none() && issues.failed.is_none() && issues.list.as_ref().is_some_and(Result::is_ok));
            let list_width = if split { width * LIST / FULL } else { width };
            let top = ui.cursor().min;
            let listed = ui.allocate_ui_with_layout(egui::vec2(list_width, BODY), Layout::top_down(Align::Min), |ui| {
                ui.set_width(list_width);
                Frame::new().inner_margin(8).show(ui, |ui| {
                ui.set_min_height(BODY);
                let quiet = |ui: &mut Ui, text: &str| {
                    Frame::new().inner_margin(Margin::symmetric(8, 8)).show(ui, |ui| ui.add(egui::Label::new(RichText::new(text).color(p().muted)).wrap()));
                };
                let failed = issues.failed.as_ref().map(|(_, why)| why.clone()).or_else(|| issues.list.as_ref().and_then(|l| l.as_ref().err().cloned()));
                if let Some(why) = failed {
                    Frame::new().inner_margin(Margin { left: 4, right: 4, top: 12, bottom: 0 }).show(ui, |ui| {
                        error_state_with(ui, "Could not load issues", &why, |ui| {
                            if why == github::SIGNED_OUT {
                                sign_in = ui.add(secondary_button("Sign in from the terminal")).clicked();
                            } else {
                                again = icon_pill_button(ui, icon::ARROWS_CLOCKWISE, "Try again", "Try again").clicked();
                            }
                        });
                    });
                } else if let Some((entry, _)) = &issues.picking {
                    quiet(ui, &format!("Reading #{}…", entry.number));
                } else if issues.list.is_none() {
                    let skeleton = Skeleton::new(ui, ui.id().with("issues-loading"));
                    egui::ScrollArea::vertical().id_salt("issue-rows").max_height(height).auto_shrink([false, true]).show(ui, |ui| {
                        ui.spacing_mut().item_spacing.y = 0.0;
                        for pull in [false, true].into_iter().filter(|pull| issues.only.is_none_or(|only| only == *pull)) {
                            ui.add_space(6.0);
                            ui.horizontal(|ui| {
                                ui.add_space(8.0);
                                ui.label(RichText::new(if pull { "Pull requests" } else { "Issues" }).size(12.0).color(p().muted));
                            });
                            ui.add_space(4.0);
                            for fraction in [0.76, 0.57, 0.68] {
                                skeleton.row(ui, ISSUE_ROW_HEIGHT, 0.0, |ui| {
                                    skeleton.label(ui, 36.0, mono(12.0));
                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                        if ui.available_width() > 200.0 {
                                            skeleton.label(ui, 40.0, egui::FontId::proportional(12.0));
                                        }
                                        ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                                            skeleton.label(ui, ui.available_width() * fraction, egui::TextStyle::Body.resolve(ui.style()));
                                        });
                                    });
                                });
                            }
                        }
                    });
                } else if let Some(why) = &refused {
                    quiet(ui, why);
                } else if listing.entries.is_empty() && needle.is_empty() {
                    Frame::new().inner_margin(Margin::symmetric(8, 16)).show(ui, |ui| {
                        empty_state(
                            ui,
                            icon::CHECK_CIRCLE,
                            &format!("Nothing open in {}", listing.repo),
                            "Paste a link to use a closed one.",
                            None,
                        );
                    });
                } else if rows.is_empty() {
                    Frame::new().inner_margin(Margin::symmetric(8, 16)).show(ui, |ui| {
                        empty_state(ui, icon::MAGNIFYING_GLASS, "No matches", "Try another search or paste a link.", None);
                    });
                } else {
                    egui::ScrollArea::vertical().id_salt("issue-rows").max_height(height).auto_shrink([false, true]).show(ui, |ui| {
                        ui.spacing_mut().item_spacing.y = 0.0;
                        let mut heading = None;
                        for (i, entry) in rows.iter().enumerate() {
                            if heading != Some(entry.pull) {
                                heading = Some(entry.pull);
                                ui.add_space(6.0);
                                ui.horizontal(|ui| {
                                    ui.add_space(8.0);
                                    ui.label(RichText::new(if entry.pull { "Pull requests" } else { "Issues" }).size(12.0).color(p().muted));
                                });
                                ui.add_space(4.0);
                            }
                            let row = row_of(ui, ISSUE_ROW_HEIGHT, &entry.title, i == issues.sel, 0.0, |ui| {
                                ui.label(RichText::new(format!("#{}", entry.number)).font(mono(12.0)).color(p().muted));
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    if !entry.tag.is_empty() && ui.available_width() > 200.0 {
                                        ui.add(egui::Label::new(RichText::new(&entry.tag).size(12.0).color(tag_color(entry))).truncate());
                                    }
                                    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                                        ui.add(egui::Label::new(RichText::new(&entry.title).color(p().text)).truncate());
                                    });
                                });
                            });
                            if i == 0 {
                                self.hot.insert("issue-first", row.rect);
                            }
                            if i == issues.sel && (down || up) {
                                row.scroll_to_me(None);
                            }
                            let row = row.on_hover_text(format!("#{} {}  {}", entry.number, entry.title, entry.tag));
                            if row.double_clicked() || row.clicked() && !split {
                                chosen = Some(entry.clone());
                            } else if row.clicked() {
                                issues.sel = i;
                            }
                        }
                    });
                }
                });
            });
            if !split {
                return;
            }
            let entry = rows.get(issues.sel);
            if !loading && entry.is_none() {
                return;
            }
            let height = listed.response.rect.height();
            let left = top.x + list_width;
            ui.painter().vline(left, top.y..=top.y + height, Stroke::new(1.0, p().line));
            let pane = egui::Rect::from_min_size(egui::pos2(left, top.y), egui::vec2(width - list_width, height)).shrink(16.0);
            ui.scope_builder(egui::UiBuilder::new().max_rect(pane).layout(Layout::bottom_up(Align::Min)), |ui| {
                let Some(entry) = entry else {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 8.0;
                        ui.add_enabled(false, primary_button("Start on this"));
                        if issues.only != Some(true) {
                            ui.add_enabled(false, secondary_button("Try two"));
                        }
                    });
                    ui.add_space(8.0);
                    ui.with_layout(Layout::top_down(Align::Min), |ui| {
                        let skeleton = Skeleton::new(ui, ui.id().with("issue-preview-loading"));
                        skeleton.label(ui, ui.available_width() * 0.78, medium(15.0));
                        ui.add_space(4.0);
                        glance_loading(ui, skeleton);
                    });
                    return;
                };
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    if ui.add(primary_button("Start on this")).clicked() {
                        chosen = Some(entry.clone());
                    }
                    if !entry.pull && ui.add(secondary_button("Try two")).on_hover_text("Ask two models and keep the better answer").clicked() {
                        (chosen, both) = (Some(entry.clone()), true);
                    }
                });
                ui.add_space(8.0);
                ui.with_layout(Layout::top_down(Align::Min), |ui| {
                    egui::ScrollArea::vertical().id_salt(("issue-glance", &entry.url)).auto_shrink([false, false]).show(ui, |ui| {
                        ui.add(egui::Label::new(RichText::new(&entry.title).font(medium(15.0)).color(p().text)).wrap());
                        ui.add_space(4.0);
                        match issues.glances.get(&entry.url) {
                            Some(Ok(glance)) => {
                                ui.label(RichText::new(glance_meta(entry.number, glance, crate::core::unix_now())).size(12.0).color(p().faint));
                                ui.add_space(12.0);
                                let body = if glance.body.is_empty() { "No description." } else { &glance.body };
                                ui.add(egui::Label::new(RichText::new(body).color(p().muted)).wrap());
                            }
                            Some(Err(why)) => {
                                ui.add_space(8.0);
                                ui.add(egui::Label::new(RichText::new(why).color(p().muted)).wrap());
                            }
                            None => glance_loading(ui, Skeleton::new(ui, ui.id().with(("glance-loading", &entry.url)))),
                        }
                    });
                });
            });
        });
        if let Some(result) = issues.glancing.as_ref().and_then(|(_, job)| take(job))
            && let Some((url, _)) = issues.glancing.take()
        {
            issues.glances.insert(url, result);
            ctx.request_repaint();
        }
        if wide
            && issues.glancing.is_none()
            && let Some(entry) = rows.get(issues.sel).filter(|e| !issues.glances.contains_key(&e.url))
        {
            let (cwd, wanted) = (issues.dir.clone(), entry.clone());
            issues.glancing = Some((entry.url.clone(), spawn_job(ctx, move || github::glance(&cwd, &wanted))));
        }
        if again {
            match issues.failed.take() {
                Some((entry, _)) => chosen = Some(entry),
                None => return self.open_issues(ctx, issues.project, issues.dir),
            }
        }
        if let Some(entry) = chosen.filter(|_| issues.picking.is_none()) {
            let (cwd, wanted) = (issues.dir.clone(), entry.clone());
            issues.picking = Some((entry, spawn_job(ctx, move || github::pick(&cwd, &wanted))));
            (issues.failed, issues.both) = (None, both);
        }
        if sign_in {
            self.terminal_cmd = Some("gh auth login".into());
            self.open_terminal_drawer();
            return;
        }
        if !leave && !modal.backdrop_response.clicked() {
            self.issues = Some(issues);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_glance_says_when_it_was_opened_and_how_much_was_said() {
        let glance = Glance { body: String::new(), created: Some(1_000), comments: 3 };
        assert_eq!(glance_meta(42, &glance, 1_000 + 2 * 86_400), "#42 · opened 2 days ago · 3 comments");
        assert_eq!(glance_meta(7, &Glance::default(), 5_000), "#7");
    }

    #[test]
    fn a_branch_already_open_in_the_folder_is_worked_on_there() {
        let dir = crate::core::tests::TestDir::new();
        let core = dir.core();
        let project = core.open_project(dir.0.to_str().unwrap());
        let mut app = App::new(core.clone(), core.store.lock().unwrap(), Default::default());
        let from = crate::state::BranchFrom { name: "topic".into(), pull: Some(42), fork: false, url: "https://github.com/team/repo/pull/42".into() };
        app.project = Some(project.clone());
        app.sync_draft();
        for here in [true, false] {
            app.draft = "Resolve the conflicts".into();
            app.take_pick(project.clone(), Picked { title: "Retry".into(), block: String::new(), from: from.clone(), here });
            app.sync_draft();
            assert_eq!((app.worktree, app.draft.as_str()), (!here, "Resolve the conflicts"));
        }
    }

    #[test]
    fn fixing_a_pull_request_with_no_thread_starts_one_in_the_repo_it_belongs_to() {
        let dir = crate::core::tests::TestDir::new();
        let core = dir.core();
        let [own, shown] = ["own", "shown"].map(|name| {
            let at = dir.0.join(name);
            std::fs::create_dir_all(&at).unwrap();
            core.open_project(at.to_str().unwrap())
        });
        let mut app = App::new(core.clone(), core.store.lock().unwrap(), Default::default());
        app.project = Some(own.clone());
        app.show_project(Some(shown));
        app.draft = "Mine.".into();
        let url = "https://github.com/team/repo/pull/42".to_string();
        let pull = crate::git::Pr { number: 42, url: url.clone(), head: "abc".into(), branch: "topic".into(), state: "OPEN".into(), ..Default::default() };
        let from = crate::state::BranchFrom { name: "topic".into(), pull: Some(42), fork: false, url };
        let told = Arc::new(Mutex::new(None));
        for findings in [true, false] {
            let heard = told.clone();
            let fixing: Option<Box<dyn FnOnce(String) + Send>> = findings.then(|| Box::new(move |id| *heard.lock().unwrap() = Some(id)) as _);
            let picked = Picked { title: "Retry".into(), block: "the description".into(), from: from.clone(), here: false };
            app.start_asked(&own, picked, Ask { pull: pull.clone(), request: "Close the file.".into(), fixing });
        }
        let st = core.lock();
        let [fix, resolve] = &st.threads[..] else { panic!("{} threads", st.threads.len()) };
        assert_eq!(told.lock().unwrap().as_ref(), Some(&fix.id));
        let guard = crate::state::Fixing { turn: 1, from: Some("abc".into()), merge: false };
        assert_eq!((fix.project.as_str(), fix.harness.pull.number, fix.harness.pull.fixing.as_ref()), (own.as_str(), 42, Some(&guard)));
        assert!(!resolve.fixing() && resolve.project == own && app.thread.as_ref() == Some(&resolve.id));
        for t in [fix, resolve] {
            assert!(t.items[0].text.contains("Close the file.") && !t.items[0].text.contains("the description"), "{}", t.items[0].text);
        }
        assert_eq!(app.draft, "Mine.");
    }
}
