use super::*;
use crate::git::CheckState;
use crate::github::{self, Entry, Found, Listed, Shelf};
use filters::{Name, Piece};
use std::collections::{BTreeMap, BTreeSet};

const EVERY: Duration = Duration::from_secs(60);
const AFTER_FAILURE: Duration = Duration::from_secs(8);
const WIDTH: f32 = 980.0;
const SPLIT: f32 = 900.0;
const WORDS: f32 = 640.0;
const PICK: f32 = 70.0;
const SEARCH: f32 = 140.0;
const ROW: f32 = 56.0;
const HEAD: f32 = 34.0;
const PAD: f32 = 12.0;
const START_WIDTH: f32 = 136.0;
const FOUND: usize = 6;

type Homes = Vec<(String, String)>;
type Mark = ((String, String), Provider, String);
type Looked = (Homes, Result<Found, String>);

#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum Sort {
    #[default]
    Updated,
    Newest,
    Oldest,
    Biggest,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum View {
    #[default]
    Open,
    Draft,
    Merged,
    Closed,
    ForYou,
    Ready,
    Failing,
    Running,
    Conflicts,
}

#[derive(Default)]
struct Fetch {
    projects: Homes,
    job: Option<Job<Looked>>,
    found: Option<Found>,
    error: Option<String>,
    at: Option<Instant>,
}

#[derive(Default)]
struct Page {
    query: String,
    sort: Sort,
    view: View,
    repo: Option<String>,
    labels: BTreeSet<String>,
    people: BTreeSet<String>,
    shelves: [Fetch; 3],
}

#[derive(Default)]
pub(super) struct Lists {
    pages: [Page; 2],
    homes: Homes,
    reads: u64,
    pub(super) opened: Option<(String, String)>,
}

const READY: &str = "Ready to merge";
const FAILING: &str = "Checks failing";
const RUNNING: &str = "Checks running";
const CONFLICTS: &str = "Conflicts";

impl View {
    fn all(pull: bool) -> &'static [(View, &'static str)] {
        if pull {
            &[
                (View::Open, "Open"),
                (View::Draft, "Draft"),
                (View::Merged, "Merged"),
                (View::Closed, "Closed"),
                (View::ForYou, "Needs your review"),
                (View::Ready, READY),
                (View::Failing, FAILING),
                (View::Running, RUNNING),
                (View::Conflicts, CONFLICTS),
            ]
        } else {
            &[(View::Open, "Open"), (View::Closed, "Closed"), (View::ForYou, "Assigned to you")]
        }
    }

    fn shelf(self) -> Shelf {
        match self {
            View::Merged => Shelf::Merged,
            View::Closed => Shelf::Closed,
            _ => Shelf::Open,
        }
    }

    fn mark(self, pull: bool) -> (&'static str, Color32) {
        match self {
            View::Open if !pull => (icon::RADIO_BUTTON, p().good),
            View::Closed if !pull => (icon::CHECK_CIRCLE, p().merged),
            View::ForYou if !pull => (icon::USER, p().muted),
            View::Open => pull_mark("OPEN", false),
            View::Draft => pull_mark("OPEN", true),
            View::Merged => pull_mark("MERGED", false),
            View::Closed => pull_mark("CLOSED", false),
            View::ForYou => (icon::EYE, p().muted),
            View::Ready => (icon::CHECK_CIRCLE, p().good),
            View::Failing => (icon::X_CIRCLE, p().bad),
            View::Running => (icon::CLOCK, p().orange),
            View::Conflicts => (icon::WARNING, p().bad),
        }
    }

    fn keeps(self, row: &Listed) -> bool {
        let stands = |word: &str| standing(row).is_some_and(|(.., now)| now == word);
        match self {
            View::Ready => stands(READY),
            View::Failing => stands(FAILING),
            View::Running => stands(RUNNING),
            View::Conflicts => stands(CONFLICTS),
            View::Draft => row.pr.draft,
            View::ForYou => row.asked && !(row.pull && row.mine),
            _ => true,
        }
    }
}

impl Sort {
    fn glyph(self) -> &'static str {
        match self {
            Sort::Updated => icon::CLOCK,
            Sort::Newest => icon::CALENDAR_PLUS,
            Sort::Oldest => icon::CALENDAR_BLANK,
            Sort::Biggest => icon::SORT_DESCENDING,
        }
    }

    fn all(pull: bool) -> [(Sort, &'static str); 4] {
        [(Sort::Updated, "Recently updated"), (Sort::Newest, "Newest"), (Sort::Oldest, "Oldest"), (Sort::Biggest, if pull { "Most lines changed" } else { "Most comments" })]
    }

    fn key(self, row: &Listed) -> i64 {
        match self {
            Sort::Updated => -row.updated,
            Sort::Newest => -row.created,
            Sort::Oldest => row.created,
            Sort::Biggest => -((row.added + row.removed + row.comments) as i64),
        }
    }

    fn date(self, row: &Listed) -> i64 {
        if matches!(self, Sort::Newest | Sort::Oldest) { row.created } else { row.updated }
    }
}

pub(super) fn state_icon(row: &Listed) -> (&'static str, Color32, &'static str) {
    let (glyph, color) = pull_mark(&row.pr.state, row.pr.draft);
    match (row.pull, row.pr.state.as_str()) {
        (true, "MERGED") => (glyph, color, "Merged"),
        (true, "CLOSED") => (glyph, color, "Closed"),
        (true, _) => (glyph, color, if row.pr.draft { "Draft" } else { "Open" }),
        (false, "CLOSED") => (icon::CHECK_CIRCLE, p().merged, "Closed"),
        (false, _) => (icon::RADIO_BUTTON, p().good, "Open"),
    }
}

pub(super) fn standing(row: &Listed) -> Option<(&'static str, Color32, &'static str)> {
    let pr = &row.pr;
    if !row.pull {
        return None;
    }
    Some(match () {
        () if pr.state != "OPEN" => return None,
        () if pr.conflicting => (icon::WARNING, p().bad, CONFLICTS),
        () if pr.draft => (crate::theme::PULL_DRAFT, p().faint, "Draft"),
        () if pr.count(CheckState::Failed) > 0 => (icon::X_CIRCLE, p().bad, FAILING),
        () if pr.count(CheckState::Pending) > 0 => (icon::CLOCK, p().orange, RUNNING),
        () if row.asked && !row.mine => (icon::EYE, p().muted, "Your review"),
        () if pr.can_merge() => (icon::CHECK_CIRCLE, p().good, READY),
        () if !pr.checks.is_empty() => (icon::CHECK_CIRCLE, p().good, "Checks passing"),
        () => return None,
    })
}

fn group_of(row: &Listed) -> usize {
    let (first, second) = if row.pull { (row.mine, row.asked) } else { (row.asked, row.mine) };
    if first { 0 } else if second { 1 } else { 2 }
}

fn groups(pull: bool) -> [(&'static str, &'static str); 3] {
    if pull {
        [(icon::PENCIL_SIMPLE, "Authored"), (icon::EYE, "Review requested"), (icon::USERS, "Others")]
    } else {
        [(icon::USER_CIRCLE, "Assigned to you"), (icon::PENCIL_SIMPLE, "Created by you"), (icon::USERS, "Others")]
    }
}

fn terms(query: &str) -> Vec<String> {
    let (mut out, mut quoted) = (vec![String::new()], false);
    for c in query.to_lowercase().chars() {
        match c {
            '"' => quoted = !quoted,
            c if c.is_whitespace() && !quoted => out.push(String::new()),
            c => out.last_mut().unwrap().push(c),
        }
    }
    out.retain(|term| !term.is_empty());
    out
}

fn fits(row: &Listed, terms: &[String]) -> bool {
    let has = |text: &str, part: &str| text.to_lowercase().contains(part);
    let labelled = |part: &str| row.labels.iter().any(|(name, _)| has(name, part));
    terms.iter().all(|term| match term.split_once(':') {
        Some(("label" | "author" | "repo", "")) => true,
        Some(("label", part)) => labelled(part),
        Some(("author", part)) => has(&row.author, part),
        Some(("repo", part)) => has(&row.repo, part),
        _ => has(&format!("{} #{} {} {}", row.pr.title, row.pr.number, row.author, row.repo), term) || labelled(term),
    })
}

fn chosen(row: &Listed, labels: &BTreeSet<String>, people: &BTreeSet<String>) -> bool {
    (labels.is_empty() || row.labels.iter().any(|(name, _)| labels.contains(name))) && (people.is_empty() || people.contains(&row.author))
}

fn labels_in(rows: &[Listed]) -> BTreeMap<String, [u8; 3]> {
    rows.iter().flat_map(|row| row.labels.iter().cloned()).collect()
}

fn people_in(rows: &[Listed]) -> Vec<(String, Option<String>)> {
    let mut people: Vec<_> = rows.iter().map(|row| (row.author.clone(), face_of(row))).collect();
    people.sort_by_key(|(login, _)| login.to_lowercase());
    people.dedup_by(|a, b| a.0 == b.0);
    people
}

fn face_of(row: &Listed) -> Option<String> {
    row.face.clone().or_else(|| login_face(&row.author))
}

fn cut(ui: &Ui, words: &str, font: egui::FontId, ink: Color32, width: f32) -> Arc<egui::Galley> {
    let mut job = egui::text::LayoutJob::simple_singleline(words.to_owned(), font, ink);
    job.wrap = egui::text::TextWrapping::truncate_at_width(width.max(0.0));
    ui.painter().layout_job(job)
}

fn put(ui: &Ui, left: f32, y: f32, galley: Arc<egui::Galley>) -> f32 {
    let size = galley.size();
    ui.painter().galley(egui::pos2(left, y - size.y / 2.0), galley, p().text);
    left + size.x
}

fn put_icon(ui: &Ui, center: egui::Pos2, glyph: &str, size: f32, ink: Color32) {
    let galley = ui.painter().layout_no_wrap(glyph.to_owned(), icon_font(size), ink);
    ui.painter().galley(egui::pos2(center.x - galley.size().x / 2.0, center.y - galley.mesh_bounds.center().y), galley, ink);
}

fn group_head(ui: &mut Ui, glyph: &str, name: &str, count: usize) {
    let (rect, response) = ui.allocate_exact_size(egui::vec2(ui.available_width(), HEAD), Sense::hover());
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Label, true, format!("{name}, {count}")));
    let y = rect.center().y;
    put_icon(ui, egui::pos2(rect.left() + PAD + 8.0, y), glyph, 14.0, p().faint);
    let end = put(ui, rect.left() + PAD + 26.0, y, cut(ui, name, medium(12.5), p().muted, 200.0));
    let end = put(ui, end + 8.0, y, cut(ui, &count.to_string(), medium(12.0), p().faint, 60.0));
    ui.painter().hline(end + 10.0..=rect.right() - PAD, y, Stroke::new(1.0, p().line));
}

fn rows_loading(ui: &mut Ui) {
    let skeleton = Skeleton::new(ui, ui.id().with("list-loading"));
    for fractions in [&[0.62][..], &[0.48, 0.55, 0.4, 0.6]] {
        ui.add_space(HEAD);
        for fraction in fractions {
            let (rect, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), ROW), Sense::hover());
            let bar = |left: f32, y: f32, width: f32, height: f32| egui::Rect::from_min_size(egui::pos2(left, rect.top() + y - height / 2.0), egui::vec2(width, height));
            let (left, right) = (rect.left() + PAD, rect.right() - PAD);
            skeleton.paint(ui, bar(left, 19.0, 16.0, 16.0), 5.0);
            skeleton.paint(ui, bar(left + 26.0, 19.0, (rect.width() - 160.0) * fraction, 10.0), 4.0);
            skeleton.paint(ui, bar(left + 26.0, 39.0, 16.0, 16.0), 8.0);
            skeleton.paint(ui, bar(left + 48.0, 39.0, 150.0_f32.min(rect.width() * 0.3), 8.0), 4.0);
            skeleton.paint(ui, bar(right - 56.0, 19.0, 56.0, 8.0), 4.0);
            skeleton.paint(ui, bar(right - 96.0, 39.0, 96.0, 8.0), 4.0);
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn paint_row(ui: &mut Ui, row: &Listed, home: Option<(&mut App, &Project, &str)>, mark: Option<&Mark>, sort: Sort, now: i64, rect: egui::Rect, offers_start: bool) -> bool {
    let (first, second) = (rect.top() + 19.0, rect.top() + 39.0);
    let (left, text) = (rect.left() + PAD, rect.left() + PAD + 26.0);
    let mut ends = [rect.right() - PAD; 2];
    let roomy = rect.width() >= 520.0;
    let (glyph, ink, _) = state_icon(row);
    put_icon(ui, egui::pos2(left + 8.0, first), glyph, 16.0, ink);
    if offers_start {
        ends = [rect.right() - PAD - START_WIDTH; 2];
    } else {
        let mut before = |line: usize, galley: Arc<egui::Galley>, gap: f32| {
            ends[line] -= galley.size().x;
            put(ui, ends[line], [first, second][line], galley);
            ends[line] -= gap;
        };
        if row.pull {
            before(0, cut(ui, &format!("−{}", row.removed), mono(12.0), p().removed(), 90.0), 6.0);
            before(0, cut(ui, &format!("+{}", row.added), mono(12.0), p().added(), 90.0), 14.0);
        } else if row.comments > 0 {
            before(0, cut(ui, &row.comments.to_string(), medium(12.0), p().muted, 60.0), 4.0);
            before(0, cut(ui, icon::CHAT_CIRCLE, icon_font(14.0), p().faint, 20.0), 14.0);
        }
        let age = compact_age(now, sort.date(row));
        let age = if age.is_empty() || age == "now" { age } else { format!("{age} ago") };
        before(1, cut(ui, &age, egui::FontId::proportional(12.0), p().faint, 80.0), 8.0);
        if let Some((glyph, ink, word)) = standing(row) {
            if roomy {
                let words = if row.pr.conflicting && !row.pr.base.is_empty() { format!("Conflicts with {}", row.pr.base) } else { word.to_string() };
                before(1, cut(ui, &words, egui::FontId::proportional(12.0), p().muted, 190.0), 5.0);
            }
            before(1, cut(ui, glyph, icon_font(14.0), ink, 20.0), 14.0);
        }
    }
    let number = cut(ui, &format!("#{}", row.pr.number), egui::FontId::proportional(13.0), p().faint, 80.0);
    let mark_width = if mark.is_some() { 36.0 } else { 0.0 };
    let title = cut(ui, &row.pr.title, medium(14.0), p().text, ends[0] - text - number.size().x - 8.0 - mark_width);
    let shortened = title.elided || (!roomy && standing(row).is_some());
    let end = put(ui, text, first, title);
    let end = put(ui, end + 8.0, first, number);
    if let Some((who, provider, thread)) = mark {
        let at = egui::Rect::from_min_size(egui::pos2(end + 8.0, first - 10.0), egui::vec2(28.0, 20.0));
        agent_mark(&mut ui.new_child(egui::UiBuilder::new().max_rect(at)), who, *provider, None).on_hover_text(thread);
    }
    let picture = egui::Rect::from_center_size(egui::pos2(text + 8.0, second), egui::Vec2::splat(16.0));
    person(&mut ui.new_child(egui::UiBuilder::new().max_rect(picture)), &row.author, face_of(row).as_deref(), 16.0);
    let mut end = text + 22.0;
    let say = |ui: &Ui, end: f32, words: &str| if ends[1] - end < 28.0 { end } else { put(ui, end, second, cut(ui, words, egui::FontId::proportional(12.0), p().muted, (ends[1] - end).min(220.0))) + 9.0 };
    end = say(ui, end, &row.author);
    match home.filter(|_| ends[1] - end >= 50.0) {
        Some((app, project, name)) => {
            let badge = egui::Rect::from_center_size(egui::pos2(end + 7.0, second), egui::Vec2::splat(14.0));
            app.project_badge(&mut ui.new_child(egui::UiBuilder::new().max_rect(badge)), project, 14.0, Sense::hover());
            end = say(ui, end + 20.0, name);
        }
        None => end = say(ui, end, &row.repo),
    }
    for (name, rgb) in &row.labels {
        let Some(chip) = filters::chip(ui, end, second, name, label_color(*rgb), ends[1] - end) else { break };
        end = chip.right() + 5.0;
    }
    shortened
}

fn row_label(row: &Listed, now: i64) -> String {
    let when = |at: i64| history::age(now, at).to_lowercase();
    let state = standing(row).map_or(String::new(), |(.., word)| format!(", {}", word.to_lowercase()));
    format!("{}\n{} #{}, {}{state}\nOpened {} by {}, updated {}", row.pr.title, row.repo, row.pr.number, state_icon(row).2.to_lowercase(), when(row.created), row.author, when(row.updated))
}

impl App {
    pub(super) fn on_page(&self, page: Overview) -> bool {
        self.show_agents && self.overview == page
    }

    pub(super) fn listing(&self) -> bool {
        self.on_page(Overview::Pulls) || self.on_page(Overview::Issues)
    }

    fn refresh_list(&mut self, ctx: &egui::Context, pull: bool, forced: bool) {
        let shelf = self.lists.pages[usize::from(pull)].view.shelf();
        self.refresh_shelf(ctx, pull, shelf, forced);
    }

    pub(super) fn relist_pulls(&mut self) {
        self.lists.pages[1].shelves.iter_mut().for_each(|shelf| shelf.at = None);
    }

    pub(super) fn refresh_open(&mut self, ctx: &egui::Context) -> u64 {
        for pull in [true, false] {
            self.refresh_shelf(ctx, pull, Shelf::Open, false);
        }
        self.lists.reads
    }

    pub(super) fn find_open(&self, pull: bool, query: &str) -> Vec<&Listed> {
        let terms = terms(query);
        if terms.is_empty() {
            return vec![];
        }
        let found = &self.lists.pages[usize::from(pull)].shelves[Shelf::Open as usize].found;
        let mut rows: Vec<&Listed> = found.iter().flat_map(|found| &found.rows)
            .filter(|row| self.lists.homes.iter().any(|(_, home)| github::same_repo(home, &row.pr.url)) && fits(row, &terms))
            .collect();
        rows.sort_by_key(|row| (group_of(row), -row.updated));
        rows.truncate(FOUND);
        rows
    }

    fn refresh_shelf(&mut self, ctx: &egui::Context, pull: bool, shelf: Shelf, forced: bool) {
        let projects: Homes = self.core.lock().projects.iter().filter(|p| !p.archived).map(|p| (p.id.clone(), p.path.clone())).collect();
        self.lists.homes.retain(|(id, _)| projects.iter().any(|(open, _)| open == id));
        let page = &mut self.lists.pages[usize::from(pull)];
        for fetch in &mut page.shelves {
            let Some((homes, result)) = fetch.job.as_ref().and_then(details::take) else { continue };
            (fetch.job, fetch.at) = (None, fetch.at.map(|_| Instant::now()));
            self.lists.reads += 1;
            self.lists.homes = homes;
            match result {
                Ok(found) => (fetch.found, fetch.error) = (Some(found), None),
                Err(why) => fetch.error = Some(why),
            }
        }
        let fetch = &mut page.shelves[shelf as usize];
        if fetch.job.is_some() || !(forced || ctx.input(|i| i.focused)) {
            return;
        }
        let every = if fetch.error.is_some() { AFTER_FAILURE } else { EVERY };
        let wait = fetch.at.filter(|_| !forced && fetch.projects == projects).map_or(Duration::ZERO, |at| every.saturating_sub(at.elapsed()));
        if !wait.is_zero() {
            ctx.request_repaint_after(wait);
            return;
        }
        (fetch.at, fetch.projects) = (Some(Instant::now()), projects.clone());
        fetch.job = Some(spawn_job(ctx, move || {
            let homes: Homes = projects.into_iter().filter_map(|(id, path)| Some((id, github::known(crate::git::gh_repo_url(&path)?)))).collect();
            let mut repos: Vec<String> = homes.iter().map(|(_, url)| url.clone()).collect();
            repos.sort_by_key(|url| url.to_lowercase());
            repos.dedup_by(|a, b| a.eq_ignore_ascii_case(b));
            let found = github::browse(pull, shelf, &repos);
            (homes.into_iter().map(|(id, url)| (id, github::known(url))).collect(), found)
        }));
    }

    fn list_marks(&self, ui: &Ui, pull: bool) -> HashMap<String, Mark> {
        let st = self.core.lock();
        let mut marks = HashMap::new();
        for t in st.threads.iter().filter(|t| !t.archived && t.parent.is_none() && !t.is_side_chat()) {
            let url = if pull {
                let seen = ui.data(|d| d.get_temp(egui::Id::new(("thread-pull", &t.id))));
                let home = self.lists.homes.iter().find(|(id, _)| *id == t.project);
                home.zip(sidebar::row_pull(t, seen)).map(|((_, url), (number, _))| format!("{url}/pull/{number}"))
            } else {
                t.harness.from.as_ref().filter(|from| from.pull.is_none() && from.ticket.is_empty()).map(|from| from.url.clone())
            };
            if let Some(url) = url {
                marks.insert(url.to_lowercase(), (face(t), t.provider, t.title.clone()));
            }
        }
        marks
    }

    pub(super) fn list_home(&self, url: &str) -> Option<String> {
        let mut homes = self.lists.homes.iter().filter(|(_, home)| github::same_repo(home, url)).map(|(id, _)| id);
        homes.clone().find(|id| self.project.as_ref() == Some(id)).or_else(|| homes.next()).cloned()
    }

    fn list_homes(&self) -> Vec<(String, Project, String)> {
        let st = self.core.lock();
        let mut homes: Vec<(String, Project, String)> = self.lists.homes.iter()
            .filter_map(|(id, url)| Some((github::repo_of(url)?, st.project(id)?)))
            .map(|((_, owner, name), project)| (format!("{owner}/{name}"), project.clone(), st.full_name(project)))
            .collect();
        homes.sort_by_key(|(repo, _, name)| (name.to_lowercase(), repo.to_lowercase()));
        let mut seen = BTreeSet::new();
        homes.retain(|(repo, ..)| seen.insert(repo.to_lowercase()));
        homes
    }

    fn list_tools(&mut self, ui: &mut Ui, pull: bool) {
        let homes = self.list_homes();
        let mut page = std::mem::take(&mut self.lists.pages[usize::from(pull)]);
        if !homes.is_empty() {
            page.repo.take_if(|repo| !homes.iter().any(|(name, ..)| name.eq_ignore_ascii_case(repo)));
        }
        let picks = [page.repo.is_some(), !page.labels.is_empty(), !page.people.is_empty()].into_iter().filter(|on| *on).count();
        let roomy = ui.available_width() >= WORDS + PICK * picks as f32;
        let fetch = &page.shelves[page.view.shelf() as usize];
        let rows = fetch.found.as_ref().map(|found| found.rows.as_slice()).unwrap_or_default();
        let (labels, people) = (labels_in(rows), people_in(rows));
        let idle = fetch.job.is_none();
        let stay = egui::PopupCloseBehavior::CloseOnClickOutside;
        let plain = |glyph: &'static str| Piece::Icon(glyph, p().muted);
        let worded = |mut pieces: Vec<Piece>, words: &str| {
            if roomy {
                pieces.push(Piece::Words(words.to_owned()));
            }
            pieces
        };
        let more = |pieces: &mut Vec<Piece>, count: usize| {
            if count > 1 {
                pieces.push(Piece::Words(if roomy { format!("{count} picked") } else { count.to_string() }));
            }
        };
        let (mut refresh, mut beside) = (false, true);
        let (find, asks) = (egui::Id::new(("list-search", pull)), if pull { "Search pull requests" } else { "Search issues" });
        ui.allocate_ui_with_layout(egui::vec2(ui.available_width(), filters::HEIGHT), Layout::right_to_left(Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            let hint = if idle { "Refresh" } else { "Refreshing" };
            refresh = reloading(ui, icon::ARROWS_CLOCKWISE, !idle, |ui| {
                let name = Name { label: hint, hint, drops: false };
                ui.add_enabled_ui(idle, |ui| self.filter_button(ui, name, &[plain(icon::ARROWS_CLOCKWISE)])).inner
            }).clicked();

            let sorted = Sort::all(pull).into_iter().find(|(sort, _)| *sort == page.sort).map_or("", |(_, name)| name);
            let ink = if page.sort == Sort::Updated { p().muted } else { p().text };
            let button = self.filter_button(ui, Name { label: "Sort", hint: &format!("Sort: {}", sorted.to_lowercase()), drops: false }, &[Piece::Icon(icon::ARROWS_DOWN_UP, ink)]);
            self.hot.insert("list-sort", button.rect);
            egui::Popup::menu(&button).show(|ui| {
                menu_list(ui);
                for (sort, name) in Sort::all(pull) {
                    if menu_choice(ui, Some(ico(sort.glyph()).size(15.0).color(p().muted).into()), name, "", page.sort == sort).clicked() {
                        page.sort = sort;
                    }
                }
            });

            let ink_of = |name: &str| labels.get(name).map_or(p().muted, |rgb| label_color(*rgb));
            let mut pieces = match page.labels.first() {
                Some(first) if roomy => vec![Piece::Chip(first.clone(), ink_of(first))],
                Some(first) => vec![Piece::Tag(first.clone(), ink_of(first))],
                None => worded(vec![plain(icon::TAG)], "Label"),
            };
            more(&mut pieces, page.labels.len());
            let button = self.filter_button(ui, Name { label: "Label", hint: "Filter by label", drops: true }, &pieces);
            self.hot.insert("list-labels", button.rect);
            egui::Popup::menu(&button).close_behavior(stay).show(|ui| {
                menu_list(ui);
                filters::names(ui, button.id.with("find"), "Search labels", button.clicked(), |ui, query| {
                    if query.is_empty() && menu_choice(ui, Some(ico(icon::TAG).size(15.0).color(p().muted).into()), "Any label", "", page.labels.is_empty()).clicked() {
                        page.labels.clear();
                    }
                    for name in labels.keys().chain(page.labels.clone().iter().filter(|name| !labels.contains_key(*name))).filter(|name| name.to_lowercase().contains(query)) {
                        let row = menu_row(ui, name, page.labels.contains(name), |ui| {
                            let at = ui.max_rect();
                            filters::chip(ui, at.left(), at.center().y, name, ink_of(name), f32::INFINITY);
                        });
                        if row.clicked() {
                            filters::flip(&mut page.labels, name);
                        }
                    }
                });
            });

            let face = |login: &String| (login.clone(), people.iter().find(|(who, _)| who == login).map_or_else(|| login_face(login), |(_, face)| face.clone()));
            let mut pieces = match page.people.first() {
                Some(first) if page.people.len() == 1 => worded(vec![Piece::Faces(vec![face(first)])], first),
                Some(_) => vec![Piece::Faces(page.people.iter().take(3).map(face).collect())],
                None => worded(vec![plain(icon::USER)], "Author"),
            };
            more(&mut pieces, page.people.len());
            let button = self.filter_button(ui, Name { label: "Author", hint: "Filter by author", drops: true }, &pieces);
            self.hot.insert("list-people", button.rect);
            egui::Popup::menu(&button).close_behavior(stay).show(|ui| {
                menu_list(ui);
                filters::names(ui, button.id.with("find"), "Search authors", button.clicked(), |ui, query| {
                    if query.is_empty() && menu_choice(ui, Some(ico(icon::USERS).size(15.0).color(p().muted).into()), "Anyone", "", page.people.is_empty()).clicked() {
                        page.people.clear();
                    }
                    let gone: Vec<_> = page.people.iter().filter(|who| !people.iter().any(|(login, _)| login == *who)).map(face).collect();
                    for (login, face) in people.iter().chain(&gone).filter(|(login, _)| login.to_lowercase().contains(query)) {
                        let row = menu_row(ui, login, page.people.contains(login), |ui| {
                            person(ui, login, face.as_deref(), 16.0);
                            filters::words(ui, login);
                        });
                        if row.clicked() {
                            filters::flip(&mut page.people, login);
                        }
                    }
                });
            });

            let picked = page.repo.as_ref().and_then(|repo| homes.iter().find(|(name, ..)| name.eq_ignore_ascii_case(repo)));
            let pieces = match picked {
                Some((_, project, name)) => worded(vec![Piece::Project(Box::new(project.clone()))], name),
                None => worded(vec![plain(icon::STACK)], "Project"),
            };
            let button = self.filter_button(ui, Name { label: "Project", hint: "Filter by project", drops: true }, &pieces);
            self.hot.insert("list-repo", button.rect);
            egui::Popup::menu(&button).close_behavior(stay).show(|ui| {
                menu_list(ui);
                filters::names(ui, button.id.with("find"), "Search projects", button.clicked(), |ui, query| {
                    if query.is_empty() && menu_choice(ui, Some(ico(icon::STACK).size(15.0).color(p().muted).into()), "All projects", "", page.repo.is_none()).clicked() {
                        page.repo = None;
                        ui.close();
                    }
                    for (repo, project, name) in homes.iter().filter(|(repo, _, name)| name.to_lowercase().contains(query) || repo.to_lowercase().contains(query)) {
                        let row = menu_row(ui, name, page.repo.as_ref().is_some_and(|picked| picked.eq_ignore_ascii_case(repo)), |ui| {
                            self.project_badge(ui, project, 16.0, Sense::hover());
                            filters::words(ui, name);
                        });
                        if row.on_hover_text(repo).clicked() {
                            page.repo = Some(repo.clone());
                            ui.close();
                        }
                    }
                });
            });

            let (glyph, ink) = page.view.mark(pull);
            let shown = View::all(pull).iter().find(|(view, _)| *view == page.view).map_or("Open", |(_, name)| name);
            let button = self.filter_button(ui, Name { label: "Status", hint: "Filter by status", drops: true }, &worded(vec![Piece::Icon(glyph, ink)], shown));
            self.hot.insert("list-views", button.rect);
            egui::Popup::menu(&button).show(|ui| {
                menu_list(ui);
                for (view, name) in View::all(pull) {
                    if *view == View::ForYou {
                        ui.separator();
                    }
                    let (glyph, ink) = view.mark(pull);
                    if menu_choice(ui, Some(ico(glyph).size(15.0).color(ink).into()), name, "", page.view == *view).clicked() {
                        page.view = *view;
                    }
                }
            });
            beside = ui.available_width() >= SEARCH;
            if beside {
                search_bar(ui, find, &mut page.query, asks);
            }
        });
        if !beside {
            ui.add_space(8.0);
            search_bar(ui, find, &mut page.query, asks);
        }
        self.lists.pages[usize::from(pull)] = page;
        if refresh {
            self.refresh_list(ui.ctx(), pull, true);
        }
    }

    pub(super) fn list_page(&mut self, ui: &mut Ui, pull: bool) {
        self.refresh_list(ui.ctx(), pull, false);
        let full = ui.available_rect_before_wrap();
        let left = (full.left() + 20.0).max(ui.cursor().left() + sidebar::under_toggle(ui));
        put(ui, left, full.top() + 26.0, cut(ui, if pull { "Pull requests" } else { "Issues" }, medium(14.0), p().text, 200.0));
        let mut body = full.with_min_y(full.top() + 52.0);
        if self.lists.opened.is_some() {
            let wide = body.width() >= SPLIT;
            let pane = if wide { body.with_min_x(body.right() - (body.width() * 0.44).clamp(400.0, 600.0)) } else { body };
            self.list_detail(ui, pane);
            if !self.listing() {
                return;
            }
            if self.lists.opened.is_some() {
                if !wide {
                    return;
                }
                ui.painter().vline(pane.left(), full.top() + 44.0..=full.bottom(), Stroke::new(1.0, p().line));
                body.max.x = pane.left();
            }
        }
        let mut ui = ui.new_child(egui::UiBuilder::new().max_rect(body));
        ui.set_clip_rect(body.intersect(ui.clip_rect()));
        column_in(&mut ui, 0.0, WIDTH, |ui| {
            ui.add_space(8.0);
            self.list_tools(ui, pull);
            ui.add_space(8.0);
        });
        super::thread::page_scroll(&mut ui, ("list", pull), false, |ui| {
            column_in(ui, 0.0, WIDTH, |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                self.list_rows(ui, pull);
                ui.add_space(24.0);
            });
        });
    }

    fn list_detail(&mut self, ui: &mut Ui, pane: egui::Rect) {
        let Some((project, url)) = self.lists.opened.clone() else { return };
        let kept = (self.project.replace(project.clone()), self.thread.take());
        if !self.pull_browser.showing(&project, &url) {
            self.aim_browser(project.clone(), &url);
        }
        let mut ui = ui.new_child(egui::UiBuilder::new().id_salt("list-detail").max_rect(pane.shrink2(egui::vec2(12.0, 0.0))));
        ui.set_clip_rect(pane.intersect(ui.clip_rect()));
        self.repos.unpicked = true;
        self.with_pull_browser(|browser, app| browser.show(&mut ui, app, None, &[], false));
        self.repos.unpicked = false;
        if self.listing() {
            (self.project, self.thread) = kept;
            if !self.pull_browser.showing(&project, &url) {
                self.lists.opened = None;
                ui.ctx().request_repaint();
            }
        }
    }

    fn list_notes(&mut self, ui: &mut Ui, pull: bool) {
        let page = &self.lists.pages[usize::from(pull)];
        let fetch = &page.shelves[page.view.shelf() as usize];
        let mut notes: Vec<String> = fetch.error.iter().map(|why| format!("Could not refresh. {why}")).collect();
        notes.extend(fetch.found.iter().flat_map(|f| f.notes.iter().cloned()));
        let idle = fetch.job.is_none();
        let mut retry = false;
        for note in notes {
            ui.allocate_ui_with_layout(egui::vec2(ui.available_width(), 30.0), Layout::right_to_left(Align::Center), |ui| {
                ui.add_space(PAD);
                retry |= ui.add_enabled(idle, egui::Button::new(RichText::new("Retry").size(12.0).color(p().text)).frame_when_inactive(false)).clicked();
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    ui.add_space(PAD);
                    ui.label(ico(icon::WARNING).size(14.0).color(p().warn));
                    ui.add(egui::Label::new(RichText::new(&note).size(12.0).color(p().muted)).truncate());
                });
            });
        }
        if retry {
            self.refresh_list(ui.ctx(), pull, true);
        }
    }

    fn list_rows(&mut self, ui: &mut Ui, pull: bool) {
        let what = if pull { "pull requests" } else { "issues" };
        let page = &mut self.lists.pages[usize::from(pull)];
        let shelf = page.view.shelf() as usize;
        let Some(found) = page.shelves[shelf].found.take() else {
            let Some(why) = page.shelves[shelf].error.clone().filter(|_| page.shelves[shelf].job.is_none()) else {
                return rows_loading(ui);
            };
            let (mut sign_in, mut again) = (false, false);
            ui.add_space(40.0);
            error_state_with(ui, &format!("Could not load {what}"), &why, |ui| {
                if why == github::SIGNED_OUT {
                    sign_in = ui.add(secondary_button("Sign in from the terminal")).clicked();
                } else {
                    again = icon_pill_button(ui, icon::ARROWS_CLOCKWISE, "Try again", "Try again").clicked();
                }
            });
            if sign_in {
                self.terminal_cmd = Some("gh auth login".into());
                self.show_agents = false;
                self.open_terminal_drawer();
            }
            if again {
                self.refresh_list(ui.ctx(), pull, true);
            }
            return;
        };
        let narrowed = page.view != View::Open || page.repo.is_some() || !page.labels.is_empty() || !page.people.is_empty() || !page.query.trim().is_empty();
        let (terms, sort) = (terms(&page.query), page.sort);
        let mut rows: Vec<&Listed> = found.rows.iter()
            .filter(|row| self.lists.homes.iter().any(|(_, home)| github::same_repo(home, &row.pr.url)))
            .filter(|row| page.repo.as_ref().is_none_or(|repo| repo.eq_ignore_ascii_case(&row.repo)))
            .filter(|row| page.view.keeps(row) && chosen(row, &page.labels, &page.people) && fits(row, &terms))
            .collect();
        rows.sort_by_key(|row| (group_of(row), sort.key(row)));
        let unlisted = found.unlisted;
        let (mut open, mut start) = (None, None);
        if self.lists.homes.is_empty() {
            ui.add_space(40.0);
            empty_state(ui, icon::GITHUB_LOGO, "No GitHub repositories", &format!("Open a project with a GitHub remote to see its {what}."), None);
        } else {
            let marks = self.list_marks(ui, pull);
            let homes = self.list_homes();
            let now = crate::core::unix_now();
            for (at, (glyph, name)) in groups(pull).into_iter().enumerate() {
                let members: Vec<_> = rows.iter().filter(|row| group_of(row) == at).collect();
                if members.is_empty() {
                    continue;
                }
                group_head(ui, glyph, name, members.len());
                for (i, row) in members.iter().enumerate() {
                    let label = row_label(row, now);
                    let selected = self.lists.opened.as_ref().is_some_and(|(_, url)| url.eq_ignore_ascii_case(&row.pr.url));
                    let response = row_of(ui, ROW, &label, selected, 0.0, |_| {});
                    let rect = response.rect;
                    self.hot.entry("list-first").or_insert(rect);
                    let hovered = ui.rect_contains_pointer(rect);
                    let mut shortened = false;
                    if ui.is_rect_visible(rect) {
                        let offers = !pull && hovered;
                        let home = homes.iter().find(|(repo, ..)| repo.eq_ignore_ascii_case(&row.repo));
                        shortened = paint_row(ui, row, home.map(|(_, project, name)| (&mut *self, project, name.as_str())), marks.get(&row.pr.url.to_lowercase()), sort, now, rect, offers);
                        if i + 1 < members.len() {
                            ui.painter().hline(rect.left() + PAD..=rect.right() - PAD, rect.bottom(), Stroke::new(1.0, p().line));
                        }
                        if offers {
                            let at = rect.shrink2(egui::vec2(PAD, 0.0));
                            let mut side = ui.new_child(egui::UiBuilder::new().id_salt(("start", &row.pr.url)).max_rect(at).layout(Layout::right_to_left(Align::Center)));
                            if icon_pill_button(&mut side, icon::PLAY, "Start a thread", "Start a thread").clicked() {
                                start = Some((**row).clone());
                            }
                        }
                    }
                    response.context_menu(|ui| {
                        menu_list(ui);
                        if menu_item(ui, icon::PLAY, "Start a thread", "", p().text).clicked() {
                            start = Some((**row).clone());
                            ui.close();
                        }
                        if menu_item(ui, icon::GITHUB_LOGO, "Open on GitHub", "", p().text).clicked() {
                            ui.ctx().open_url(egui::OpenUrl::new_tab(&row.pr.url));
                            ui.close();
                        }
                        if menu_item(ui, icon::LINK, "Copy link", "", p().text).clicked() {
                            ui.ctx().copy_text(row.pr.url.clone());
                            ui.close();
                        }
                    });
                    let response = if shortened { response.on_hover_text(&label) } else { response };
                    if response.clicked() {
                        open = Some(row.pr.url.clone());
                    }
                }
                ui.add_space(8.0);
            }
            if rows.is_empty() {
                ui.add_space(12.0);
                ui.horizontal(|ui| {
                    ui.add_space(PAD);
                    ui.label(RichText::new(if narrowed { format!("No {what} under these filters.") } else { format!("No open {what}.") }).color(p().muted));
                });
            }
            if unlisted > 0 {
                ui.horizontal(|ui| {
                    ui.add_space(PAD);
                    ui.label(RichText::new(format!("{unlisted} older {what} are only on GitHub.")).size(12.0).color(p().faint));
                });
            }
        }
        self.lists.pages[usize::from(pull)].shelves[shelf].found = Some(found);
        self.list_notes(ui, pull);
        if let Some(url) = open
            && let Some(project) = self.list_home(&url)
        {
            self.lists.opened = Some((project, url));
        }
        if let Some(row) = start
            && let Some(project) = self.list_home(&row.pr.url)
        {
            self.select_project(project);
            self.start_from(ui.ctx(), Entry { pull, number: row.pr.number, title: row.pr.title, tag: String::new(), url: row.pr.url });
        }
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::git::{Check, Pr};

    fn row(number: u64, pull: bool) -> Listed {
        let url = format!("https://github.com/acme/web/{}/{number}", if pull { "pull" } else { "issues" });
        Listed {
            pull,
            pr: Pr { number, title: format!("Change {number}"), url, state: "OPEN".into(), base: "main".into(), head: "abc".into(), clear: true, ..Default::default() },
            repo: "acme/web".into(),
            author: "hubot".into(),
            labels: vec![("good first issue".into(), [1, 2, 3])],
            ..Default::default()
        }
    }

    #[test]
    fn a_search_reads_words_labels_and_quotes() {
        let row = row(42, true);
        for hit in ["", "change", "#42", "acme hubot", "label:first", "label:\"good first issue\"", "label:", "AUTHOR:Hub", "repo:web change"] {
            assert!(fits(&row, &terms(hit)), "{hit}");
        }
        for miss in ["label:bug", "change author:octocat", "\"good issue\""] {
            assert!(!fits(&row, &terms(miss)), "{miss}");
        }
    }

    #[test]
    fn a_pull_request_shows_the_one_state_that_matters_most() {
        let check = |state| Check { name: "ci".into(), state, link: String::new() };
        let word = |row: &Listed| standing(row).map(|(.., word)| word);
        let mut one = row(1, true);
        assert_eq!(word(&one), Some("Ready to merge"));
        one.pr.clear = false;
        assert_eq!(word(&one), None);
        one.pr.checks = vec![check(CheckState::Passed)];
        assert_eq!(word(&one), Some("Checks passing"));
        one.asked = true;
        assert_eq!(word(&one), Some("Your review"));
        one.pr.checks = vec![check(CheckState::Pending)];
        assert_eq!(word(&one), Some("Checks running"));
        one.pr.checks = vec![check(CheckState::Failed)];
        assert_eq!(word(&one), Some("Checks failing"));
        one.pr.draft = true;
        assert_eq!(word(&one), Some("Draft"));
        one.pr.conflicting = true;
        assert_eq!(word(&one), Some("Conflicts"));
        one.pr.state = "MERGED".into();
        assert_eq!((word(&one), state_icon(&one).2), (None, "Merged"));
    }

    pub(in crate::ui) fn seeded(dir: &crate::core::tests::TestDir) -> (App, String) {
        let store = crate::store::Store::open(dir.0.clone());
        let lock = store.lock().unwrap();
        let mut app = App::new(Core::new(store, || {}), lock, Default::default());
        let project = app.core.open_project(&dir.0.to_string_lossy());
        app.lists.homes = vec![(project.clone(), "https://github.com/acme/web".into())];
        let projects = vec![(project.clone(), app.core.lock().project(&project).unwrap().path.clone())];
        for pull in [false, true] {
            let found = Found { rows: vec![row(7, pull)], ..Default::default() };
            app.lists.pages[usize::from(pull)].shelves[0] = Fetch { projects: projects.clone(), at: Some(Instant::now()), found: Some(found), ..Default::default() };
        }
        (app, project)
    }

    #[test]
    fn a_search_finds_open_rows_of_open_projects_only() {
        let dir = crate::core::tests::TestDir::new();
        let (mut app, _project) = seeded(&dir);
        let mut other = row(8, true);
        other.pr.url = "https://github.com/acme/closed/pull/8".into();
        app.lists.pages[1].shelves[0].found.as_mut().unwrap().rows.push(other);
        let numbers = |app: &App, pull, query: &str| app.find_open(pull, query).iter().map(|row| row.pr.number).collect::<Vec<_>>();
        assert_eq!(numbers(&app, true, "change"), [7]);
        assert_eq!(numbers(&app, false, "#7"), [7]);
        assert!(numbers(&app, true, "  ").is_empty());
        app.lists.pages[1].view = View::Merged;
        assert_eq!(numbers(&app, true, "change"), [7]);
        let ctx = egui::Context::default();
        assert_eq!(app.refresh_open(&ctx), 0);
        assert!(app.lists.pages.iter().all(|page| page.shelves.iter().all(|fetch| fetch.job.is_none())));
    }

    #[test]
    fn a_refresh_asked_for_during_a_read_is_still_due_after_it() {
        let dir = crate::core::tests::TestDir::new();
        let (mut app, _project) = seeded(&dir);
        for asked in [false, true] {
            let fetch = &mut app.lists.pages[1].shelves[0];
            fetch.at = Some(Instant::now());
            fetch.job = Some(std::sync::Arc::new(std::sync::Mutex::new(Some((vec![], Ok(Found::default()))))));
            if asked {
                app.relist_pulls();
            }
            app.refresh_shelf(&egui::Context::default(), true, Shelf::Merged, false);
            let fetch = &app.lists.pages[1].shelves[0];
            assert!(fetch.job.is_none());
            assert_eq!(fetch.at.is_none(), asked);
        }
    }

    #[test]
    fn a_row_opens_beside_the_list_and_the_thread_underneath_stays() {
        let dir = crate::core::tests::TestDir::new();
        let (mut app, project) = seeded(&dir);
        let thread = app.core.new_thread(&project, Provider::Claude, "default", None);
        app.open_thread(project.clone(), thread.clone());
        let ctx = egui::Context::default();
        crate::theme::install(&ctx);
        let frame = |app: &mut App, events: Vec<egui::Event>| {
            let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1100.0, 800.0))), focused: true, events, ..Default::default() };
            let mut out = ctx.run_ui(input, |ui| {
                if app.listing() {
                    app.list_page(ui, app.overview == Overview::Pulls);
                }
                app.navigate(ui.ctx(), egui::Rect::ZERO);
            });
            out.textures_delta.clear();
        };
        frame(&mut app, vec![]);
        for page in [Overview::Pulls, Overview::Issues] {
            app.toggle_overview(page);
            app.hot.clear();
            frame(&mut app, vec![]);
            let at = app.hot["list-first"].left_center() + egui::vec2(60.0, 0.0);
            let button = |pressed| egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
            frame(&mut app, vec![egui::Event::PointerMoved(at)]);
            frame(&mut app, vec![button(true)]);
            frame(&mut app, vec![button(false)]);
            assert!(app.lists.opened.as_ref().is_some_and(|(_, url)| url.ends_with("/7")), "{page:?}");
            app.lists.opened = None;
            frame(&mut app, vec![egui::Event::PointerGone]);
        }
        assert_eq!((app.project.as_ref(), app.thread.as_ref()), (Some(&project), Some(&thread)));
        app.go_back(true);
        assert!(app.on_page(Overview::Issues) && app.lists.opened.is_some());
        app.navigate(&ctx, egui::Rect::ZERO);
        app.go_back(true);
        assert!(app.on_page(Overview::Issues) && app.lists.opened.is_none());
        app.toggle_overview(Overview::Issues);
        assert!(!app.show_agents && app.thread.as_ref() == Some(&thread));
    }
}
