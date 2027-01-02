use super::*;
use super::thread::split_reason;
use crate::state::{Helper, HelperStatus};

const ENTRY: f32 = 42.0;

#[derive(Default)]
pub(super) struct Pulls(HashMap<String, Links>, Option<(String, u64, Job<Links>)>);

#[derive(Default)]
struct Links {
    rev: u64,
    finished: Vec<String>,
    scanned: usize,
    length: usize,
    last: String,
    all: Vec<String>,
}

fn pr_links(text: &str) -> impl Iterator<Item = String> + '_ {
    text.split("https://github.com/").skip(1).filter_map(|rest| {
        let mut parts = rest.splitn(4, '/');
        let (owner, repo, kind, tail) = (parts.next()?, parts.next()?, parts.next()?, parts.next()?);
        let named = |s: &str| !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c));
        let number = &tail[..tail.find(|c: char| !c.is_ascii_digit()).unwrap_or(tail.len())];
        (kind == "pull" && named(owner) && named(repo) && !number.is_empty()).then(|| format!("https://github.com/{owner}/{repo}/pull/{number}"))
    })
}

fn add_links(links: &mut Vec<String>, items: &[Item]) {
    for item in items {
        let said;
        let text = match item.kind {
            Kind::Assistant | Kind::User => {
                said = crate::github::shown(&item.text);
                said.as_ref()
            }
            // The row shows only a command's first line; the detail holds all of it.
            Kind::Tool if item.text.contains("gh pr create") || item.detail.contains("gh pr create") => &item.detail,
            _ => match item.opened_pull() {
                Some(url) => url,
                None => continue,
            },
        };
        for link in pr_links(text) {
            links.retain(|l| *l != link);
            links.push(link);
        }
    }
}

fn thread_links(before: Option<Links>, rev: u64, items: &[Item]) -> Links {
    let size = |items: &[Item]| items.iter().map(|i| i.text.len() + i.detail.len()).sum::<usize>();
    let same = |l: &Links| items.get(..l.scanned).is_some_and(|old| old.last().is_some_and(|i| i.id == l.last) && size(old) == l.length);
    let mut links = before.filter(same).unwrap_or_default();
    let finished = links.scanned + items[links.scanned..].iter().take_while(|i| i.done).count();
    add_links(&mut links.finished, &items[links.scanned..finished]);
    links.all.clone_from(&links.finished);
    add_links(&mut links.all, &items[finished..]);
    links.all.reverse();
    let last = items[..finished].last().map(|i| i.id.clone()).unwrap_or_default();
    Links { rev, scanned: finished, length: size(&items[..finished]), last, ..links }
}

fn ordered(helpers: &[Helper]) -> Vec<(&Helper, bool)> {
    let child = |h: &Helper| h.parent.as_ref().is_some_and(|p| helpers.iter().any(|o| o.id == *p));
    let mut tops: Vec<&Helper> = helpers.iter().rev().filter(|h| !child(h)).collect();
    tops.sort_by_key(|h| h.status != HelperStatus::Running);
    tops.into_iter()
        .flat_map(|top| {
            let children = helpers.iter().filter(|h| h.parent.as_ref() == Some(&top.id)).map(|h| (h, true));
            std::iter::once((top, false)).chain(children)
        })
        .collect()
}

fn total(usage: &crate::state::Usage) -> u64 {
    usage.input.saturating_add(usage.cached).saturating_add(usage.output)
}

pub(super) fn heading(ui: &mut Ui, text: &str) {
    ui.add_space(8.0);
    ui.add(egui::Label::new(RichText::new(text).font(medium(12.0)).color(p().muted)).truncate());
}

pub(super) fn row_heading(ui: &mut Ui, text: &str) {
    ui.add_space(8.0);
    row_note(ui, RichText::new(text).font(medium(12.0)));
}

pub(super) fn row_note(ui: &mut Ui, text: RichText) {
    Frame::new().inner_margin(Margin::symmetric(8, 0)).show(ui, |ui| ui.add(egui::Label::new(text.color(p().muted)).truncate()));
}

pub(super) fn empty(ui: &mut Ui, title: &str, body: &str) {
    ui.add_space(16.0);
    empty_state(ui, icon::TRAY, title, body, None);
}

fn entry(ui: &mut Ui, (face, provider, color): (&(String, String), Provider, Color32), title: &str, meta: impl Into<egui::WidgetText>, selected: bool, indent: f32) -> egui::Response {
    row_of(ui, ENTRY, title, selected, indent, |ui| {
        ui.style_mut().interaction.selectable_labels = false;
        agent_mark(ui, face, provider, Some(color));
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            ui.add_space(3.0);
            ui.add(egui::Label::new(RichText::new(title).color(p().text)).truncate());
            ui.add(egui::Label::new(meta).truncate());
        });
    })
}

fn helper_meta(helper: &Helper, model: String) -> String {
    let status = match helper.status {
        HelperStatus::Running => "Running",
        HelperStatus::Done => "Done",
        HelperStatus::Failed => "Failed",
        HelperStatus::Stopped => "Stopped",
    };
    let mut meta = vec![status.to_string()];
    if !model.is_empty() {
        meta.push(model);
    }
    if helper.tokens > 0 {
        meta.push(format!("{} tokens", compact(helper.tokens)));
    }
    let seconds = helper.millis / 1000;
    if seconds >= 60 {
        meta.push(format!("{} min", seconds / 60));
    } else if seconds > 0 {
        meta.push(format!("{seconds} s"));
    }
    meta.join(" · ")
}

impl App {
    fn family(&self) -> Vec<Thread> {
        let Some(mut root) = self.thread.clone() else { return vec![] };
        let st = self.core.lock();
        while let Some(parent) = st.thread(&root).and_then(|t| t.parent.clone()) {
            root = parent;
        }
        let mut ids = st.descendants(&root);
        ids.insert(0, root);
        ids.iter().filter_map(|id| st.thread(id)).map(|t| Thread { helpers: t.helpers.clone(), ..t.list_entry() }).collect()
    }

    pub(super) fn agents_content(&mut self, ui: &mut Ui) {
        let family = self.family();
        if family.len() < 2 && family.iter().all(|t| t.helpers.is_empty()) {
            return empty(ui, "No agents yet", "Workers and sub-agents this thread starts show here.");
        }
        let mut open = None;
        // With more than one list, each scrolls on its own so a long one cannot push the rest out of sight.
        let lists = usize::from(family.len() > 1) + family.iter().filter(|t| !t.helpers.is_empty()).count();
        let tallest = if lists > 1 { (ui.available_height() * 0.45).max(160.0) } else { f32::INFINITY };
        let list = |salt: egui::Id| egui::ScrollArea::vertical().id_salt(salt).max_height(tallest).auto_shrink([false, true]);
        egui::ScrollArea::vertical().id_salt("agents-panel").auto_shrink([false, true]).show(ui, |ui| {
            if let Some((lead, rest)) = family.split_first().filter(|(_, rest)| !rest.is_empty()) {
                let mut workers: Vec<&Thread> = rest.iter().collect();
                workers.sort_by_key(|t| match t.status {
                    Status::WaitingApproval => 0,
                    Status::Running | Status::Stopping => 1,
                    Status::Failed => 2,
                    _ => 3,
                });
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let busy = rest.iter().filter(|t| t.busy()).count();
                        if busy > 0 {
                            let stop = ui.add(egui::Button::new(RichText::new("Stop all").size(12.0).color(p().muted)).frame_when_inactive(false));
                            self.hot.insert("agents-stop-all", stop.rect);
                            if stop.on_hover_text("Stop every working agent below the lead").clicked() {
                                for t in rest.iter().filter(|t| t.busy()) {
                                    self.core.stop(&t.id);
                                }
                            }
                        }
                        ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                            ui.add_space(8.0);
                            let title = RichText::new(format!("Under {}", lead.title)).font(medium(12.0)).color(p().muted);
                            if ui.add(egui::Button::new(title).frame(false).truncate()).on_hover_text("Open the lead thread").clicked() {
                                open = Some((lead.project.clone(), lead.id.clone()));
                            }
                        });
                    });
                });
                let done = workers.split_off(workers.partition_point(|t| !matches!(t.status, Status::Idle | Status::Cancelled)));
                list(egui::Id::new("agent-threads")).show(ui, |ui| {
                    let mut row = |app: &mut Self, ui: &mut Ui, t: &Thread| {
                        if app.worker_row(ui, t) {
                            open = Some((t.project.clone(), t.id.clone()));
                        }
                    };
                    for t in workers {
                        row(self, ui, t);
                    }
                    if !done.is_empty() {
                        let title = RichText::new(format!("Finished · {}", done.len())).size(12.0).color(p().muted);
                        egui::CollapsingHeader::new(title).id_salt(("finished-workers", &lead.id)).show(ui, |ui| {
                            for t in done {
                                row(self, ui, t);
                            }
                        });
                    }
                });
            }
            for t in family.iter().filter(|t| !t.helpers.is_empty()) {
                if family.len() > 1 {
                    row_heading(ui, &format!("Sub-agents of {}", t.title));
                } else {
                    row_heading(ui, "Sub-agents");
                }
                let rows = ordered(&t.helpers);
                let running = |group: &&[(&Helper, bool)]| group.iter().any(|(h, _)| h.status == HelperStatus::Running);
                let busy = t.helpers.iter().any(|h| h.status == HelperStatus::Running);
                let (shown, before): (Vec<_>, Vec<_>) = rows.chunk_by(|_, next| next.1).partition(|group| !busy || running(group));
                list(egui::Id::new(("helpers", &t.id))).show(ui, |ui| {
                    for (helper, child) in shown.concat() {
                        self.helper_row(ui, t.provider, helper, child);
                    }
                    if !before.is_empty() {
                        let title = format!("Previous agents · {}", before.concat().len());
                        egui::CollapsingHeader::new(RichText::new(title).size(12.0).color(p().muted)).id_salt(("previous", &t.id)).show(ui, |ui| {
                            for (helper, child) in before.concat() {
                                self.helper_row(ui, t.provider, helper, child);
                            }
                        });
                    }
                });
            }
        });
        if let Some((project, id)) = open {
            self.open_thread(project, id);
        }
    }

    fn worker_row(&mut self, ui: &mut Ui, t: &Thread) -> bool {
        let word = match t.status {
            Status::Running => "Working",
            Status::WaitingApproval => "Needs you",
            Status::Stopping => "Stopping",
            Status::Idle if t.last_turn_stopped => "Stopped",
            Status::Idle => "Done",
            Status::Failed => "Failed",
            Status::Cancelled => "Cancelled",
        };
        let color = match t.status {
            Status::Idle if t.last_turn_stopped => p().faint,
            Status::Idle => p().good,
            _ => status_color(t),
        };
        let model = model_label(&self.core.lock(), &t.model);
        let mut meta = egui::text::LayoutJob::default();
        let font = egui::FontId::proportional(12.0);
        meta.append(word, 0.0, egui::TextFormat::simple(font.clone(), color));
        meta.append(&format!(" · {model} · {} tokens", compact(total(&t.usage))), 0.0, egui::TextFormat::simple(font, p().muted));
        let selected = self.thread.as_ref() == Some(&t.id);
        let repo = {
            let st = self.core.lock();
            st.project(&t.project).filter(|p| p.parent.is_some()).cloned()
        };
        let size = egui::vec2(ui.available_width(), ENTRY);
        let clicked = ui.allocate_ui_with_layout(size, Layout::right_to_left(Align::Center), |ui| {
            if let Some(repo) = &repo {
                self.repo_tag(ui, repo);
            }
            entry(ui, (&face(t), t.provider, color), &t.title, meta, selected, 0.0).clicked()
        }).inner;
        let indented = |ui: &mut Ui, content: &mut dyn FnMut(&mut Ui)| {
            ui.horizontal(|ui| {
                ui.add_space(44.0);
                ui.vertical(|ui| content(ui));
            });
        };
        match t.status {
            Status::WaitingApproval => {
                if let Some((id, text, detail, edit)) = self.pending_approval(ui.ctx(), &t.id) {
                    indented(ui, &mut |ui| {
                        let text = edit.as_ref().map_or_else(|| text.clone(), |edit| format!("{}?", edit.title()));
                        ui.add(egui::Label::new(RichText::new(&text).size(12.5).color(p().text)).wrap());
                        let (reason, detail) = if edit.is_some() { (None, "") } else { split_reason(&detail) };
                        if let Some(edit) = &edit {
                            super::thread::edit_reason(ui, edit);
                            egui::ScrollArea::vertical().id_salt(("agents-edit", &id)).max_height(212.0).min_scrolled_height(0.0).show(ui, |ui| super::thread::edit_lines(ui, &id, edit));
                        }
                        if let Some(reason) = reason {
                            ui.add(egui::Label::new(RichText::new(reason).size(12.0).color(p().muted)).wrap());
                        }
                        // The person approves what will run, so the full command or paths show here too.
                        if !detail.is_empty() {
                            ui.add(egui::Label::new(RichText::new(detail).font(code_mono(12.0)).color(p().text)).wrap());
                        }
                        ui.horizontal(|ui| {
                            let deny = ui.button("Deny");
                            let allow = ui.add(primary_button("Allow"));
                            self.hot.entry("agents-allow").or_insert(allow.rect);
                            if allow.clicked() {
                                self.core.answer(&t.id, &id, true);
                            } else if deny.clicked() {
                                self.core.answer(&t.id, &id, false);
                            }
                        });
                    });
                    ui.add_space(8.0);
                }
            }
            Status::Running => {
                let line = self.cached_child_line(ui.ctx(), &t.id, t.rev).to_owned();
                if !line.is_empty() {
                    indented(ui, &mut |ui| drop(ui.add(egui::Label::new(RichText::new(&line).size(12.0).color(p().faint)).truncate())));
                }
            }
            _ => {}
        }
        clicked
    }

    fn helper_row(&self, ui: &mut Ui, provider: Provider, helper: &Helper, child: bool) {
        let color = match helper.status {
            HelperStatus::Running => p().running,
            HelperStatus::Done => p().good,
            HelperStatus::Failed => p().bad,
            HelperStatus::Stopped => p().faint,
        };
        let model = model_label(&self.core.lock(), &helper.model);
        let meta = RichText::new(helper_meta(helper, model)).size(12.0).color(p().muted);
        let response = entry(ui, (&Default::default(), provider, color), &helper.name, meta, false, if child { 16.0 } else { 0.0 });
        if !helper.report.is_empty() {
            response.on_hover_text(&helper.report);
        }
    }

    pub(super) fn pulls_content(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        self.poll_side(&ctx);
        let (mut links, loading) = self.family_links(&ctx, true);
        let branch = self.branch_pr();
        links.retain(|l| branch.as_ref().is_none_or(|pr| pr.url != *l));
        self.with_pull_browser(|browser, app| browser.show(ui, app, branch.as_ref(), &links, loading));
    }

    pub(super) fn links_of(&mut self, ctx: &egui::Context, t: &Thread) -> Vec<String> {
        if let Some((id, found)) = self.pulls.1.as_ref().and_then(|(id, _, job)| Some((id.clone(), details::take(job)?))) {
            self.pulls.0.insert(id, found);
            self.pulls.1 = None;
        }
        if self.pulls.0.get(&t.id).is_none_or(|links| links.rev != t.rev) && self.pulls.1.is_none() {
            let (core, id, rev) = (self.core.clone(), t.id.clone(), t.rev);
            self.pulls.1 = Some((t.id.clone(), t.rev, spawn_job(ctx, move || {
                let open = core.lock().thread(&id).filter(|t| t.loaded).map(|t| t.items.clone());
                thread_links(None, rev, &open.unwrap_or_else(|| core.store.read_items(&id)))
            })));
        }
        self.pulls.0.get(&t.id).map(|links| links.all.clone()).unwrap_or_default()
    }

    pub(super) fn family_links(&mut self, ctx: &egui::Context, load: bool) -> (Vec<String>, bool) {
        let mut links: Vec<String> = vec![];
        let mut loading = false;
        for t in &self.family() {
            let scanned = self.pulls.0.get(&t.id).map(|links| links.rev);
            if let Some(t) = self.core.lock().thread(&t.id).filter(|t| t.loaded && scanned != Some(t.rev)) {
                let before = self.pulls.0.remove(&t.id);
                self.pulls.0.insert(t.id.clone(), thread_links(before, t.rev, &t.items));
            }
            match self.pulls.0.get(&t.id) {
                Some(links_of) => {
                    let new: Vec<String> = links_of.all.iter().filter(|l| !links.contains(l)).cloned().collect();
                    links.extend(new);
                }
                None if load => {
                    loading = true;
                    self.load_transcript(ctx, &t.id);
                }
                None => {}
            }
        }
        (links, loading)
    }

    pub(super) fn thread_usage(&self, ui: &mut Ui) {
        let family: Vec<_> = self.family().into_iter().filter(|t| self.spend.only.is_none_or(|only| only == t.provider)).collect();
        let Some(thread) = family.iter().find(|t| self.thread.as_ref() == Some(&t.id)) else { return };
        let usage = &thread.usage;
        let turns = if usage.turns == 1 { "turn" } else { "turns" };
        ui.horizontal(|ui| {
            ui.label(tag("This thread"));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.label(tag(&format!("{} tokens · {} {turns}", compact(total(usage)), usage.turns)));
            });
        });
        let limit = thread.effective_context_window();
        if limit > 0 {
            let (bar, _) = super::thread::usage_row(ui, "Context", &format!("{} / {}", compact(thread.context_tokens), compact(limit)));
            usage_bar(ui, bar, thread.context_percent() as f64);
        }
        let breakdown_id = ui.id().with("usage-breakdown");
        let breakdown_open = ui.ctx().data(|d| d.get_temp::<bool>(breakdown_id)).unwrap_or(false);
        let breakdown_t = disclosure_openness(ui.ctx(), breakdown_id, breakdown_open);
        let breakdown_resp = row_of(ui, 28.0, "Breakdown by agent", false, 0.0, |ui| {
            let (caret_rect, _) = ui.allocate_exact_size(egui::vec2(14.0, 14.0), Sense::hover());
            disclosure_caret(ui, caret_rect, breakdown_t, p().faint, 12.0);
            ui.label(RichText::new("Breakdown by agent").font(medium(12.5)).color(p().muted));
        });
        let next_open = if breakdown_resp.clicked() { !breakdown_open } else { breakdown_open };
        if next_open != breakdown_open {
            ui.ctx().data_mut(|d| d.insert_temp(breakdown_id, next_open));
        }
        disclosure_body(ui, breakdown_id, next_open, |ui| {
            heading(ui, super::limits::plan_name(thread.provider));
            let fresh = usage.input.saturating_sub(usage.claude_cache_writes);
            for (name, value) in [("Input", fresh), ("Cache writes", usage.claude_cache_writes), ("Cache read", usage.cached), ("Output", usage.output)] {
                super::thread::usage_row(ui, name, &compact(value));
            }
            super::thread::usage_row(ui, "Turns", &usage.turns.to_string());
            let others: Vec<&Thread> = family.iter().filter(|t| t.id != thread.id).collect();
            if !others.is_empty() {
                heading(ui, "Other agents in this task");
                for t in &others {
                    let mut title: String = t.title.chars().take(24).collect();
                    if title.len() < t.title.len() {
                        title.push('…');
                    }
                    super::thread::usage_row(ui, &title, &compact(total(&t.usage)));
                }
            }
            let helpers: u64 = family.iter().flat_map(|t| &t.helpers).filter(|h| h.parent.is_none()).map(|h| h.tokens).fold(0, u64::saturating_add);
            if family.iter().any(|t| !t.helpers.is_empty()) {
                heading(ui, "Sub-agents");
                let value = if helpers > 0 { compact(helpers) } else { "not reported".into() };
                super::thread::usage_row(ui, "Tokens", &value);
            }
            if !others.is_empty() {
                heading(ui, "All threads, without sub-agents");
                super::thread::usage_row(ui, "Tokens", &compact(family.iter().map(|t| total(&t.usage)).fold(0, u64::saturating_add)));
            }
        });
    }

    pub(super) fn plan_use(&mut self, ui: &mut Ui, mut provider: Provider, available: Option<&[Provider]>) {
        ui.label(RichText::new("What used your plan").size(12.0).color(p().muted));
        ui.add_space(6.0);
        if let Some(available) = available
            && available.len() > 1
        {
            let options: Vec<_> = available.iter().map(|&p| (p, super::limits::plan_name(p))).collect();
            let switch = ui.scope(|ui| choice_of(ui, "Provider", &mut provider, &options, |&p| Some(provider_logo(p, 15.0).into())));
            self.hot.insert("usage-codex", switch.response.rect);
            if switch.inner {
                self.usage_provider = Some(provider);
            }
        }
        ui.add_space(8.0);
        let now = crate::core::unix_now();
        let (week, scheduled) = {
            let st = self.core.lock();
            let week = st.plan_use.week(provider).cloned().unwrap_or_default();
            let scheduled: HashSet<String> = st.schedules.iter().flat_map(|s| [s.target.clone(), s.last_thread_id.clone()]).flatten().collect();
            (week, scheduled)
        };
        let name = super::limits::plan_name(provider);
        if week.reading.is_none() {
            match self.core.plan_fetching(provider) {
                Some(false) => {
                    plan_loading(ui);
                }
                Some(true) => {
                    if error_state(ui, "Could not read this week’s use", &format!("The {name} usage report did not load."), Some("Try again")) {
                        self.core.load_usage(Provider::ALL.map(|p| p == provider));
                    }
                }
                None => {
                    empty_state(ui, icon::CHART_BAR, "No daily usage yet", &format!("No daily usage breakdown for {name} yet."), None);
                }
            }
            return;
        }
        let period = if provider == Provider::Copilot { "monthly" } else { "weekly" };
        let days = last_week(now);
        let selected = self.usage_day.filter(|d| days.contains(d)).unwrap_or(days[6]);
        let shares = |day: i64| week.days.iter().find(|d| d.day == day).map_or(&[][..], |d| &d.shares[..]);
        let total = |day: i64| shares(day).iter().map(|s| s.percent).sum::<f64>();
        let most = days.iter().map(|&d| total(d)).fold(1.0, f64::max);
        let (chart, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), PLAN_CHART_HEIGHT), Sense::hover());
        for (n, &day) in days.iter().enumerate() {
            let column = plan_column(chart, n);
            let label = if n == 6 { "Today" } else { &WEEKDAYS[crate::core::weekday(day)][..3] };
            let used = total(day);
            let hit = ui.interact(column, ui.id().with(("plan-day", n)), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
            let spoken = format!("{label}, {} of the {period} plan", percent(used));
            hit.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::SelectableLabel, true, day == selected, &spoken));
            if hit.clicked() {
                self.usage_day = Some(day);
            }
            if n == 6 {
                self.hot.insert("usage-today", column);
            } else if n == 5 {
                self.hot.insert("usage-yesterday", column);
            }
            let painter = ui.painter();
            if day == selected || hit.hovered() || hit.has_focus() {
                painter.rect_filled(column.shrink2(egui::vec2(2.0, 0.0)), 8, p().tint);
            }
            let ink = if day == selected { p().text } else { p().muted };
            let bar = plan_bar(column, (used / most) as f32);
            painter.rect_filled(bar, 3, if day == selected { p().agent } else { p().line });
            painter.text(egui::pos2(column.center().x, bar.top() - 4.0), egui::Align2::CENTER_BOTTOM, percent(used), mono(11.0), ink);
            painter.text(egui::pos2(column.center().x, column.bottom() - 6.0), egui::Align2::CENTER_BOTTOM, label, medium(11.0), ink);
        }
        ui.add_space(12.0);
        ui.horizontal(|ui| {
            let title = if selected == days[6] { "Today" } else { WEEKDAYS[crate::core::weekday(selected)] };
            ui.label(RichText::new(title).color(p().text));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.label(RichText::new(format!("{} of the {period} plan", percent(total(selected)))).size(12.0).color(p().muted));
            });
        });
        let rows = shares(selected);
        if rows.is_empty() {
            note(ui, &format!("Nothing used {name} that day."));
            return;
        }
        let whole = total(selected);
        for share in rows {
            let response = row(ui, &share.title, false, 0.0, |ui| {
                ui.style_mut().interaction.selectable_labels = false;
                if scheduled.contains(&share.thread) {
                    ui.label(ico(icon::CALENDAR_BLANK).color(p().muted));
                } else {
                    ui.add(provider_logo(provider, 14.0));
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let (bar, _) = ui.allocate_exact_size(PLAN_SHARE_SIZE, Sense::hover());
                    ui.painter().rect_filled(bar, 2, p().line);
                    let filled = bar.width() * (share.percent / whole) as f32;
                    ui.painter().rect_filled(bar.with_max_x(bar.left() + filled.max(2.0)), 2, p().muted);
                    let about = if share.percent < 0.5 { "" } else { "≈" };
                    ui.label(RichText::new(format!("{about}{}", percent(share.percent))).font(mono(11.0)).color(p().muted));
                    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                        ui.add(egui::Label::new(RichText::new(&share.title).color(p().text)).truncate());
                    });
                });
            });
            if response.clicked() {
                self.open_shared(&share.thread);
            }
        }
        note(ui, &format!("{name} only reports a total, so each thread’s share is an estimate."));
    }

    pub(super) fn open_shared(&mut self, thread: &str) {
        let project = self.core.lock().thread(thread).map(|t| t.project.clone());
        if let Some(project) = project {
            self.open_thread(project, thread.to_string());
        }
    }
}

const PLAN_CHART_HEIGHT: f32 = 120.0;
const PLAN_SHARE_SIZE: egui::Vec2 = egui::vec2(44.0, 4.0);

fn plan_column(chart: egui::Rect, n: usize) -> egui::Rect {
    let slot = chart.width() / 7.0;
    egui::Rect::from_min_size(chart.min + egui::vec2(slot * n as f32, 0.0), egui::vec2(slot, chart.height()))
}

fn plan_bar(column: egui::Rect, fraction: f32) -> egui::Rect {
    let floor = column.bottom() - 22.0;
    let height = (fraction * 72.0).max(2.0);
    egui::Rect::from_center_size(egui::pos2(column.center().x, floor - height / 2.0), egui::vec2(18.0, height))
}

fn plan_loading(ui: &mut Ui) {
    let skeleton = Skeleton::new(ui, ui.id().with("plan-use-loading"));
    let (chart, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), PLAN_CHART_HEIGHT), Sense::hover());
    for (n, fraction) in [0.38, 0.60, 0.34, 0.80, 0.26, 0.52, 0.68].into_iter().enumerate() {
        let column = plan_column(chart, n);
        let bar = plan_bar(column, fraction);
        let x = column.center().x;
        skeleton.paint(ui, bar, 3.0);
        for y in [bar.top() - 8.0, column.bottom() - 10.0] {
            skeleton.paint(ui, egui::Rect::from_center_size(egui::pos2(x, y), egui::vec2(24.0_f32.min(column.width()), 6.0)), 3.0);
        }
    }
    ui.add_space(12.0);
    ui.horizontal(|ui| {
        skeleton.label(ui, 42.0, egui::TextStyle::Body.resolve(ui.style()));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| skeleton.label(ui, 124.0, egui::FontId::proportional(12.0)));
    });
    for fraction in [0.64, 0.49, 0.58] {
        skeleton.row(ui, ROW_HEIGHT, 0.0, |ui| {
            skeleton.block(ui, 14.0, 14.0, 4.0);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                skeleton.block(ui, PLAN_SHARE_SIZE.x, PLAN_SHARE_SIZE.y, 2.0);
                skeleton.label(ui, 29.0, mono(11.0));
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    skeleton.label(ui, ui.available_width() * fraction, egui::TextStyle::Body.resolve(ui.style()));
                });
            });
        });
    }
}

const WEEKDAYS: [&str; 7] = ["Sunday", "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday"];

fn last_week(now: i64) -> [i64; 7] {
    let mut days = [crate::core::day_start(now); 7];
    for n in (0..6).rev() {
        days[n] = crate::core::day_start(days[n + 1] - 43_200);
    }
    days
}

fn percent(value: f64) -> String {
    if value > 0.0 && value < 0.5 { "<1%".into() } else { format!("{:.0}%", value.max(0.0) + 0.0) }
}

fn note(ui: &mut Ui, text: &str) {
    ui.add_space(4.0);
    ui.add(egui::Label::new(RichText::new(text).size(12.0).color(p().muted)).wrap());
    ui.add_space(4.0);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_waiting_worker_is_answered_from_the_agents_panel_with_its_command_in_view() {
        let dir = crate::core::tests::TestDir::new();
        let store = crate::store::Store::open(dir.0.clone());
        let lock = store.lock().unwrap();
        let core = crate::core::Core::new(store, || {});
        let project = core.open_project(&dir.0.to_string_lossy());
        let lead = core.new_thread(&project, Provider::Claude, "default", None);
        let worker = core.new_thread(&project, Provider::Claude, "default", None);
        core.edit(&worker, |t| {
            t.parent = Some(lead.clone());
            t.status = Status::WaitingApproval;
            let mut ask = Item::new(Kind::Approval { request: "r1".into(), answer: None }, "Run a command");
            ask.detail = "cargo fuzz run headers".into();
            t.items.push(ask);
        });
        let mut app = App::new(core, lock, Default::default());
        app.open_thread(project, lead);
        let ctx = egui::Context::default();
        crate::theme::install(&ctx);
        let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(344.0, 600.0))), ..Default::default() };
        let mut out = ctx.run_ui(input, |ui| app.agents_content(ui));
        out.textures_delta.clear();
        assert!(out.shapes.iter().any(|s| matches!(&s.shape, egui::Shape::Text(t) if t.galley.text() == "cargo fuzz run headers")));
        assert!(app.hot.contains_key("agents-allow") && app.hot.contains_key("agents-stop-all"));
    }

    #[test]
    fn finds_each_pull_request_once_newest_first() {
        let item = |kind, text: &str, detail: &str| {
            let mut item = Item::new(kind, text);
            item.detail = detail.into();
            item
        };
        let items = [
            item(Kind::Tool, "Bash git push", "git push\ngh pr create --fill\nhttps://github.com/o/r/pull/1"),
            item(Kind::Tool, "$ cat notes", "https://github.com/o/r/pull/9"),
            item(Kind::User, "see https://github.com/o/r/pull/8", ""),
            item(Kind::Notice, "https://github.com/o/r/pull/7", ""),
            item(Kind::Assistant, "Opened [#2](https://github.com/o/r/pull/2), not https://github.com/o/r/issues/3 or https://github.com/o/r/pull/new", ""),
            item(Kind::Assistant, "Merged https://github.com/o/r/pull/1.", ""),
        ];
        let expected: Vec<String> = [1, 2, 8].map(|n| format!("https://github.com/o/r/pull/{n}")).into();
        assert_eq!(thread_links(None, 1, &items).all, expected);
    }

    #[test]
    fn a_later_scan_finds_what_a_full_one_would() {
        let said = |n: u32, done: bool| Item { done, ..Item::new(Kind::Assistant, format!("https://github.com/o/r/pull/{n}")) };
        let mut items = vec![said(1, true), said(2, true), said(3, false), said(4, true)];
        let mut kept = thread_links(None, 1, &items);
        assert_eq!(kept.scanned, 2);
        let mut check = |items: &[Item]| {
            kept = thread_links(Some(std::mem::take(&mut kept)), 2, items);
            assert_eq!(kept.all, thread_links(None, 2, items).all);
            kept.scanned
        };
        items[2].text.push_str("7 and https://github.com/o/r/pull/1");
        assert_eq!(check(&items), 2);
        items[2].done = true;
        items.push(said(2, false));
        assert_eq!(check(&items), 4);
        items[0].text = "nothing here".into();
        assert_eq!(check(&items), 4);
        items.truncate(1);
        assert_eq!(check(&items), 1);
        items.clear();
        assert_eq!(check(&items), 0);
    }

    #[test]
    fn running_sub_agents_come_first_and_keep_their_children() {
        let helper = |id: &str, parent: Option<&str>, status| Helper { id: id.into(), parent: parent.map(Into::into), status, ..Default::default() };
        let helpers = [
            helper("old", None, HelperStatus::Running),
            helper("flow", None, HelperStatus::Done),
            helper("flow/1", Some("flow"), HelperStatus::Done),
            helper("new", None, HelperStatus::Done),
        ];
        let seen: Vec<_> = ordered(&helpers).into_iter().map(|(h, child)| (h.id.as_str(), child)).collect();
        assert_eq!(seen, [("old", false), ("new", false), ("flow", false), ("flow/1", true)]);
    }
}
