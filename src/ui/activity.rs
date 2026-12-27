use super::*;
use crate::state::{Helper, HelperStatus};

const ENTRY: f32 = 42.0;

#[derive(Default)]
pub(super) struct Pulls(HashMap<String, (u64, Vec<String>)>);

fn pr_links(text: &str) -> impl Iterator<Item = String> + '_ {
    text.split("https://github.com/").skip(1).filter_map(|rest| {
        let mut parts = rest.splitn(4, '/');
        let (owner, repo, kind, tail) = (parts.next()?, parts.next()?, parts.next()?, parts.next()?);
        let named = |s: &str| !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c));
        let number = &tail[..tail.find(|c: char| !c.is_ascii_digit()).unwrap_or(tail.len())];
        (kind == "pull" && named(owner) && named(repo) && !number.is_empty()).then(|| format!("https://github.com/{owner}/{repo}/pull/{number}"))
    })
}

fn thread_links(items: &[Item]) -> Vec<String> {
    let mut links: Vec<String> = vec![];
    for item in items {
        let said = crate::github::shown(&item.text);
        let text = match item.kind {
            Kind::Assistant | Kind::User => said.as_ref(),
            // The row shows only a command's first line; the detail holds all of it.
            Kind::Tool if item.text.contains("gh pr create") || item.detail.contains("gh pr create") => &item.detail,
            _ => continue,
        };
        for link in pr_links(text) {
            links.retain(|l| *l != link);
            links.push(link);
        }
    }
    links.reverse();
    links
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
    usage.input + usage.cached + usage.output
}

fn heading(ui: &mut Ui, text: &str) {
    ui.add_space(8.0);
    ui.add(egui::Label::new(RichText::new(text).font(medium(12.0)).color(p().muted)).truncate());
}

pub(super) fn empty(ui: &mut Ui, title: &str, body: &str) {
    ui.add_space((ui.available_height() * 0.25).max(24.0));
    ui.vertical_centered(|ui| {
        ui.label(RichText::new(title).font(medium(14.0)).color(p().text));
        ui.add_space(4.0);
        ui.add(egui::Label::new(RichText::new(body).color(p().muted)).wrap());
    });
}

fn entry(ui: &mut Ui, (face, provider, color): (&(String, String), Provider, Color32), title: &str, meta: &str, selected: bool, indent: f32) -> egui::Response {
    row_of(ui, ENTRY, title, selected, indent, |ui| {
        ui.style_mut().interaction.selectable_labels = false;
        agent_mark(ui, face, provider, Some(color));
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            ui.add_space(3.0);
            ui.add(egui::Label::new(RichText::new(title).color(p().text)).truncate());
            ui.add(egui::Label::new(RichText::new(meta).size(12.0).color(p().muted)).truncate());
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
            if family.len() > 1 {
                heading(ui, "Threads");
                list(egui::Id::new("agent-threads")).show(ui, |ui| {
                    for t in &family {
                        let model = model_label(&self.core.lock(), &t.model);
                        let meta = format!("{model} · {} tokens", compact(total(&t.usage)));
                        if entry(ui, (&face(t), t.provider, status_color(t)), &t.title, &meta, self.thread.as_ref() == Some(&t.id), 0.0).clicked() {
                            open = Some((t.project.clone(), t.id.clone()));
                        }
                    }
                });
            }
            for t in family.iter().filter(|t| !t.helpers.is_empty()) {
                if family.len() > 1 {
                    heading(ui, &format!("Sub-agents of {}", t.title));
                } else {
                    heading(ui, "Sub-agents");
                }
                list(egui::Id::new(("helpers", &t.id))).show(ui, |ui| {
                    for (helper, child) in ordered(&t.helpers) {
                        let color = match helper.status {
                            HelperStatus::Running => p().agent,
                            HelperStatus::Done => p().good,
                            HelperStatus::Failed => p().bad,
                            HelperStatus::Stopped => p().faint,
                        };
                        let model = model_label(&self.core.lock(), &helper.model);
                        let response = entry(ui, (&Default::default(), t.provider, color), &helper.name, &helper_meta(helper, model), false, if child { 16.0 } else { 0.0 });
                        if !helper.report.is_empty() {
                            response.on_hover_text(&helper.report);
                        }
                    }
                });
            }
        });
        if let Some((project, id)) = open {
            self.open_thread(project, id);
        }
    }

    pub(super) fn pulls_content(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        self.poll_side(&ctx);
        let family = self.family();
        let mut links: Vec<String> = vec![];
        let mut loading = false;
        for t in &family {
            let scanned = self.pulls.0.get(&t.id).map(|found| found.0);
            if let Some(t) = self.core.lock().thread(&t.id).filter(|t| t.loaded && scanned != Some(t.rev)) {
                self.pulls.0.insert(t.id.clone(), (t.rev, thread_links(&t.items)));
            }
            match self.pulls.0.get(&t.id) {
                Some((_, found)) => {
                    let new: Vec<String> = found.iter().filter(|l| !links.contains(l)).cloned().collect();
                    links.extend(new);
                }
                None => {
                    loading = true;
                    self.load_transcript(&ctx, &t.id);
                }
            }
        }
        let branch = self.branch_pr();
        links.retain(|l| branch.as_ref().is_none_or(|pr| pr.url != *l));
        if self.pulls_loading() && branch.is_none() {
            heading(ui, "This branch");
            ui.label(RichText::new("Reading checks…").color(p().muted));
            for width in [0.7, 0.5, 0.6] {
                let (rect, _) = ui.allocate_exact_size(egui::vec2(ui.available_width() * width, 14.0), Sense::hover());
                ui.painter().rect_filled(rect, 5, p().tint);
            }
            return;
        }
        if branch.is_none() && links.is_empty() && !loading {
            return empty(ui, "No pull requests yet", "Ones opened or mentioned in this thread show here.");
        }
        egui::ScrollArea::vertical().id_salt("pulls-panel").auto_shrink([false, true]).show(ui, |ui| {
            if let Some(pr) = &branch {
                heading(ui, "This branch");
                self.pr_rows(ui, pr, true);
            }
            if !links.is_empty() {
                heading(ui, "In this thread");
            }
            for link in &links {
                let short = link.trim_start_matches("https://github.com/").replace("/pull/", " #");
                let response = row(ui, &short, false, 0.0, |ui| {
                    ui.style_mut().interaction.selectable_labels = false;
                    ui.label(ico(icon::GITHUB_LOGO).color(p().link));
                    ui.add(egui::Label::new(RichText::new(&short).color(p().text)).truncate());
                });
                if response.on_hover_text(link).clicked() {
                    ui.ctx().open_url(egui::OpenUrl::new_tab(link));
                }
            }
        });
    }

    pub(super) fn usage_content(&mut self, ui: &mut Ui) {
        let family = self.family();
        let thread = family.iter().find(|t| self.thread.as_ref() == Some(&t.id)).cloned();
        egui::ScrollArea::vertical().id_salt("usage-panel").auto_shrink([false, true]).show(ui, |ui| {
            self.plan_use(ui, thread.as_ref().map(|t| t.provider));
            let Some(thread) = thread else { return };
            ui.add_space(12.0);
            heading(ui, "This agent");
            self.provider_rows(ui, &thread);
            heading(ui, "Tokens");
            let usage = &thread.usage;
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
            let helpers: u64 = family.iter().flat_map(|t| &t.helpers).filter(|h| h.parent.is_none()).map(|h| h.tokens).sum();
            if family.iter().any(|t| !t.helpers.is_empty()) {
                heading(ui, "Sub-agents");
                let value = if helpers > 0 { compact(helpers) } else { "not reported".into() };
                super::thread::usage_row(ui, "Tokens", &value);
            }
            if !others.is_empty() {
                heading(ui, "All threads, without sub-agents");
                super::thread::usage_row(ui, "Tokens", &compact(family.iter().map(|t| total(&t.usage)).sum()));
            }
        });
    }

    fn plan_use(&mut self, ui: &mut Ui, current: Option<Provider>) {
        let provider = self.usage_provider.or(current).filter(|p| *p != Provider::Agy).unwrap_or(Provider::Claude);
        let mut picked = provider;
        ui.horizontal(|ui| {
            ui.label(RichText::new("What used your plan").size(12.0).color(p().muted));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let options = [(Provider::Claude, "Claude"), (Provider::Codex, "Codex")];
                let switch = ui.scope(|ui| segmented(ui, &mut picked, &options, Some("Whose weekly plan to show")));
                self.hot.insert("usage-codex", switch.response.rect.with_min_x(switch.response.rect.center().x));
                if switch.inner {
                    self.usage_provider = Some(picked);
                }
            });
        });
        ui.add_space(8.0);
        let now = crate::core::unix_now();
        let (week, scheduled) = {
            let st = self.core.lock();
            let week = st.plan_use.week(provider).cloned().unwrap_or_default();
            let scheduled: HashSet<String> = st.schedules.iter().flat_map(|s| [s.target.clone(), s.last_thread_id.clone()]).flatten().collect();
            (week, scheduled)
        };
        let name = provider.short_label();
        if week.reading.is_none() {
            match self.core.plan_fetching(provider) {
                Some(false) => note(ui, "Adding up this week…"),
                Some(true) => {
                    note(ui, "Could not read this week’s use.");
                    if ui.button("Try again").clicked() {
                        self.core.load_usage();
                    }
                }
                None => note(ui, &format!("{name} has not shared its plan use yet. This fills in after its next reply.")),
            }
            return;
        }
        let days = last_week(now);
        let selected = self.usage_day.filter(|d| days.contains(d)).unwrap_or(days[6]);
        let shares = |day: i64| week.days.iter().find(|d| d.day == day).map_or(&[][..], |d| &d.shares[..]);
        let total = |day: i64| shares(day).iter().map(|s| s.percent).sum::<f64>();
        let most = days.iter().map(|&d| total(d)).fold(1.0, f64::max);
        let (chart, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 120.0), Sense::hover());
        let slot = chart.width() / 7.0;
        for (n, &day) in days.iter().enumerate() {
            let column = egui::Rect::from_min_size(chart.min + egui::vec2(slot * n as f32, 0.0), egui::vec2(slot, chart.height()));
            let label = if n == 6 { "Today" } else { &WEEKDAYS[crate::core::weekday(day)][..3] };
            let used = total(day);
            let hit = ui.interact(column, ui.id().with(("plan-day", n)), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
            let spoken = format!("{label}, {} of the weekly plan", percent(used));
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
            let floor = column.bottom() - 22.0;
            let height = (used / most) as f32 * 72.0;
            let bar = egui::Rect::from_min_max(egui::pos2(column.center().x - 9.0, floor - height.max(2.0)), egui::pos2(column.center().x + 9.0, floor));
            painter.rect_filled(bar, 3, if day == selected { p().agent } else { p().line });
            painter.text(egui::pos2(column.center().x, bar.top() - 4.0), egui::Align2::CENTER_BOTTOM, percent(used), mono(11.0), ink);
            painter.text(egui::pos2(column.center().x, column.bottom() - 6.0), egui::Align2::CENTER_BOTTOM, label, medium(11.0), ink);
        }
        ui.add_space(12.0);
        ui.horizontal(|ui| {
            let title = if selected == days[6] { "Today" } else { WEEKDAYS[crate::core::weekday(selected)] };
            ui.label(RichText::new(title).color(p().text));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.label(RichText::new(format!("{} of the weekly plan", percent(total(selected)))).size(12.0).color(p().muted));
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
                    let (bar, _) = ui.allocate_exact_size(egui::vec2(44.0, 4.0), Sense::hover());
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

    fn open_shared(&mut self, thread: &str) {
        let project = self.core.lock().thread(thread).map(|t| t.project.clone());
        if let Some(project) = project {
            self.open_thread(project, thread.to_string());
        }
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
        assert_eq!(thread_links(&items), expected);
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
