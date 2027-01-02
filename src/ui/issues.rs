use super::*;
use crate::github::{self, Entry, Glance, Listing, Picked};
use crate::trackers::{self, Source, Ticket, Tracker};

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

const PAUSE: Duration = Duration::from_millis(350);

#[derive(Clone, Copy, PartialEq)]
enum Group {
    Issues,
    Pulls,
    Tracker(Source),
}

impl Group {
    fn name(self) -> &'static str {
        match self {
            Self::Issues => "Issues",
            Self::Pulls => "Pull requests",
            Self::Tracker(source) => source.name(),
        }
    }
}

#[derive(Clone)]
enum Row {
    Hub(Entry),
    Ticket(Ticket),
}

impl Row {
    fn title(&self) -> &str {
        match self {
            Self::Hub(entry) => &entry.title,
            Self::Ticket(ticket) => &ticket.title,
        }
    }

    fn url(&self) -> &str {
        match self {
            Self::Hub(entry) => &entry.url,
            Self::Ticket(ticket) => &ticket.url,
        }
    }

    fn label(&self) -> String {
        match self {
            Self::Hub(entry) => format!("#{}", entry.number),
            Self::Ticket(ticket) => ticket.key.clone(),
        }
    }

    fn pull(&self) -> bool {
        matches!(self, Self::Hub(entry) if entry.pull)
    }

    fn group(&self) -> Group {
        match self {
            Self::Hub(entry) if entry.pull => Group::Pulls,
            Self::Hub(_) => Group::Issues,
            Self::Ticket(ticket) => Group::Tracker(ticket.source),
        }
    }
}

type Tickets = Result<Vec<Ticket>, String>;

struct Desk {
    tracker: Tracker,
    job: Option<Job<Tickets>>,
    mine: Option<Tickets>,
    looking: Option<(String, Job<Tickets>)>,
    found: Option<(String, Tickets)>,
}

impl Desk {
    fn new(ctx: &egui::Context, tracker: Tracker) -> Self {
        let asked = tracker.clone();
        let job = Some(spawn_job(ctx, move || trackers::mine(&asked)));
        Self { tracker, job, mine: None, looking: None, found: None }
    }

    fn group(&self) -> Group {
        Group::Tracker(self.tracker.source)
    }

    fn searches(needle: &str) -> bool {
        needle.chars().count() > 1
    }

    fn work(&mut self, ctx: &egui::Context, needle: &str, typed: Instant) {
        if let Some(mine) = self.job.as_ref().and_then(take) {
            (self.mine, self.job) = (Some(mine), None);
        }
        if let Some((text, job)) = &self.looking
            && let Some(found) = take(job)
        {
            self.found = Some((text.clone(), found));
            self.looking = None;
        }
        if self.looking.is_some() || !self.waiting(needle) || self.mine.is_none() {
            return;
        }
        let rest = PAUSE.saturating_sub(typed.elapsed());
        if !rest.is_zero() {
            ctx.request_repaint_after(rest);
            return;
        }
        let (tracker, text) = (self.tracker.clone(), needle.to_string());
        self.looking = Some((needle.into(), spawn_job(ctx, move || trackers::search(&tracker, &text))));
    }

    fn waiting(&self, needle: &str) -> bool {
        match &self.mine {
            None => true,
            Some(Err(_)) => false,
            Some(Ok(_)) => Self::searches(needle) && self.found.as_ref().is_none_or(|(text, _)| text != needle),
        }
    }

    fn trouble(&self, needle: &str) -> Option<String> {
        let found = self.found.as_ref().filter(|(text, _)| text == needle).and_then(|(_, found)| found.as_ref().err());
        self.mine.as_ref().and_then(|mine| mine.as_ref().err()).or(found).cloned()
    }

    fn rows(&self, needle: &str) -> Vec<Ticket> {
        let mine = self.mine.iter().flatten().flatten();
        let mut rows: Vec<Ticket> = mine.filter(|t| t.title.to_lowercase().contains(needle) || t.key.to_lowercase().contains(needle)).cloned().collect();
        for ticket in self.found.iter().filter(|(text, _)| text == needle).flat_map(|(_, found)| found.iter().flatten()) {
            if !rows.iter().any(|t| t.key == ticket.key) {
                rows.push(ticket.clone());
            }
        }
        rows
    }
}

fn read_row<T: Send + 'static>(ctx: &egui::Context, dir: &str, row: &Row, trackers: &[Tracker], hub: fn(&str, &Entry) -> Result<T, String>, desk: fn(&Tracker, &Ticket) -> Result<T, String>) -> Job<Result<T, String>> {
    match row.clone() {
        Row::Hub(entry) => {
            let dir = dir.to_string();
            spawn_job(ctx, move || hub(&dir, &entry))
        }
        Row::Ticket(ticket) => {
            let tracker = trackers.iter().find(|t| t.source == ticket.source).cloned();
            spawn_job(ctx, move || desk(&tracker.ok_or_else(|| ticket.source.needs_key())?, &ticket))
        }
    }
}

fn needs_key(why: &str) -> bool {
    Source::ALL.iter().any(|source| source.needs_key() == why)
}

pub(super) struct Issues {
    project: String,
    dir: String,
    query: String,
    sel: usize,
    job: Option<Job<Result<Listing, String>>>,
    list: Option<Result<Listing, String>>,
    desks: Vec<Desk>,
    typed: Instant,
    picking: Option<(Row, Job<Result<Picked, String>>)>,
    /// The pick GitHub did not give, and why.
    failed: Option<(Row, String)>,
    only: Option<Group>,
    glances: std::collections::HashMap<String, Result<Glance, String>>,
    glancing: Option<(String, Job<Result<Glance, String>>)>,
    both: bool,
    ask: Option<Ask>,
}

#[cfg(test)]
impl Issues {
    pub(super) fn starts(&self, number: u64) -> bool {
        self.picking.as_ref().is_some_and(|(row, _)| row.label() == format!("#{number}")) && self.ask.is_some()
    }

    pub(super) fn answer(&mut self, ctx: &egui::Context, picked: Picked) {
        let (entry, _) = self.picking.take().expect("a pick is being read");
        self.picking = Some((entry, spawn_job(ctx, move || Ok(picked))));
    }
}

pub(super) struct Ask {
    pub(super) pull: crate::git::Pr,
    pub(super) work: Work,
}

type Started = Box<dyn FnOnce(String) + Send>;

pub(super) enum Work {
    Resolve,
    Fix(Option<(String, Started)>),
}

pub(super) struct Link {
    entry: Row,
    dir: String,
    raw: String,
    at: usize,
    after: String,
    read: Option<Job<Result<(Picked, bool), String>>>,
    got: Option<Picked>,
    own: bool,
    waiting: Option<(String, bool)>,
    failed: bool,
}

impl Link {
    pub(super) fn put_back(&self, draft: &str) -> String {
        let at = self.place(draft);
        let split = draft.char_indices().nth(at).map_or(draft.len(), |(i, _)| i);
        format!("{}{}{}", &draft[..split], self.spaced(draft, at), &draft[split..])
    }

    fn place(&self, draft: &str) -> usize {
        let count = draft.chars().count();
        if draft == self.after { self.at.min(count) } else { count }
    }

    fn spaced(&self, draft: &str, at: usize) -> String {
        let gap = |c: Option<char>| if c.is_none_or(char::is_whitespace) { "" } else { " " };
        format!("{}{}{}", gap(draft.chars().take(at).last()), self.raw, gap(draft.chars().nth(at)))
    }
}

fn read_link(ctx: &egui::Context, dir: &str, row: &Row, trackers: &[Tracker]) -> Job<Result<(Picked, bool), String>> {
    if cfg!(test) {
        return Job::default();
    }
    read_row(ctx, dir, row, trackers, read_hub_link, |tracker, ticket| Ok((trackers::pick(tracker, ticket)?, false)))
}

fn read_hub_link(dir: &str, entry: &Entry) -> Result<(Picked, bool), String> {
    let home = crate::git::repo_url(dir);
    if !trusted_host(&entry.url, || home.clone()) {
        return Err("That link is on another GitHub server than this project, so Leo cannot read it.".into());
    }
    Ok((github::pick(dir, entry)?, home.is_some_and(|home| github::same_repo(&home, &entry.url))))
}

fn trusted_host(url: &str, home: impl FnOnce() -> Option<String>) -> bool {
    let Some((host, ..)) = github::repo_of(url) else { return false };
    host.eq_ignore_ascii_case("github.com") || home().is_some_and(|home| github::repo_of(&home).is_some_and(|(own, ..)| own.eq_ignore_ascii_case(host)))
}

fn link_at(draft: &str, cursor: usize, pasted: Option<&str>, trackers: &[Tracker]) -> Option<(usize, String, Row)> {
    let end = draft.char_indices().nth(cursor).map_or(draft.len(), |(i, _)| i);
    let (before, after) = draft.split_at(end);
    let words = before.trim_end();
    let raw = words.rsplit(char::is_whitespace).next()?;
    let whole = match pasted {
        Some(text) => text.trim() == raw && after.chars().next().is_none_or(char::is_whitespace),
        None => words.len() < before.len(),
    };
    let lead = &words[..words.len() - raw.len()];
    let in_code = lead.matches("```").count() % 2 == 1 || lead.rsplit('\n').next()?.matches('`').count() % 2 == 1;
    if !whole || in_code || draft.trim_start().starts_with('/') {
        return None;
    }
    let url = raw.replacen("http://", "https://", 1);
    let row = match trackers::pasted(&url, trackers) {
        Some(ticket) => Row::Ticket(ticket.ok()?),
        None => Row::Hub(github::pasted(&url, &url)?.ok().filter(|entry| github::on_github(&entry.url))?),
    };
    Some((lead.chars().count(), raw.to_string(), row))
}

fn link_requests(pull: bool) -> [(&'static str, &'static str, &'static str); 3] {
    if pull {
        [
            (icon::SPARKLE, "Explain", "Explain what this pull request changes and why. Don't change any files."),
            (icon::EYE, "Review", "Review this pull request and list what should change before it merges. Don't change any files."),
            (icon::LIGHTNING, "Fix", "Fix what keeps this pull request from merging."),
        ]
    } else {
        [
            (icon::SPARKLE, "Explain", "Explain this issue and what likely causes it. Don't change any files."),
            (icon::LIST_CHECKS, "Plan", "Plan how to solve this issue. Don't change any files yet."),
            (icon::LIGHTNING, "Fix", starter(false)),
        ]
    }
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

fn glance_meta(label: &str, glance: &Glance, now: i64) -> String {
    let age = glance.created.map_or_else(String::new, |at| history::age(now, at).to_lowercase());
    let opened = if age.is_empty() { age } else { format!(" · opened {age}") };
    let comments = match glance.comments {
        0 => String::new(),
        1 => " · 1 comment".into(),
        n => format!(" · {n} comments"),
    };
    format!("{label}{opened}{comments}")
}

impl App {
    /// The pick a new thread in this project starts from.
    pub(super) fn picked(&self) -> Option<&Picked> {
        self.picked.get(self.project.as_ref().filter(|_| self.thread.is_none())?)
    }

    pub(super) fn issues_button(&mut self, ui: &mut Ui) {
        let tip = if self.core.lock().settings.trackers.is_empty() { "Start from an issue or pull request" } else { "Start from an issue, ticket or pull request" };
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
        let trackers = self.core.lock().settings.trackers.clone();
        let desks = Source::ALL.iter().filter_map(|source| trackers.iter().find(|t| t.source == *source)).map(|t| Desk::new(ctx, t.clone())).collect();
        self.issues = Some(Issues {
            project,
            dir,
            query: String::new(),
            sel: 0,
            job,
            list: None,
            desks,
            typed: Instant::now(),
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
            issues.picking = Some((Row::Hub(entry), spawn_job(ctx, move || github::pick(&dir, &picked))));
        }
    }

    pub(super) fn start_asking(&mut self, ctx: &egui::Context, entry: Entry, ask: Ask) {
        let Some(project) = self.git_project_id() else { return };
        let Some(dir) = self.core.lock().project(&project).map(|p| p.path.clone()) else { return };
        let provider = self.choice_for(&project).0;
        if !self.core.lock().settings.prefs(provider).enabled {
            self.toast_as(Tone::Warn, "Enable the provider in Settings before sending.");
            return;
        }
        self.open_issues(ctx, project, dir.clone());
        if let Some(issues) = &mut self.issues {
            let picked = entry.clone();
            issues.picking = Some((Row::Hub(entry), spawn_job(ctx, move || github::pick(&dir, &picked))));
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
        self.core.use_last_options(&id);
        self.core.edit(&id, |t| {
            t.effort = Some(effort).filter(|e| !e.is_empty());
            (t.title, t.worktree_pending, t.harness.from) = (picked.title, !here, Some(picked.from));
        });
        self.toast_as(Tone::Good, "Asked an agent on this branch");
        let dir = self.core.lock().project(project).map(|p| p.path.clone()).unwrap_or_default();
        match (ask.work, here) {
            (Work::Resolve, _) => {
                self.core.resolve_conflicts(&id, &ask.pull);
                self.open_thread(project.into(), id);
            }
            (Work::Fix(None), true) => self.core.fix_pull(&id, &dir, &ask.pull, true),
            (Work::Fix(None), false) => self.core.fix_pull_in_new_copy(&id, &dir, &ask.pull),
            (Work::Fix(Some((request, started))), true) => {
                let thread = id.clone();
                self.core.fix_pull_finding(&id, &dir, &ask.pull, &request, move || started(thread));
            }
            (Work::Fix(Some((request, started))), false) => {
                self.core.fix_in_new_copy(&id, &ask.pull, &request);
                started(id);
            }
        }
    }

    /// The pick above the message, with a way to drop it.
    pub(super) fn picked_row(&mut self, ui: &mut Ui) {
        let Some((pull, block)) = self.picked().map(|p| (p.from.pull.is_some(), p.block.clone())) else { return };
        let (kind, title) = github::parts(&block).into_iter().find_map(|p| if let github::Part::Data { kind, title, .. } = p { Some((kind, title.to_string())) } else { None }).unwrap_or_default();
        let glyph = if pull { icon::GIT_PULL_REQUEST } else { icon::GITHUB_LOGO };
        let remove = format!("Remove {title}");
        let (_, drop) = match Source::of_kind(kind) {
            Some(source) => super::composer::chip(ui, |ui| _ = ui.add(tracker_logo(source, 14.0)), &title, p().link, &remove),
            None => super::composer::attachment_chip(ui, glyph, &title, p().link, &remove),
        };
        if drop && let Some(project) = &self.project {
            self.picked.remove(project);
            if self.draft == starter(pull) {
                self.draft.clear();
            }
        }
    }

    pub(super) fn take_link(&mut self, ui: &Ui, t: Option<&Thread>, edit_id: egui::Id) {
        let Some(t) = t.filter(|t| !t.walled && !t.fixing() && !self.links.contains_key(&t.id) && self.draft_owner.as_ref() == Some(&t.id)) else { return };
        let Some((dir, mut trackers)) = (|| {
            let st = self.core.lock();
            Some((st.project(&t.project)?.path.clone(), st.settings.trackers.clone()))
        })() else { return };
        if t.captain.is_some() || t.harness.from.as_ref().is_some_and(|from| from.fork) {
            trackers.clear();
        }
        let pasted = ui.input(|i| i.events.iter().find_map(|e| if let egui::Event::Paste(text) = e { Some(text.clone()) } else { None }));
        let end = self.cursor(ui.ctx(), edit_id);
        let Some((at, raw, entry)) = link_at(&self.draft, end, pasted.as_deref(), &trackers) else { return };
        if pasted.is_none() && ui.data(|d| d.get_temp::<String>(edit_id.with("plain-link"))).as_ref() == Some(&raw) {
            return;
        }
        self.splice(ui.ctx(), edit_id, at, end, "");
        let read = Some(read_link(ui.ctx(), &dir, &entry, &trackers));
        self.links.insert(t.id.clone(), Link { entry, dir, raw, at, after: self.draft.clone(), read, got: None, own: false, waiting: None, failed: false });
    }

    fn drop_link(&mut self, ctx: &egui::Context, id: &str, edit_id: egui::Id) {
        let Some(link) = self.links.remove(id) else { return };
        let at = link.place(&self.draft);
        let text = link.spaced(&self.draft, at);
        ctx.data_mut(|d| d.insert_temp(edit_id.with("plain-link"), link.raw));
        self.splice(ctx, edit_id, at, at, &text);
    }

    pub(super) fn link_row(&mut self, ui: &mut Ui, t: Option<&Thread>, edit_id: egui::Id) -> bool {
        let Some((id, link)) = t.and_then(|t| Some((t.id.as_str(), self.links.get(&t.id)?))) else { return false };
        let undo = self.draft == link.after && ui.memory(|m| m.has_focus(edit_id))
            && ui.input_mut(|i| !i.modifiers.shift && i.consume_key(egui::Modifiers::COMMAND, Key::Z));
        let (pull, waiting) = (link.entry.pull(), link.waiting.is_some());
        let title = link.got.as_ref().map_or_else(|| link.entry.title().split('#').next().unwrap_or_default(), |got| got.title.as_str());
        let ink = if link.got.as_ref().is_some_and(|got| got.block.contains("\nState: OPEN\n")) { p().good } else { p().muted };
        let (mut dropped, mut ask, mut fix) = (undo || link.failed, None, false);
        let fixable = !pull || link.own || self.repo_of(link.entry.url()).is_some();
        Frame::new().fill(p().tint).corner_radius(10).inner_margin(Margin { left: 12, right: 6, top: 0, bottom: 0 }).show(ui, |ui| {
            let size = egui::vec2(ui.available_width(), 40.0);
            ui.allocate_ui_with_layout(size, Layout::right_to_left(Align::Center), |ui| {
                ui.set_min_size(size);
                dropped |= icon_button(ui, icon::X, "Remove link", false, true).on_hover_text("Remove link").clicked();
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    if waiting {
                        blot(ui, 17.0, p().running);
                    } else if let Group::Tracker(source) = link.entry.group() {
                        ui.add(tracker_logo(source, 17.0));
                    } else {
                        ui.label(ico(if pull { icon::GIT_PULL_REQUEST } else { icon::RADIO_BUTTON }).size(17.0).color(ink));
                    }
                    let number = ui.painter().layout_no_wrap(link.entry.label(), egui::FontId::proportional(13.0), p().faint);
                    let room = (ui.available_width() - number.size().x - 8.0).max(0.0);
                    ui.scope(|ui| {
                        ui.set_max_width(room);
                        ui.add(egui::Label::new(RichText::new(title).color(p().text)).truncate()).on_hover_text(link.entry.url());
                    });
                    ui.label(number);
                });
            });
        });
        ui.add_space(4.0);
        ui.add_enabled_ui(!waiting, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = egui::vec2(7.0, 7.0);
                for (glyph, name, request) in link_requests(pull) {
                    let fixes = pull && glyph == icon::LIGHTNING;
                    if (!fixes || fixable) && icon_pill_button(ui, glyph, name, name).clicked() {
                        fix = fixes;
                        ask = (!fixes).then_some(request);
                    }
                }
            });
        });
        ui.add_space(6.0);
        if dropped {
            self.drop_link(ui.ctx(), id, edit_id);
            return false;
        }
        if fix {
            let url = link.entry.url().to_string();
            self.links.remove(id);
            self.act_on_pull(url, super::pr_helper::PullAct::Fix);
            return false;
        }
        if let Some(request) = ask {
            let request = if matches!(link.entry, Row::Ticket(_)) { request.replace("this issue", "this ticket") } else { request.to_string() };
            let typed = composer::expand_pastes(self.draft.trim(), &self.pastes);
            let text = if typed.is_empty() { request } else { format!("{request}\n\n{typed}") };
            self.ask_link(id, text, false);
        }
        true
    }

    pub(super) fn send_link(&mut self, steer: bool) -> bool {
        let Some(id) = self.thread.clone().filter(|id| self.links.contains_key(id)) else { return false };
        if composer::is_leo_command(&self.draft) {
            return false;
        }
        let text = composer::expand_pastes(self.draft.trim(), &self.pastes);
        if !text.is_empty() || composer::has_images(Some(&id)) {
            self.ask_link(&id, text, steer);
        }
        true
    }

    fn ask_link(&mut self, id: &str, text: String, steer: bool) {
        if composer::PASTING.load(std::sync::atomic::Ordering::SeqCst) > 0 || self.transcript_unloaded(id) || !self.provider_enabled() {
            return;
        }
        if let Some(link) = self.links.get_mut(id) {
            link.waiting = Some((text, steer));
        }
    }

    pub(super) fn poll_links(&mut self, ctx: &egui::Context) {
        let (mut ready, mut errors) = (vec![], vec![]);
        if self.links.is_empty() {
            return;
        }
        let trackers = self.core.lock().settings.trackers.clone();
        for (id, link) in &mut self.links {
            if let Some(result) = link.read.as_ref().and_then(take) {
                link.read = None;
                match result {
                    Ok((picked, own)) => (link.got, link.own) = (Some(picked), own),
                    Err(why) if link.waiting.take().is_some() => {
                        link.failed = true;
                        errors.push(why);
                    }
                    Err(_) => {}
                }
            }
            if link.waiting.is_some() && link.got.is_some() {
                ready.push(id.clone());
            } else if link.waiting.is_some() && link.read.is_none() {
                link.read = Some(read_link(ctx, &link.dir, &link.entry, &trackers));
            }
        }
        for why in errors {
            self.toast_as(Tone::Bad, format!("{}. The plain link is back in your message.", why.trim_end_matches('.')));
        }
        for id in ready {
            self.deliver_link(&id);
        }
    }

    fn deliver_link(&mut self, id: &str) {
        let Some(link) = self.links.get_mut(id) else { return };
        let (Some(picked), Some((text, steer))) = (&link.got, link.waiting.take()) else { return };
        let message = if text.starts_with('/') { format!("{text}\n\n{}", link.entry.url()) } else { format!("{}\n\n{text}", picked.block) };
        let fixing = match self.core.lock().thread(id) {
            Some(t) => t.fixing(),
            None => {
                self.links.remove(id);
                return;
            }
        };
        let images = composer::take_images(Some(id));
        if steer && !fixing && images.is_empty() {
            self.core.unsnooze(id);
            if let Err(why) = self.core.steer(id, &message) {
                self.toast_as(Tone::Bad, why);
                return;
            }
        } else {
            self.core.send_with(id, &message, images);
        }
        self.record_rule_offer(id, &text);
        self.links.remove(id);
        let owner = Some(id.to_string());
        if self.draft_owner == owner {
            if text.ends_with(&composer::expand_pastes(self.draft.trim(), &self.pastes)) {
                self.clear_draft();
            }
            self.focus_composer = true;
        } else if self.drafts.get(&owner).is_some_and(|(draft, pastes)| text.ends_with(&composer::expand_pastes(draft.trim(), pastes))) {
            self.drafts.remove(&owner);
            self.desk.forget(id);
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
            self.caret_at_end = true;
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
                        if ask.pull.url == entry.url() {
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
        let needle = issues.query.trim().to_lowercase();
        let listing = issues.list.as_ref().and_then(|l| l.as_ref().ok()).cloned().unwrap_or_default();
        let trackers: Vec<Tracker> = issues.desks.iter().map(|desk| desk.tracker.clone()).collect();
        let (mut rows, mut refused, mut linked) = (vec![], None, true);
        match trackers::pasted(&issues.query, &trackers) {
            Some(Ok(link)) => {
                let mine = issues.desks.iter().flat_map(|desk| desk.rows("")).find(|t| t.key == link.key && t.url.starts_with(&link.url));
                rows.push(Row::Ticket(mine.unwrap_or(link)));
            }
            Some(Err(why)) => refused = Some(why),
            None => match github::pasted(&issues.query, &listing.url) {
                Some(Ok(link)) => rows.push(Row::Hub(listing.entries.iter().find(|e| e.url == link.url).cloned().unwrap_or(link))),
                Some(Err(why)) => refused = Some(why),
                None => linked = false,
            },
        }
        let hub = !matches!(issues.only, Some(Group::Tracker(_)));
        let (mut waiting, mut troubles) = (hub && issues.list.is_none(), vec![]);
        if !linked {
            if hub {
                rows.extend(listing.entries.iter().filter(|e| matches(e, &needle)).cloned().map(Row::Hub).filter(|row| issues.only.is_none_or(|only| only == row.group())));
                troubles.extend(issues.list.as_ref().and_then(|l| l.as_ref().err()).map(|why| (None, why.clone())));
            }
            for desk in &mut issues.desks {
                desk.work(ctx, &needle, issues.typed);
                if issues.only.is_none_or(|only| only == desk.group()) {
                    rows.extend(desk.rows(&needle).into_iter().map(Row::Ticket));
                    troubles.extend(desk.trouble(&needle).map(|why| (Some(desk.tracker.source), why)));
                    waiting |= desk.waiting(&needle);
                }
            }
        }
        let count = rows.len();
        let (mut down, mut up, mut enter, mut leave) = (false, false, false, false);
        let menu = egui::Popup::is_any_open(ctx);
        ctx.input_mut(|i| {
            if menu {
                return;
            }
            enter = i.consume_key(egui::Modifiers::NONE, Key::Enter);
            down = i.consume_key(egui::Modifiers::NONE, Key::ArrowDown);
            up = i.consume_key(egui::Modifiers::NONE, Key::ArrowUp);
            leave = i.consume_key(egui::Modifiers::NONE, Key::Escape);
        });
        if count > 0 {
            issues.sel = (issues.sel + usize::from(down) + if up { count - 1 } else { 0 }) % count;
        }
        let mut chosen = rows.get(issues.sel).filter(|_| enter).cloned();
        let (mut sign_in, mut again, mut settings, mut both) = (false, None, false, false);
        let tabs: Vec<(Option<Group>, &str)> = std::iter::once((None, "All"))
            .chain([Group::Issues, Group::Pulls].into_iter().chain(issues.desks.iter().map(Desk::group)).map(|group| (Some(group), group.name())))
            .collect();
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
                    if wide && choice(ui, "Show", &mut issues.only, &tabs) {
                        issues.sel = 0;
                    }
                    ui.add(text_field(egui::TextEdit::singleline(&mut issues.query).id(egui::Id::new(FIELD))
                        .hint_text("Search or paste a link").desired_width(f32::INFINITY)))
                }).inner;
                if ui.memory(|m| m.focused().is_none()) {
                    edit.request_focus();
                }
                if edit.changed() {
                    (issues.sel, issues.failed, issues.typed) = (0, None, Instant::now());
                }
            });
            let line = ui.cursor();
            ui.painter().hline(line.x_range(), line.min.y, Stroke::new(1.0, p().line));
            let free = issues.picking.is_none() && issues.failed.is_none() && refused.is_none();
            let loading = free && rows.is_empty() && waiting;
            let split = wide && free && (loading || !rows.is_empty());
            let list_width = if split { width * LIST / FULL } else { width };
            let top = ui.cursor().min;
            let listed = ui.allocate_ui_with_layout(egui::vec2(list_width, BODY), Layout::top_down(Align::Min), |ui| {
                ui.set_width(list_width);
                Frame::new().inner_margin(8).show(ui, |ui| {
                ui.set_min_height(BODY);
                let quiet = |ui: &mut Ui, text: &str| {
                    Frame::new().inner_margin(Margin::symmetric(8, 8)).show(ui, |ui| ui.add(egui::Label::new(RichText::new(text).color(p().muted)).wrap()));
                };
                let mut mend = |ui: &mut Ui, source: Option<Source>, why: &str| {
                    if why == github::SIGNED_OUT {
                        sign_in |= ui.add(secondary_button("Sign in from the terminal")).clicked();
                    } else if needs_key(why) {
                        settings |= ui.add(secondary_button("Settings")).clicked();
                    } else if icon_pill_button(ui, icon::ARROWS_CLOCKWISE, "Try again", "Try again").clicked() {
                        again = Some(source);
                    }
                };
                let failed = issues.failed.as_ref().map(|(row, why)| (if let Row::Ticket(t) = row { Some(t.source) } else { None }, why.clone()));
                let failed = failed.or_else(|| troubles.first().filter(|_| rows.is_empty() && troubles.len() == 1 && !waiting).cloned());
                if let Some((source, why)) = failed {
                    Frame::new().inner_margin(Margin { left: 4, right: 4, top: 12, bottom: 0 }).show(ui, |ui| {
                        let (title, detail) = if source.is_some() { (why.as_str(), "") } else { ("Could not load issues", why.as_str()) };
                        error_state_with(ui, title, detail, |ui| mend(ui, source, &why));
                    });
                } else if let Some((row, _)) = &issues.picking {
                    quiet(ui, &format!("Reading {}…", row.label()));
                } else if let Some(why) = &refused {
                    quiet(ui, why);
                } else if loading {
                    let skeleton = Skeleton::new(ui, ui.id().with("issues-loading"));
                    egui::ScrollArea::vertical().id_salt("issue-rows").max_height(height).auto_shrink([false, true]).show(ui, |ui| {
                        ui.spacing_mut().item_spacing.y = 0.0;
                        for group in tabs.iter().filter_map(|(group, _)| *group).filter(|group| issues.only.is_none_or(|only| only == *group)) {
                            ui.add_space(6.0);
                            ui.horizontal(|ui| {
                                ui.add_space(8.0);
                                ui.label(RichText::new(group.name()).size(12.0).color(p().muted));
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
                } else if rows.is_empty() && troubles.is_empty() {
                    Frame::new().inner_margin(Margin::symmetric(8, 16)).show(ui, |ui| {
                        if !needle.is_empty() || hub && !listing.entries.is_empty() {
                            empty_state(ui, icon::MAGNIFYING_GLASS, "No matches", "Try another search or paste a link.", None);
                        } else if hub {
                            empty_state(
                                ui,
                                icon::CHECK_CIRCLE,
                                &format!("Nothing open in {}", listing.repo),
                                "Paste a link to use a closed one.",
                                None,
                            );
                        } else {
                            empty_state(ui, icon::CHECK_CIRCLE, "No open tickets assigned to you", "", None);
                        }
                    });
                } else {
                    egui::ScrollArea::vertical().id_salt("issue-rows").max_height(height).auto_shrink([false, true]).show(ui, |ui| {
                        ui.spacing_mut().item_spacing.y = 0.0;
                        let mut heading = None;
                        for (i, entry) in rows.iter().enumerate() {
                            if heading != Some(entry.group()) {
                                heading = Some(entry.group());
                                ui.add_space(6.0);
                                ui.horizontal(|ui| {
                                    ui.add_space(8.0);
                                    ui.label(RichText::new(entry.group().name()).size(12.0).color(p().muted));
                                });
                                ui.add_space(4.0);
                            }
                            let label = entry.label();
                            let row = row_of(ui, ISSUE_ROW_HEIGHT, entry.title(), i == issues.sel, 0.0, |ui| {
                                let number = RichText::new(&label).font(mono(12.0)).color(p().muted);
                                if let Row::Hub(_) = entry {
                                    ui.label(number.clone());
                                }
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    match entry {
                                        Row::Hub(entry) if !entry.tag.is_empty() && ui.available_width() > 200.0 => {
                                            ui.add(egui::Label::new(RichText::new(&entry.tag).size(12.0).color(tag_color(entry))).truncate());
                                        }
                                        Row::Hub(_) => {}
                                        Row::Ticket(_) => {
                                            ui.label(number);
                                        }
                                    }
                                    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                                        ui.add(egui::Label::new(RichText::new(entry.title()).color(p().text)).truncate());
                                    });
                                });
                            });
                            if i == 0 {
                                self.hot.insert("issue-first", row.rect);
                            }
                            if i == issues.sel && (down || up) {
                                row.scroll_to_me(None);
                            }
                            let tag = if let Row::Hub(entry) = entry { entry.tag.as_str() } else { "" };
                            let row = row.on_hover_text(format!("{label} {}  {tag}", entry.title()).trim_end());
                            if row.double_clicked() || row.clicked() && !split {
                                chosen = Some(entry.clone());
                            } else if row.clicked() {
                                issues.sel = i;
                            }
                        }
                        for (source, why) in &troubles {
                            ui.push_id(source.map(Source::name), |ui| {
                                Frame::new().inner_margin(Margin::symmetric(8, 12)).show(ui, |ui| {
                                    ui.add(egui::Label::new(RichText::new(why).color(p().text)).wrap());
                                    ui.add_space(8.0);
                                    mend(ui, *source, why);
                                });
                            });
                        }
                    });
                }
                });
            });
            if !split {
                return;
            }
            let entry = rows.get(issues.sel);
            let height = listed.response.rect.height();
            let left = top.x + list_width;
            ui.painter().vline(left, top.y..=top.y + height, Stroke::new(1.0, p().line));
            let pane = egui::Rect::from_min_size(egui::pos2(left, top.y), egui::vec2(width - list_width, height)).shrink(16.0);
            ui.scope_builder(egui::UiBuilder::new().max_rect(pane).layout(Layout::bottom_up(Align::Min)), |ui| {
                let Some(entry) = entry else {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 8.0;
                        ui.add_enabled(false, primary_button("Start on this"));
                        if issues.only != Some(Group::Pulls) {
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
                    if !entry.pull() && ui.add(secondary_button("Try two")).on_hover_text("Ask two models and keep the better answer").clicked() {
                        (chosen, both) = (Some(entry.clone()), true);
                    }
                });
                ui.add_space(8.0);
                ui.with_layout(Layout::top_down(Align::Min), |ui| {
                    egui::ScrollArea::vertical().id_salt(("issue-glance", entry.url())).auto_shrink([false, false]).show(ui, |ui| {
                        ui.add(egui::Label::new(RichText::new(entry.title()).font(medium(15.0)).color(p().text)).wrap());
                        ui.add_space(4.0);
                        match issues.glances.get(entry.url()) {
                            Some(Ok(glance)) => {
                                ui.label(RichText::new(glance_meta(&entry.label(), glance, crate::core::unix_now())).size(12.0).color(p().faint));
                                ui.add_space(12.0);
                                if glance.body.is_empty() {
                                    ui.label(RichText::new("No description.").color(p().muted));
                                } else {
                                    super::pr_helper::rich(ui, &mut self.side_md, &format!("glance-{}", entry.url()), &glance.body);
                                }
                            }
                            Some(Err(why)) => {
                                ui.add_space(8.0);
                                ui.add(egui::Label::new(RichText::new(why).color(p().muted)).wrap());
                            }
                            None => glance_loading(ui, Skeleton::new(ui, ui.id().with(("glance-loading", entry.url())))),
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
            && let Some(row) = rows.get(issues.sel).filter(|row| !issues.glances.contains_key(row.url()))
        {
            issues.glancing = Some((row.url().to_string(), read_row(ctx, &issues.dir, row, &trackers, github::glance, trackers::glance)));
        }
        if let Some(source) = again {
            match (issues.failed.take(), source) {
                (Some((row, _)), _) => chosen = Some(row),
                (None, None) => return self.open_issues(ctx, issues.project, issues.dir),
                (None, Some(source)) => {
                    if let Some(desk) = issues.desks.iter_mut().find(|desk| desk.tracker.source == source) {
                        *desk = Desk::new(ctx, desk.tracker.clone());
                    }
                }
            }
        }
        if let Some(row) = chosen.filter(|_| issues.picking.is_none()) {
            let job = read_row(ctx, &issues.dir, &row, &trackers, github::pick, trackers::pick);
            issues.picking = Some((row, job));
            (issues.failed, issues.both) = (None, both);
        }
        if sign_in {
            self.terminal_cmd = Some("gh auth login".into());
            self.open_terminal_drawer();
            return;
        }
        if settings {
            self.open_tickets();
            return;
        }
        if !leave && (menu || !modal.backdrop_response.clicked()) {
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
        assert_eq!(glance_meta("#42", &glance, 1_000 + 2 * 86_400), "#42 · opened 2 days ago · 3 comments");
        assert_eq!(glance_meta("#7", &Glance::default(), 5_000), "#7");
    }

    #[test]
    fn a_link_is_taken_only_when_it_is_whole_and_outside_code() {
        let url = "https://github.com/acme/web/pull/398";
        let pasted = |draft: &str, text: &str| link_at(draft, draft.chars().count(), Some(text), &[]).map(|(at, raw, entry)| (at, raw, entry.pull(), entry.label()));
        assert_eq!(pasted(url, url), Some((0, url.into(), true, "#398".into())));
        let deep = "https://github.com/acme/web/issues/412#issuecomment-9";
        assert_eq!(pasted(&format!("é see {deep}\n"), &format!("{deep}\n")), Some((6, deep.into(), false, "#412".into())));
        let fenced = format!("```\n{url}");
        let inline = format!("run `gh pr view {url}");
        let command = format!("/review {url}");
        let glued = format!("see:{url}");
        for draft in [&fenced, &inline, &command, &glued] {
            assert_eq!(pasted(draft, url), None, "{draft}");
        }
        assert_eq!(pasted(&format!("log {url}"), &format!("log {url}")), None);
        for other in ["https://gitlab.com/acme/web/pull/3", "https://github.com/acme/web", "https://github.com/acme/web/pull/next"] {
            assert_eq!(pasted(other, other), None, "{other}");
        }
        assert!(link_at(&format!("{url}x"), url.len(), Some(url), &[]).is_none());
        assert!(link_at(url, url.len(), None, &[]).is_none(), "a number still being typed stays text");
        assert!(link_at(&format!("{url} "), url.len() + 1, None, &[]).is_some());
    }

    #[test]
    fn a_link_is_read_only_from_github_or_the_servers_this_project_uses() {
        let home = |url: &str| { let url = url.to_string(); move || Some(url) };
        assert!(trusted_host("https://github.com/acme/web/pull/1", || None));
        assert!(trusted_host("https://github.acme.com/a/b/pull/1", home("https://GitHub.acme.com/a/c")));
        assert!(!trusted_host("https://evil-github.com/a/b/pull/1", home("https://github.com/a/b")));
        assert!(!trusted_host("https://evil-github.com/a/b/pull/1", || None));
    }

    struct Chat {
        app: App,
        ctx: egui::Context,
        threads: [String; 2],
        project: String,
        seen: Vec<(String, egui::Pos2)>,
        _dir: Arc<crate::core::tests::TestDir>,
    }

    impl Chat {
        fn new() -> Self {
            let dir = crate::core::tests::TestDir::new();
            let core = dir.core();
            let project = core.open_project(dir.0.to_str().unwrap());
            let threads = [(); 2].map(|_| core.new_thread(&project, Provider::Claude, "default", None));
            for id in &threads {
                core.edit(id, |t| t.status = Status::Running);
            }
            let app = App::new(core.clone(), core.store.lock().unwrap(), Default::default());
            let ctx = egui::Context::default();
            crate::theme::install(&ctx);
            let mut b = Self { app, ctx, threads, project, seen: vec![], _dir: dir };
            b.show(0);
            b
        }

        fn show(&mut self, n: usize) {
            self.app.open_thread(self.project.clone(), self.threads[n].clone());
            self.frame(vec![]);
            self.frame(vec![]);
        }

        fn frame(&mut self, events: Vec<egui::Event>) {
            let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(900.0, 700.0));
            let thread = self.app.thread.as_deref().and_then(|id| self.app.core.lock().thread(id).cloned());
            let app = &mut self.app;
            let mut out = self.ctx.run_ui(egui::RawInput { screen_rect: Some(screen), events, ..Default::default() }, |ui| {
                app.sync_draft();
                app.composer(ui, thread.as_ref(), false);
            });
            out.textures_delta.clear();
            let nodes = out.platform_output.accesskit_update.map(|u| u.nodes).unwrap_or_default();
            let at = |b: egui::accesskit::Rect| egui::pos2((b.x0 + b.x1) as f32 / 2.0, (b.y0 + b.y1) as f32 / 2.0);
            self.seen = nodes.iter().filter_map(|(_, n)| Some((n.label()?.to_string(), at(n.bounds()?)))).collect();
        }

        fn paste(&mut self, text: &str) {
            self.frame(vec![egui::Event::Paste(text.into())]);
        }

        fn edit_id(&self) -> egui::Id {
            composer::draft_id().with(self.app.thread.as_ref().unwrap())
        }

        fn read(&mut self, n: usize, result: Result<Picked, String>) {
            self.read_from(n, result.map(|picked| (picked, true)));
        }

        fn read_from(&mut self, n: usize, result: Result<(Picked, bool), String>) {
            self.app.links.get_mut(&self.threads[n]).unwrap().read = Some(Arc::new(Mutex::new(Some(result))));
            let ctx = self.ctx.clone();
            self.app.poll_links(&ctx);
        }

        fn queue(&self, n: usize) -> Vec<String> {
            self.app.core.lock().thread(&self.threads[n]).unwrap().queue.clone()
        }
    }

    const PULL: &str = "https://github.com/acme/web/pull/398";

    fn found() -> Picked {
        let from = crate::state::BranchFrom { name: "topic".into(), pull: Some(398), fork: false, url: PULL.into(), ticket: String::new() };
        Picked { title: "Open settings".into(), block: github::block("pull", "#398 Open settings", "the description", 1_000), from, here: false }
    }

    #[test]
    fn a_pasted_link_becomes_a_chip_that_stays_with_its_thread() {
        let mut b = Chat::new();
        b.paste(PULL);
        assert!(b.app.draft.is_empty() && b.app.links.contains_key(&b.threads[0]));
        b.show(1);
        assert!(b.app.draft.is_empty() && !b.app.links.contains_key(&b.threads[1]));
        b.show(0);
        let (ctx, id, edit) = (b.ctx.clone(), b.threads[0].clone(), b.edit_id());
        b.app.drop_link(&ctx, &id, edit);
        assert_eq!((b.app.draft.as_str(), b.app.links.len()), (PULL, 0));
        b.frame(vec![]);
        b.frame(vec![egui::Event::Text(" ".into())]);
        assert!(b.app.links.is_empty(), "a link given back stays text: {}", b.app.draft);
    }

    #[test]
    fn undo_right_after_a_paste_gives_the_plain_link_back() {
        let mut b = Chat::new();
        b.paste(PULL);
        b.frame(vec![]);
        let modifiers = egui::Modifiers::COMMAND;
        b.frame(vec![egui::Event::Key { key: Key::Z, physical_key: None, pressed: true, repeat: false, modifiers }]);
        assert_eq!((b.app.draft.as_str(), b.app.links.len()), (PULL, 0));
    }

    #[test]
    fn a_walled_or_fixing_thread_keeps_the_plain_link() {
        for walled in [true, false] {
            let mut b = Chat::new();
            b.app.core.edit(&b.threads[0], |t| {
                t.walled = walled;
                t.harness.pull.fixing = (!walled).then(Default::default);
            });
            b.paste(PULL);
            assert_eq!((b.app.draft.as_str(), b.app.links.len()), (PULL, 0), "walled: {walled}");
        }
    }

    #[test]
    fn a_message_waits_for_its_link_and_goes_to_the_thread_it_was_written_in() {
        let mut b = Chat::new();
        b.paste(PULL);
        b.app.draft = "Is this safe?".into();
        b.app.send();
        assert!(b.queue(0).is_empty() && b.app.draft == "Is this safe?");
        b.read(0, Err("GitHub is not reachable.".into()));
        b.frame(vec![]);
        assert!(b.queue(0).is_empty() && b.app.links.is_empty());
        assert_eq!((b.app.draft.as_str(), b.app.toasts.len()), (format!("Is this safe? {PULL}").as_str(), 1), "the message can still be sent");
        b.app.draft.clear();
        b.paste(PULL);
        b.app.draft = "Is this safe?".into();
        b.app.send();
        b.show(1);
        b.app.draft = "Other words".into();
        b.read(0, Ok(found()));
        let sent = b.queue(0);
        assert_eq!(sent.len(), 1);
        assert!(github::has_data(&sent[0]) && sent[0].contains("the description") && sent[0].ends_with("Is this safe?"), "{}", sent[0]);
        assert!(b.queue(1).is_empty() && b.app.links.is_empty() && b.app.draft == "Other words");
        b.show(0);
        assert!(b.app.draft.is_empty());
    }

    #[test]
    fn a_skill_stays_the_first_word_of_the_message() {
        let mut b = Chat::new();
        b.paste(PULL);
        b.app.ask_link(&b.threads[0].clone(), "/deep-review be strict".into(), false);
        b.read(0, Ok(found()));
        assert_eq!(b.queue(0)[0], format!("/deep-review be strict\n\n{PULL}"), "what strangers wrote never becomes a command's arguments");
    }

    #[test]
    fn fix_on_a_pasted_pull_request_is_offered_only_for_this_project_and_opens_its_guarded_page() {
        for own in [false, true] {
            let mut b = Chat::new();
            b.paste(PULL);
            b.read_from(0, Ok((found(), own)));
            b.ctx.enable_accesskit();
            b.frame(vec![]);
            let at = b.seen.iter().find(|(label, _)| label == "Fix").map(|(_, at)| *at);
            assert_eq!(at.is_some(), own);
            let Some(at) = at else { continue };
            b.frame(vec![egui::Event::PointerMoved(at)]);
            for pressed in [true, false] {
                b.frame(vec![egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() }]);
            }
            assert!(b.queue(0).is_empty() && b.app.links.is_empty() && b.app.editor.tab == super::changes::RightTab::Pulls);
        }
    }

    #[test]
    fn words_typed_while_the_link_loads_are_kept() {
        let mut b = Chat::new();
        b.paste(PULL);
        let id = b.threads[0].clone();
        b.app.ask_link(&id, link_requests(true)[1].2.into(), false);
        b.app.draft = "Also check the tests".into();
        b.read(0, Ok(found()));
        assert!(b.queue(0)[0].ends_with(link_requests(true)[1].2));
        assert_eq!(b.app.draft, "Also check the tests");
    }

    #[test]
    fn a_branch_already_open_in_the_folder_is_worked_on_there() {
        let dir = crate::core::tests::TestDir::new();
        let core = dir.core();
        let project = core.open_project(dir.0.to_str().unwrap());
        let mut app = App::new(core.clone(), core.store.lock().unwrap(), Default::default());
        let from = crate::state::BranchFrom { name: "topic".into(), pull: Some(42), fork: false, url: "https://github.com/team/repo/pull/42".into(), ticket: String::new() };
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
        let pull = crate::git::Pr { number: 42, url: url.clone(), head: "abc".into(), branch: "topic".into(), base: "main".into(), state: "OPEN".into(), ..Default::default() };
        let from = crate::state::BranchFrom { name: "topic".into(), pull: Some(42), fork: false, url, ticket: String::new() };
        let told = Arc::new(Mutex::new(None));
        let heard = told.clone();
        let finding: Started = Box::new(move |id| *heard.lock().unwrap() = Some(id));
        for work in [Work::Fix(Some(("Close the file.".into(), finding))), Work::Resolve] {
            let picked = Picked { title: "Retry".into(), block: "the description".into(), from: from.clone(), here: false };
            app.start_asked(&own, picked, Ask { pull: pull.clone(), work });
        }
        assert!(core.wait_until(std::time::Duration::from_secs(20), |st| st.threads.iter().all(|t| t.items.len() > usize::from(!t.fixing()))));
        let st = core.lock();
        let [fix, resolve] = &st.threads[..] else { panic!("{} threads", st.threads.len()) };
        assert_eq!(told.lock().unwrap().as_ref(), Some(&fix.id));
        let guard = crate::state::Fixing { turn: 1, from: Some("abc".into()), ..Default::default() };
        assert_eq!((fix.project.as_str(), fix.harness.pull.number, fix.harness.pull.fixing.as_ref()), (own.as_str(), 42, Some(&guard)));
        assert!(!resolve.fixing() && resolve.project == own && app.thread.as_ref() == Some(&resolve.id));
        assert!(fix.items[0].text.contains("Close the file.") && !fix.items[0].text.contains("the description"), "{}", fix.items[0].text);
        assert!(resolve.items[1].kind == Kind::Notice && resolve.items[1].text.starts_with("Could not fetch main"), "{}", resolve.items[1].text);
        assert_eq!(app.draft, "Mine.");
    }
}
