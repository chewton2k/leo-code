use super::carry::{self, Held};
use super::*;

pub(super) const FILTER: &str = "sidebar-filter";
pub(super) const SETTLED: &str = "sidebar-settled";
const SNOOZED: &str = "sidebar-snoozed";
const RENAME: &str = "sidebar-rename";
pub(super) const DELETE: &str = "sidebar-delete";
const PROJECT_RENAME: &str = "sidebar-project-rename";
const FOLDER_RENAME: &str = "sidebar-folder-rename";
pub(super) const REMOVE: &str = "sidebar-remove-project";
pub(super) const FILTER_EDIT: &str = "sidebar-filter-edit";
/// Below this height the menu scrolls with the threads and usage takes one line, or no thread would fit.
const SHORT_WINDOW: f32 = 640.0;
const HANGS: f32 = 24.0;

pub(super) fn hanging(ui: &mut Ui, rows: impl FnOnce(&mut Ui)) {
    let rect = Frame::new().inner_margin(Margin { left: HANGS as i8, ..Margin::ZERO }).show(ui, rows).response.rect;
    ui.painter().vline(rect.left() + HANGS - 7.0, rect.y_range(), Stroke::new(1.0, p().line));
}

const SETTLED_HEIGHT: f32 = 34.0;

pub(super) struct SidebarList {
    revision: u64,
    pub(super) projects: Vec<Project>,
    none: Project,
    pub(super) threads: Vec<Thread>,
    pub(super) folders: Vec<Folder>,
    index: HashMap<String, usize>,
    settled: Vec<usize>,
    snoozed: Vec<usize>,
    agents: HashMap<String, (usize, usize)>,
}

impl SidebarList {
    pub(super) fn main_of<'a>(&'a self, id: &'a str) -> &'a str {
        let find = |id: &str| self.projects.iter().find(|p| p.id == id);
        let parent = find(id).and_then(|p| p.parent.as_deref()).and_then(find);
        parent.filter(|main| main.holds_repos && !main.archived).map_or(id, |main| &main.id)
    }

    pub(super) fn get(&self, id: &str) -> Option<&Thread> {
        self.index.get(id).map(|&at| &self.threads[at])
    }

    fn folder_of(&self, t: &Thread) -> Option<&Folder> {
        self.folders.iter().find(|f| t.folder.as_ref() == Some(&f.id) && f.project == t.project)
    }

    pub(super) fn home(&self, t: &Thread) -> Option<&Folder> {
        self.folder_of(t).filter(|_| !t.pinned || t.snooze.is_some())
    }

    fn lead<'a>(&'a self, id: &str) -> Option<&'a Thread> {
        std::iter::successors(self.get(id), |t| self.get(t.parent.as_deref()?)).last()
    }

    pub(super) fn agents(&self, lead: &str) -> (usize, usize) {
        self.agents.get(lead).copied().unwrap_or_default()
    }

    pub(super) fn settled(&self) -> impl Iterator<Item = &Thread> {
        self.settled.iter().map(|&i| &self.threads[i])
    }

    fn snoozed(&self) -> impl Iterator<Item = &Thread> {
        self.snoozed.iter().map(|&i| &self.threads[i])
    }

    fn asleep(&self, t: &Thread) -> bool {
        std::iter::successors(Some(t), |x| self.get(x.parent.as_deref()?)).any(|x| x.snooze.is_some())
    }

    pub(super) fn captains(&self) -> Vec<&Thread> {
        let mut captains: Vec<&Thread> = self.threads.iter().filter(|t| standing(t) && !t.archived).collect();
        captains.sort_by_key(|t| !t.captain.as_ref().is_some_and(|c| c.chief));
        captains
    }
}

fn standing(t: &Thread) -> bool {
    t.captain.as_ref().is_some_and(|c| c.home.is_none())
}

struct Group<'a> {
    folder: &'a Folder,
    open: bool,
    all: Vec<&'a Thread>,
    rows: Vec<&'a Thread>,
}

pub(super) struct Section<'a> {
    pub(super) project: &'a Project,
    inside: bool,
    folded: bool,
    had_threads: bool,
    pinned: Vec<&'a Thread>,
    folders: Vec<Group<'a>>,
    loose: Vec<&'a Thread>,
    repos: Vec<Section<'a>>,
}

impl<'a> Section<'a> {
    pub(super) fn threads(&self) -> Vec<&'a Thread> {
        self.pinned.iter().chain(self.folders.iter().flat_map(|g| &g.rows)).chain(&self.loose).copied().collect()
    }
}

pub(super) struct Sections<'a> {
    pub(super) list: Vec<Section<'a>>,
    matches: usize,
}

impl<'a> Sections<'a> {
    fn open(&self) -> Vec<&'a Thread> {
        let parts = self.list.iter().filter(|s| !s.folded).flat_map(|s| std::iter::once(s).chain(s.repos.iter().filter(|repo| !repo.folded)));
        parts.flat_map(Section::threads).collect()
    }

    pub(super) fn of(&self, project: &str) -> Option<&Section<'a>> {
        self.list.iter().flat_map(|s| std::iter::once(s).chain(&s.repos)).find(|s| s.project.id == project)
    }
}

#[derive(Default)]
pub(super) struct Jump {
    rows: Vec<String>,
    since: Option<f64>,
    shown: bool,
}

const JUMP_AFTER: f64 = 0.3;

type Slot = Arc<Mutex<Option<Result<(), String>>>>;
type Run = Arc<dyn Fn(bool) -> Result<(), String> + Send + Sync>;

#[derive(Clone)]
enum Phase {
    Ask,
    Working(Slot, bool),
    Refused(String),
}

fn dismiss_guarded_modal(ctx: &egui::Context, id: egui::Id) -> bool {
    ctx.data_mut(|data| {
        if data.get_temp::<String>(id).is_none() {
            return false;
        }
        let phase = id.with("phase");
        if !matches!(data.get_temp::<Phase>(phase), Some(Phase::Working(..))) {
            data.remove::<Phase>(phase);
            data.remove::<String>(id);
        }
        true
    })
}

/// Confirm, run the git-backed check off the UI thread, and offer "Delete anyway" if it refuses.
/// None while open, Some(true) once done, Some(false) when cancelled.
fn guarded_modal(ctx: &egui::Context, id: egui::Id, title: &str, body: &str, verb: &str, enabled: bool, run: Run) -> Option<bool> {
    let key = id.with("phase");
    let mut phase = ctx.data(|data| data.get_temp::<Phase>(key)).unwrap_or(Phase::Ask);
    let landed = match &phase {
        Phase::Working(slot, anyway) => slot.lock().unwrap().take().map(|res| (res, *anyway)),
        _ => None,
    };
    let mut outcome = None;
    match landed {
        Some((Err(reason), false)) => phase = Phase::Refused(reason),
        Some(_) => outcome = Some(true),
        None => {}
    }
    if outcome.is_none() {
        let working = matches!(phase, Phase::Working(..));
        let shown = id.with("shown");
        let frame = ctx.cumulative_frame_nr();
        let was_open = ctx.data(|data| data.get_temp::<u64>(shown)).is_some_and(|last| last + 1 == frame);
        if enabled {
            ctx.data_mut(|data| data.insert_temp(shown, frame));
        }
        if !was_open && let Some(focused) = ctx.memory(|m| m.focused()) {
            ctx.memory_mut(|m| m.surrender_focus(focused));
        }
        let modal = dialog(ctx, id).show(ctx, |ui| {
            ui.set_width((ctx.content_rect().width() - 64.0).clamp(220.0, 380.0));
            ui.spacing_mut().item_spacing.y = 10.0;
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                ui.label(ico(icon::TRASH).size(16.0).color(p().bad));
                ui.add(egui::Label::new(RichText::new(title).font(medium(16.0)).color(p().text)).wrap());
            });
            let body = match &phase {
                Phase::Ask => body.to_string(),
                Phase::Working(_, anyway) => if *anyway { "Deleting…" } else { "Checking…" }.to_string(),
                Phase::Refused(reason) => format!("{reason}. Delete anyway? This removes the worktree and its uncommitted or unmerged work. The project folder stays."),
            };
            ui.add(egui::Label::new(RichText::new(body).color(p().muted)).wrap());
            if working {
                return (false, false);
            }
            let asking = matches!(phase, Phase::Ask);
            let enter = enabled && asking && was_open && ctx.memory(|m| m.focused()).is_none() && ctx.input_mut(|i| {
                let fresh = i.events.iter().any(|e| matches!(e, egui::Event::Key { key: Key::Enter, pressed: true, repeat: false, .. }));
                fresh && i.consume_key(egui::Modifiers::NONE, Key::Enter)
            });
            ui.add_space(6.0);
            ui.allocate_ui_with_layout(egui::vec2(ui.available_width(), 34.0), Layout::right_to_left(Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                let (label, key) = if asking { (verb, "↵") } else { ("Delete anyway", "") };
                let go = ui.add_enabled_ui(enabled, |ui| dialog_button(ui, label, key, true)).inner.clicked() || enter;
                let cancel = dialog_button(ui, "Cancel", "esc", false).clicked();
                (cancel, go)
            })
            .inner
        });
        let (cancel, go) = modal.inner;
        if go {
            let (slot, anyway) = (Slot::default(), matches!(phase, Phase::Refused(_)));
            let (s, ctx) = (slot.clone(), ctx.clone());
            std::thread::spawn(move || {
                *s.lock().unwrap() = Some(run(anyway));
                ctx.request_repaint();
            });
            phase = Phase::Working(slot, anyway);
        } else if cancel || (!working && modal.should_close()) {
            outcome = Some(false);
        }
    }
    ctx.data_mut(|data| match outcome {
        Some(_) => {
            data.remove::<Phase>(key);
        }
        None => {
            data.insert_temp(key, phase);
        }
    });
    outcome
}

pub(super) fn toggle_x(ui: &Ui) -> f32 {
    let full = ui.input(|i| i.viewport().fullscreen.unwrap_or(false));
    if full || !cfg!(target_os = "macos") { 8.0 + BAR_CELL / 2.0 - 12.0 } else { 84.0 / ui.ctx().zoom_factor().min(1.0) }
}

pub(super) fn under_toggle(ui: &Ui) -> f32 {
    (toggle_x(ui) + 34.0 - ui.cursor().left()).max(0.0)
}

impl App {
    pub(super) fn removal_modal(&mut self, ctx: &egui::Context) {
        let id = egui::Id::new(REMOVE);
        let Some(project) = ctx.data(|data| data.get_temp::<String>(id)) else { return };
        let found = {
            let st = self.core.lock();
            let repos: Vec<&Project> = st.repos(&project).collect();
            let count = st.threads.iter().filter(|t| t.project == project || repos.iter().any(|p| p.id == t.project)).count();
            let inside = match repos.len() {
                0 => String::new(),
                1..=3 => format!(" This includes {}.", repos.iter().map(|p| p.name.as_str()).collect::<Vec<_>>().join(", ")),
                n => format!(" This includes the {n} repos inside it."),
            };
            st.project(&project).map(|p| (p.name.clone(), count, inside))
        };
        let Some((name, count, inside)) = found else {
            ctx.data_mut(|data| data.remove::<String>(id));
            ctx.data_mut(|data| data.remove::<Phase>(id.with("phase")));
            return self.forget(Some(&project));
        };
        let (core, pid) = (self.core.clone(), project.clone());
        let run: Run = Arc::new(move |anyway| if anyway { core.remove_project_anyway(&pid); Ok(()) } else { core.remove_project(&pid) });
        let history = match count {
            0 => "Its schedules and saved memory".into(),
            1 => "Its thread, schedules, and saved memory".into(),
            n => format!("Its {n} threads, schedules, and saved memory"),
        };
        let title = format!("Remove “{name}” from Leo?");
        let body = format!("{history} are removed from Leo.{inside} The folder on disk stays.");
        if let Some(done) = guarded_modal(ctx, id, &title, &body, "Remove", true, run) {
            ctx.data_mut(|data| data.remove::<String>(id));
            if done {
                self.forget(Some(&project));
            }
        }
    }

    /// Drop a selection that a delete just removed.
    fn forget(&mut self, project: Option<&str>) {
        if self.thread.as_ref().is_some_and(|selected| self.core.lock().thread(selected).is_none()) {
            self.thread = None;
        }
        let gone = self.project.as_deref().is_some_and(|open| self.core.lock().project(open).is_none());
        if gone || project.is_some() && self.project.as_deref() == project {
            self.project = None;
        }
    }
}

pub(super) fn matching_threads<'a>(threads: &[&'a Thread], projects: &[Project], query: &str) -> HashSet<&'a str> {
    let query = query.to_lowercase();
    if query.is_empty() {
        return threads.iter().map(|t| t.id.as_str()).collect();
    }
    let by_id: HashMap<&str, &Thread> = threads.iter().map(|t| (t.id.as_str(), *t)).collect();
    let hit = |p: &Project| p.name.to_lowercase().contains(&query);
    let named: HashSet<&str> = projects.iter()
        .filter(|p| hit(p) || p.parent.as_ref().is_some_and(|main| projects.iter().any(|m| m.id == *main && hit(m))))
        .map(|p| p.id.as_str()).collect();
    let mut visible = HashSet::new();
    for t in threads.iter().copied().filter(|t| named.contains(t.project.as_str()) || t.title.to_lowercase().contains(&query)) {
        let mut ancestor = Some(t);
        while let Some(thread) = ancestor.filter(|thread| visible.insert(thread.id.as_str())) {
            ancestor = thread.parent.as_deref().and_then(|id| by_id.get(id).copied());
        }
    }
    visible
}

/// (working, waiting for the person) among every agent below each lead; leads with neither are left out.
pub(super) fn agent_counts(threads: &[Thread]) -> HashMap<&str, (usize, usize)> {
    let parents: HashMap<&str, Option<&str>> = threads.iter().map(|t| (t.id.as_str(), t.parent.as_deref())).collect();
    let mut counts: HashMap<&str, (usize, usize)> = HashMap::new();
    for t in threads.iter().filter(|t| t.busy()) {
        let needs = t.status == Status::WaitingApproval;
        let mut lead = t.parent.as_deref();
        for _ in 0..threads.len() {
            let Some(id) = lead else { break };
            let (running, waiting) = counts.entry(id).or_default();
            *running += usize::from(!needs);
            *waiting += usize::from(needs);
            lead = parents.get(id).copied().flatten();
        }
    }
    counts
}

fn pair_ids(t: &Thread, all: &[Thread]) -> Vec<String> {
    all.iter().filter(|other| other.id == t.id || (t.pair.is_some() && other.pair == t.pair)).map(|other| other.id.clone()).collect()
}

pub(super) fn arrange(leads: Vec<&Thread>, sort: SidebarSort, needs_you: impl Fn(&Thread) -> bool, unread: impl Fn(&Thread) -> bool) -> Vec<&Thread> {
    let mut sorted = leads.clone();
    match sort {
        SidebarSort::Created => {}
        SidebarSort::Manual => sorted.sort_by_key(|t| t.place),
        SidebarSort::Recent => sorted.sort_by_key(|t| std::cmp::Reverse(if t.busy() { i64::MAX } else { t.last_active })),
        SidebarSort::Alphabetical => sorted.sort_by_cached_key(|t| t.title.to_lowercase()),
        SidebarSort::Status => sorted.sort_by_key(|t| match t.status {
            Status::WaitingApproval => 0,
            _ if needs_you(t) => 0,
            Status::Failed => 1,
            Status::Running | Status::Stopping => 2,
            _ if unread(t) => 3,
            _ => 4,
        }),
    }
    sorted.sort_by_key(|t| !t.pinned);
    let mut out: Vec<&Thread> = Vec::with_capacity(sorted.len());
    for t in sorted {
        if t.pair.is_none() {
            out.push(t);
        } else if !out.iter().any(|seen| seen.id == t.id) {
            out.extend(leads.iter().rev().copied().filter(|other| other.pair == t.pair && other.pinned == t.pinned));
        }
    }
    out
}

pub(super) fn settled_order(mut leads: Vec<&Thread>) -> Vec<&Thread> {
    leads.sort_by_key(|t| std::cmp::Reverse(t.last_active));
    arrange(leads, SidebarSort::Created, |_| false, |_| false)
}

pub(super) fn worktree_branch(st: &State, t: &Thread) -> Option<String> {
    t.cwd.as_deref().filter(|cwd| cwd.contains("/.leo/worktrees/")).map(|cwd| st.branch_of(cwd))
}

pub(super) fn working_time(elapsed: Duration) -> (String, Duration) {
    let secs = elapsed.as_secs();
    let (unit, suffix) = match secs {
        0..60 => (1, "s"),
        60..3600 => (60, "m"),
        3600..86400 => (3600, "h"),
        _ => (86400, "d"),
    };
    (format!("{}{}", secs / unit, suffix), Duration::from_secs(secs - secs % unit + unit) - elapsed)
}

pub(super) fn row_pull(t: &Thread, seen: Option<(u64, Option<bool>)>) -> Option<(u64, bool)> {
    let from = t.harness.from.as_ref().and_then(|from| from.pull).unwrap_or_default();
    let number = [t.harness.pull.number, from, t.settled_pull, seen.map_or(0, |p| p.0)].into_iter().find(|n| *n > 0)?;
    if let Some((_, merged)) = seen.filter(|p| p.0 == number) {
        return merged.map(|merged| (number, merged));
    }
    if number == t.settled_pull {
        return t.merged.then_some((number, true));
    }
    Some((number, false))
}

pub(super) const CARD_ROW: f32 = 40.0;
pub(super) const BAR: f32 = 48.0;
const BAR_CELL: f32 = 36.0;

pub(super) struct CardText<'a> {
    pub(super) status: Option<(String, Color32)>,
    pub(super) mac: Option<&'a str>,
    pub(super) branch: Option<&'a str>,
}

pub(super) fn thread_card(ui: &mut Ui, face: &(String, String), provider: Provider, text: CardText<'_>, first: impl FnOnce(&mut Ui), end: impl FnOnce(&mut Ui)) {
    let inner = ui.max_rect();
    let left = inner.left() + 32.0;
    let middle = inner.center().y + 1.0;
    let line = |ui: &mut Ui, top: f32, height: f32| {
        let rect = egui::Rect::from_min_max(egui::pos2(left, top), egui::pos2(inner.right(), top + height));
        let mut row = ui.new_child(egui::UiBuilder::new().max_rect(rect).layout(Layout::right_to_left(Align::Center)));
        row.spacing_mut().item_spacing.x = 8.0;
        row.spacing_mut().interact_size.y = height;
        row
    };
    let art = egui::Rect::from_min_size(egui::pos2(inner.left(), inner.top() + 6.0), egui::vec2(28.0, 20.0));
    agent_mark(&mut ui.new_child(egui::UiBuilder::new().max_rect(art)), face, provider, None);
    first(&mut line(ui, middle - 18.0, 18.0));
    let ui = &mut line(ui, middle, 15.0);
    end(ui);
    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
        if let Some((word, color)) = &text.status {
            ui.add(egui::Label::new(RichText::new(word).size(11.5).color(*color)).truncate().selectable(false));
        }
        for (glyph, words) in [(icon::LAPTOP, text.mac), (icon::GIT_BRANCH, text.branch)] {
            let Some(words) = words.filter(|_| ui.available_width() > 44.0) else { continue };
            ui.spacing_mut().item_spacing.x = 4.0;
            ui.label(ico(glyph).size(11.0).color(p().faint));
            ui.add(egui::Label::new(RichText::new(words).size(11.5).color(p().faint)).truncate().show_tooltip_when_elided(false).selectable(false));
        }
    });
}

fn bar_cell(ui: &mut Ui, name: &str, on: bool) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(egui::Vec2::splat(BAR_CELL), Sense::click());
    resp.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::Button, true, on, name));
    let hover = motion_linear(ui.ctx(), resp.id.with("hov"), resp.hovered(), FAST);
    ui.painter().rect_filled(rect, 9, if on { p().soft() } else { p().wash.gamma_multiply(hover) });
    if resp.has_focus() {
        ui.painter().rect_stroke(rect, 9, Stroke::new(2.0, p().text), egui::StrokeKind::Inside);
    }
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

fn glide(ui: &mut Ui, id: &str, held: bool, cell: impl FnOnce(&mut Ui) -> egui::Response) -> egui::Response {
    let place = ui.cursor().min;
    let origin = ui.min_rect().top();
    let key = egui::Id::new(("bar-place", id));
    let y = match ui.input(|i| i.pointer.interact_pos()).filter(|_| held) {
        Some(at) => {
            ui.data_mut(|d| d.insert_temp(key, at.y - BAR_CELL / 2.0 - origin));
            place.y
        }
        None => motion_to(ui.ctx(), key, place.y - origin, 18.0) + origin,
    };
    let size = egui::Vec2::splat(BAR_CELL);
    ui.allocate_exact_size(size, Sense::hover());
    cell(&mut ui.new_child(egui::UiBuilder::new().id_salt(id).max_rect(egui::Rect::from_min_size(egui::pos2(place.x, y), size))))
}

fn bar_dot(ui: &Ui, cell: egui::Rect, news: News) {
    let Some(color) = news.color() else { return };
    let at = cell.right_top() + egui::vec2(-7.0, 7.0);
    ui.painter().circle_filled(at, 6.0, p().ground);
    ui.painter().circle_filled(at, 4.0, color);
}

#[derive(Clone, Copy, Debug, Default, PartialEq, PartialOrd)]
enum News {
    #[default]
    None,
    Unread,
    Working,
    NeedsYou,
}

impl News {
    fn color(self) -> Option<Color32> {
        match self {
            Self::None => None,
            Self::Unread => Some(p().text),
            Self::Working => Some(p().running),
            Self::NeedsYou => Some(p().warn),
        }
    }

    fn words(self) -> &'static str {
        match self {
            Self::None => "",
            Self::Unread => " · Unread",
            Self::Working => " · Working",
            Self::NeedsYou => " · Needs you",
        }
    }
}

fn start_rename(ctx: &egui::Context, key: &str, id: &str, name: String) {
    let rename = egui::Id::new(key);
    let mut field = egui::text_edit::TextEditState::default();
    let all = egui::text::CCursorRange::two(egui::text::CCursor::new(0), egui::text::CCursor::new(name.chars().count()));
    field.cursor.set_char_range(Some(all));
    field.store(ctx, rename.with(id));
    ctx.data_mut(|data| data.insert_temp(rename, (id.to_string(), name)));
    ctx.memory_mut(|memory| memory.request_focus(rename.with(id)));
}

fn rename_field(ui: &mut Ui, id: egui::Id, name: &mut String, font: egui::FontId, ink: Color32, height: f32) -> egui::Response {
    let slot = ui.painter().add(egui::Shape::Noop);
    let width = (ui.available_width() - 6.0).max(24.0);
    let edit = ui.add(egui::TextEdit::singleline(name).id(id).font(font).text_color(ink).frame(Frame::NONE).margin(Margin::ZERO).desired_width(width));
    let around = egui::Rect::from_center_size(edit.rect.center(), egui::vec2(edit.rect.width() + 12.0, (height - 4.0).min(28.0)));
    ui.painter().set(slot, egui::Shape::Rect(egui::epaint::RectShape::new(around, 7, p().page, Stroke::new(1.0, p().faint), egui::StrokeKind::Inside)));
    edit
}

fn row_button(ui: &mut Ui, glyph: &str, name: &str) -> egui::Response {
    let (rect, button) = ui.allocate_exact_size(egui::vec2(22.0, 22.0), Sense::click());
    button.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, name));
    let lit = button.hovered() || button.has_focus();
    if button.has_focus() {
        ui.painter().rect_stroke(rect, 6, Stroke::new(1.5, p().text), egui::StrokeKind::Inside);
    }
    ui.painter().text(rect.center(), egui::Align2::CENTER_CENTER, glyph, icon_font(15.0), if lit { p().text } else { p().muted });
    button.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(name)
}

fn sidebar_divider(ui: &mut Ui) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 8.0), Sense::hover());
    ui.painter().hline(rect.shrink2(egui::vec2(8.0, 0.0)).x_range(), rect.center().y, Stroke::new(1.0, p().line));
}

impl App {
    pub(super) fn sidebar_wants_escape(&self, ctx: &egui::Context) -> bool {
        ctx.data(|data| {
            data.get_temp::<String>(egui::Id::new(DELETE)).is_some()
                || data.get_temp::<String>(egui::Id::new(REMOVE)).is_some()
                || data.get_temp::<(String, String)>(egui::Id::new(RENAME)).is_some()
                || data.get_temp::<(String, String)>(egui::Id::new(PROJECT_RENAME)).is_some()
                || data.get_temp::<(String, String)>(egui::Id::new(FOLDER_RENAME)).is_some()
                || data.get_temp::<String>(egui::Id::new(FILTER)).is_some_and(|filter| !filter.is_empty())
        }) || ctx.memory(|memory| memory.has_focus(egui::Id::new(FILTER_EDIT)))
    }

    pub(super) fn sidebar_toggle(&mut self, root: &Ui) {
        let at = egui::pos2(toggle_x(root), 14.0);
        egui::Area::new(egui::Id::new("sidebar-toggle")).fixed_pos(at).show(root.ctx(), |ui| {
            let (rect, r) = ui.allocate_exact_size(egui::vec2(24.0, 24.0), Sense::click());
            let color = if r.hovered() { p().text } else { p().muted };
            ui.put(rect, egui::Label::new(ico(icon::SIDEBAR_SIMPLE).color(color)).selectable(false));
            self.hot.insert("sidebar-toggle", rect);
            let verb = if self.sidebar_hidden { "Show" } else { "Hide" };
            if r.on_hover_text(format!("{verb} sidebar")).clicked() {
                self.sidebar_hidden = !self.sidebar_hidden;
            }
        });
    }

    pub(super) fn sidebar_list(&mut self) -> Arc<SidebarList> {
        if let Some(list) = self.listed.as_ref().filter(|list| list.revision == self.core.revision()) {
            return list.clone();
        }
        let list = {
            let st = self.core.lock();
            let threads: Vec<Thread> = st.threads.iter().map(|t| {
                let mut summary = t.list_entry();
                // The sidebar needs to know whether an answer exists without copying its text.
                summary.final_text = t.final_text.as_ref().map(|_| String::new());
                summary
            }).collect();
            let index: HashMap<_, _> = threads.iter().enumerate().map(|(at, t)| (t.id.clone(), at)).collect();
            let agents = agent_counts(&threads).into_iter().map(|(id, counts)| (id.to_string(), counts)).collect();
            let lead = |t: &&Thread| {
                !t.archived && t.parent.is_none() && !t.is_side_chat() && !State::is_captain_lead(t) && !(t.project.is_empty() && t.walled)
                    && st.place(t).is_some_and(|(_, closed)| !closed)
            };
            let settled = settled_order(threads.iter().filter(|t| t.settled && lead(t)).collect()).iter().map(|t| index[&t.id]).collect();
            let mut snoozed: Vec<&Thread> = threads.iter().filter(|t| !t.settled && t.snooze.is_some() && lead(t)).collect();
            snoozed.sort_by_key(|t| (t.snooze.map(|s| s.until), t.pair.clone()));
            let snoozed = snoozed.iter().map(|t| index[&t.id]).collect();
            Arc::new(SidebarList { revision: self.core.revision(), projects: st.projects.clone(), none: Project::none(), folders: st.folders.clone(), threads, index, agents, settled, snoozed })
        };
        self.listed = Some(list.clone());
        list
    }

    pub(super) fn thread_unread(&self, t: &Thread) -> bool {
        t.unread || (!t.busy() && t.status != Status::Cancelled && t.turn > self.seen_turn.get(&t.id).copied().unwrap_or_default().max(t.read_turn))
    }

    pub(super) fn jump_keys(&mut self, ctx: &egui::Context) {
        let blocked = ctx.memory(|m| m.top_modal_layer().is_some_and(|top| top.id != egui::Id::new("settings")))
            || (self.recording.is_some() || self.anywhere.recording.is_some()) && self.records_shortcuts()
            || self.show_shortcuts || self.palette.is_some() || self.import.is_some() || self.issues.is_some()
            || egui::Popup::is_any_open(ctx) || composer::menu_open(ctx);
        if blocked || !ctx.input(|i| i.focused) {
            (self.jump.since, self.jump.shown) = (None, false);
            return;
        }
        let bare = |m: egui::Modifiers| m.command && !m.shift && !m.alt && !(m.ctrl && cfg!(target_os = "macos"));
        let (now, held, digit, other) = ctx.input_mut(|i| {
            let mut digit = None;
            i.events.retain(|event| {
                let egui::Event::Key { key, pressed: true, repeat, modifiers, .. } = event else { return true };
                let Some(at) = picker::KEYS.iter().position(|k| k == key).filter(|_| bare(*modifiers)) else { return true };
                if !repeat {
                    digit = Some(at);
                }
                false
            });
            let other = i.events.iter().any(|event| matches!(event, egui::Event::Key { pressed: true, .. }));
            (i.time, bare(i.modifiers), digit, other)
        });
        if let Some(at) = digit {
            if self.sidebar_hidden && self.jump.rows.is_empty() {
                let list = self.sidebar_list();
                let folded = self.core.lock().folded.clone();
                self.jump.rows = self.rows(&list, self.bar.as_deref(), "", &folded).open().iter().take(9).map(|t| t.id.clone()).collect();
            }
            if let Some(id) = self.jump.rows.get(at).cloned() {
                self.reveal_thread(id);
            }
        }
        if !held {
            (self.jump.since, self.jump.shown) = (None, false);
            return;
        }
        let since = self.jump.since.filter(|_| !other).unwrap_or(now);
        let left = JUMP_AFTER - (now - since);
        (self.jump.since, self.jump.shown) = (Some(since), left <= 0.0);
        if left > 0.0 {
            ctx.request_repaint_after(Duration::from_secs_f64(left));
        }
    }

    fn view_menu(&mut self, ui: &mut Ui) {
        let button = ui.add(egui::Button::new(ico(icon::SLIDERS_HORIZONTAL).color(p().muted)).frame_when_inactive(false).min_size(egui::vec2(28.0, 32.0)));
        button.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, "Sort and display"));
        let button = button.on_hover_text("Sort and display");
        self.hot.insert("sidebar-view", button.rect);
        egui::Popup::menu(&button).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside).show(|ui| {
            menu_list(ui);
            ui.set_width(212.0);
            let saved = self.core.lock().settings.clone();
            let mut next = saved.clone();
            menu_heading(ui, "Sort threads by");
            for (sort, glyph, label) in [
                (SidebarSort::Recent, icon::CLOCK, "Recent activity"),
                (SidebarSort::Created, icon::CALENDAR_PLUS, "Newest created"),
                (SidebarSort::Alphabetical, icon::SORT_ASCENDING, "Alphabetical"),
                (SidebarSort::Status, icon::HAND, "Needs you first"),
                (SidebarSort::Manual, icon::LIST, "Your order"),
            ] {
                if menu_choice(ui, Some(ico(glyph).size(15.0).color(p().muted).into()), label, "", next.sidebar_sort == sort).clicked() {
                    next.sidebar_sort = sort;
                }
            }
            ui.separator();
            menu_heading(ui, "Show on each row");
            for (label, on) in [("Status word", &mut next.row_status), ("Plan progress", &mut next.row_plan), ("Worktree branch", &mut next.row_branch)] {
                menu_switch(ui, label, on);
            }
            if next != saved {
                self.core.save_settings(next);
            }
        });
    }

    pub(super) fn sidebar(&mut self, ui: &mut Ui) {
        if let Some(ids) = self.settle_job.as_ref().and_then(details::take) {
            self.settle_job = None;
            if ids.is_empty() {
                self.toast_as(Tone::Good, "No finished threads to settle");
            } else {
                let threads = if ids.len() == 1 { "thread" } else { "threads" };
                self.toast_with_action(format!("Settled {} {threads}", ids.len()), "Undo", ToastAction::Unsettle(ids));
            }
        }
        self.take_move();
        self.take_icon();
        self.move_card(ui);
        self.snooze_card(ui);
        let listed = self.sidebar_list();
        self.follow_project(&listed);
        let open = !self.sidebar_hidden;
        let frame = Frame::new().fill(p().ground).inner_margin(Margin { left: 8, right: 8, top: 0, bottom: 12 });
        ResizePanel::Sidebar
            .show(ui, open, self.core.clone(), frame, |ui| {
                ui.spacing_mut().item_spacing.y = 4.0;
                // The leo mark is the one living mark: it breathes (opacity only) while any agent works.
                let working = self.core.lock().threads.iter().any(|t| t.busy());
                let ink = if working { p().text.gamma_multiply(breathe(ui.ctx())) } else { p().text };
                // The head shares the 52px top bar with the traffic lights, which leave in full screen.
                let lead = toggle_x(ui) + 24.0;
                let (head, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 52.0), Sense::click_and_drag());
                window_drag(ui, &resp);
                let sidebar_shown = ui.ctx().animate_bool_responsive(egui::Id::new("sidebar").with("animation"), !self.sidebar_hidden);
                let head_fade = ((sidebar_shown - 0.3) / 0.7).clamp(0.0, 1.0);
                let mut head_ui = ui.new_child(egui::UiBuilder::new().max_rect(head).layout(Layout::left_to_right(Align::Center)));
                head_ui.multiply_opacity(head_fade);
                head_ui.shrink_clip_rect(egui::Rect::everything_right_of(lead));
                head_ui.add_space(lead);
                head_ui.spacing_mut().item_spacing.x = 6.0;
                blot(&mut head_ui, 18.0, ink);
                head_ui.label(RichText::new("Leo Code").font(medium(15.0)).color(p().text));
                let short = ui.max_rect().height() < SHORT_WINDOW;
                let whole = egui::Rect::from_min_size(ui.cursor().min, egui::vec2(ui.available_width(), (ui.available_height() - 52.0).max(0.0)));
                let bar = whole.with_max_x(whole.left() + BAR_CELL);
                let renamed = self.project_bar(&mut ui.new_child(egui::UiBuilder::new().id_salt("project-bar").max_rect(bar)), &listed);
                ui.painter().vline(bar.right() + 5.0, whole.y_range(), Stroke::new(1.0, p().line));
                ui.advance_cursor_after_rect(whole);
                let panel = &mut ui.new_child(egui::UiBuilder::new().id_salt("project-panel").max_rect(whole.with_min_x(whole.left() + BAR)));
                self.project_panel(panel, &listed, short);
                if let Some(id) = renamed {
                    self.rename_project_row(ui.ctx(), &id);
                }
                ui.add_space(4.0);
                let (divider, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 4.0), Sense::hover());
                ui.painter().hline(divider.x_range(), divider.center().y, Stroke::new(1.0, p().line));
                let attention = schedules::attention(&self.core.lock());
                let usage = self.core.lock().settings.sidebar_usage;
                ui.allocate_ui_with_layout(egui::vec2(ui.available_width(), 30.0), Layout::right_to_left(Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;
                    self.update_button(ui);
                    ui.allocate_ui_with_layout(egui::vec2(ui.available_width(), 30.0), Layout::left_to_right(Align::Center), |ui| {
                        let settings = toggle_button(ui, icon::GEAR_SIX, "Settings", schedules::badge_text(attention), self.show_settings);
                        self.hot.insert("settings", settings.rect);
                        if settings.clicked() {
                            self.toggle_settings();
                        }
                        for (page, glyph, name, hot) in [
                            (Overview::Pulls, icon::GIT_PULL_REQUEST, "Pull requests", "pulls-page"),
                            (Overview::Issues, icon::RADIO_BUTTON, "Issues", "issues-page"),
                        ] {
                            let button = toggle_button(ui, glyph, name, "", self.on_page(page) && !self.show_settings);
                            self.hot.insert(hot, button.rect);
                            if button.clicked() {
                                self.toggle_overview(page);
                            }
                        }
                        if usage {
                            self.usage_button(ui);
                        }
                    });
                });
            });
    }

    fn project_panel(&mut self, ui: &mut Ui, listed: &SidebarList, short: bool) {
        let mut room = ui.available_height();
        let filtering = ui.data(|d| d.get_temp::<String>(egui::Id::new(FILTER))).is_some_and(|q| !q.is_empty());
        let show_folds = !filtering && !(self.remote_ui.this_mac_collapsed && self.has_linked_macs());
        let here = |t: &&Thread| show_folds && self.bar.as_deref().is_none_or(|bar| listed.main_of(&t.project) == bar);
        let (snoozed, settled): (Vec<&Thread>, Vec<&Thread>) = (listed.snoozed().filter(here).collect(), listed.settled().filter(here).collect());
        if let Some(t) = self.thread.as_deref().and_then(|id| listed.get(id))
            && t.cwd.is_some() && t.cwd == self.side.dir
            && listed.projects.iter().any(|p| p.id == t.project && Some(&p.path) != t.cwd.as_ref())
            && let Some(pr) = self.branch_pr()
        {
            let merged = match pr.state.as_str() { "MERGED" => Some(true), "OPEN" => Some(false), _ => None };
            ui.data_mut(|d| d.insert_temp(egui::Id::new(("thread-pull", &t.id)), (pr.number, merged)));
        }
        let stride = SETTLED_HEIGHT + ui.spacing().item_spacing.y;
        let mut folds = vec![];
        for (key, name, threads) in [(SNOOZED, "Snoozed", snoozed), (SETTLED, "Settled", settled)] {
            if threads.is_empty() {
                continue;
            }
            let id = egui::Id::new(key);
            let open = ui.data(|d| d.get_temp::<bool>(id)).unwrap_or(false);
            let progress = disclosure_openness(ui.ctx(), id, open);
            let rows = ((room - 390.0) / stride).floor().clamp(1.0, 6.0);
            let height = rows.min(threads.len() as f32) * stride * progress;
            room = (room - 36.0 - height).max(0.0);
            folds.push((id, name, threads, open, progress, height));
        }
        if short {
            ui.scope(|ui| {
                slim_bar(ui);
                egui::ScrollArea::vertical().id_salt("sidebar-short").max_height(room).auto_shrink(false).show(ui, |ui| self.sidebar_body(ui, None));
            });
        } else {
            let end = ui.cursor().top() + room;
            self.sidebar_body(ui, Some(end));
        }
        for (id, name, threads, open, progress, height) in folds {
            let header = row_of(ui, 32.0, name, false, 0.0, |ui| {
                ui.label(RichText::new(name).font(medium(13.0)).color(p().muted));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let (rect, _) = ui.allocate_exact_size(egui::Vec2::splat(14.0), Sense::hover());
                    disclosure_caret(ui, rect, progress * 2.0 - 1.0, p().muted, 13.0);
                    ui.label(RichText::new(threads.len().to_string()).size(12.0).color(p().muted));
                });
            });
            if header.clicked() {
                ui.data_mut(|d| d.insert_temp(id, !open));
            }
            if height > 4.0 {
                ui.scope(|ui| {
                    slim_bar(ui);
                    ui.multiply_opacity(progress);
                    egui::ScrollArea::vertical().id_salt(id).min_scrolled_height(0.0).max_height(height - 4.0)
                        .auto_shrink(false).show(ui, |ui| self.thread_rows(ui, &threads, listed));
                });
            }
        }
    }

    pub(super) fn show_project(&mut self, id: Option<String>) {
        let mut settings = self.core.lock().settings.clone();
        settings.sidebar_project.clone_from(&id);
        self.core.save_settings(settings);
        self.bar = id;
    }

    fn follow_project(&mut self, list: &SidebarList) {
        let saved = self.core.lock().settings.sidebar_project.clone();
        self.bar = saved.filter(|id| id.is_empty() || list.main_of(id) == id && list.projects.iter().any(|p| p.id == *id && !p.archived));
        let now = (self.project.clone(), self.thread.clone());
        let same = self.bar_follows.0 == now.0 && (now.1.is_none() || self.bar_follows.1 == now.1);
        self.bar_follows = now;
        if same {
            return;
        }
        if self.thread.is_some()
            && let Some(id) = self.project.as_deref()
        {
            let mut folded = self.core.lock().folded.clone();
            if folded.remove(id) | folded.remove(list.main_of(id)) {
                self.core.set_folded(folded);
            }
        }
        if let Some(lead) = self.thread.as_deref().and_then(|id| list.lead(id))
            && !lead.settled && lead.snooze.is_none()
            && let Some(folder) = list.home(lead).filter(|f| f.closed)
        {
            self.core.close_folder(&folder.id, false);
        }
        let none = self.no_project();
        let main = self.project.as_deref().filter(|id| none || list.projects.iter().any(|p| p.id == *id && !p.archived)).map(|id| list.main_of(id));
        if self.bar.is_some() && main.is_some() && self.bar.as_deref() != main {
            self.show_project(main.map(str::to_owned));
        }
    }

    pub(super) fn uncover(&self, list: &SidebarList, t: &Thread) {
        let mut folded = self.core.lock().folded.clone();
        if folded.remove(&t.project) | folded.remove(list.main_of(&t.project)) {
            self.core.set_folded(folded);
        }
        if let Some(folder) = list.home(t).filter(|f| f.closed && !t.pinned) {
            self.core.close_folder(&folder.id, false);
        }
    }

    fn news(&self, list: &SidebarList) -> HashMap<String, News> {
        let mut news: HashMap<String, News> = HashMap::new();
        for t in list.threads.iter().filter(|t| !t.archived && !t.is_side_chat() && !list.asleep(t)) {
            let state = match t.status {
                Status::WaitingApproval => News::NeedsYou,
                _ if t.busy() => News::Working,
                _ if t.parent.is_none() && !t.settled && !t.muted && self.thread_unread(t) => News::Unread,
                _ => continue,
            };
            let crew = standing(t) || t.parent.as_deref().and_then(|id| list.get(id)).is_some_and(standing);
            let place = if crew { "" } else if t.project.is_empty() { NO_PROJECT } else { list.main_of(&t.project) };
            let seen = news.entry(place.to_string()).or_default();
            if state > *seen {
                *seen = state;
            }
        }
        news
    }

    fn folder_news(&self, list: &SidebarList, threads: &[&Thread]) -> News {
        threads.iter().fold(News::None, |seen, t| {
            let (working, waiting) = list.agents(&t.id);
            let state = match t.status {
                Status::WaitingApproval => News::NeedsYou,
                _ if waiting > 0 => News::NeedsYou,
                _ if t.busy() || working > 0 => News::Working,
                _ if !t.muted && self.thread_unread(t) => News::Unread,
                _ => News::None,
            };
            if state > seen { state } else { seen }
        })
    }

    fn section_news(&self, list: &SidebarList, section: &Section) -> News {
        let own: Vec<&Thread> = section.pinned.iter().chain(section.folders.iter().flat_map(|g| &g.all)).chain(&section.loose).copied().collect();
        section.repos.iter().map(|repo| self.section_news(list, repo)).fold(self.folder_news(list, &own), |seen, news| if news > seen { news } else { seen })
    }

    fn project_bar(&mut self, ui: &mut Ui, list: &SidebarList) -> Option<String> {
        let mut renamed = None;
        ui.spacing_mut().item_spacing.y = 4.0;
        let news = self.news(list);
        let of = |id: &str| news.get(id).copied().unwrap_or_default();
        let all = bar_cell(ui, "All projects", self.bar.is_none());
        let ink = if self.bar.is_none() || all.hovered() { p().text } else { p().muted };
        ui.painter().text(all.rect.center(), egui::Align2::CENTER_CENTER, icon::SQUARES_FOUR, icon_font(19.0), ink);
        let crew = of("");
        bar_dot(ui, all.rect, crew);
        self.hot.insert("bar-all", all.rect);
        if all.on_hover_text(format!("All projects{}", crew.words().replace(" · ", " · Captains: "))).clicked() {
            self.show_project(None);
        }
        let (rule, _) = ui.allocate_exact_size(egui::vec2(BAR_CELL, 5.0), Sense::hover());
        ui.painter().hline(rule.shrink2(egui::vec2(7.0, 0.0)).x_range(), rule.center().y, Stroke::new(1.0, p().line));
        let height = (ui.available_height() - BAR_CELL - 4.0).max(BAR_CELL);
        let mut slots = vec![];
        ui.spacing_mut().scroll.bar_width = 0.0;
        egui::ScrollArea::vertical().id_salt("project-bar").max_height(height).auto_shrink(true).show(ui, |ui| {
            for proj in list.projects.iter().filter(|proj| !proj.archived && list.main_of(&proj.id) == proj.id) {
                let on = self.bar.as_deref() == Some(&proj.id);
                let held = Held::Project(proj.id.clone());
                let cell = glide(ui, &proj.id, Self::holding(ui.ctx(), &held), |ui| bar_cell(ui, &proj.name, on));
                let mark = egui::Rect::from_center_size(cell.rect.center(), egui::Vec2::splat(22.0));
                let art = &mut ui.new_child(egui::UiBuilder::new().max_rect(mark));
                if Self::holding(ui.ctx(), &held) {
                    art.multiply_opacity(0.4);
                }
                self.project_badge(art, proj, 22.0, Sense::hover());
                bar_dot(ui, cell.rect, of(&proj.id));
                slots.push(carry::Slot { held: held.clone(), within: String::new(), rect: cell.rect, head: cell.rect });
                self.hold(&cell, held);
                let mut rename = false;
                cell.context_menu(|ui| rename = self.project_menu(ui, proj, self.can_settle(list, proj)));
                if cell.on_hover_text(format!("{}{}", proj.name, of(&proj.id).words())).clicked() || rename && self.bar.is_some() {
                    self.show_project(Some(proj.id.clone()));
                }
                if rename {
                    renamed = Some(proj.id.clone());
                }
            }
            let on = self.bar.as_deref() == Some("");
            if on || list.threads.iter().any(|t| t.project.is_empty() && !t.archived && !t.settled && !t.walled && !t.is_side_chat() && !standing(t)) {
                let cell = bar_cell(ui, NO_PROJECT, on);
                let mark = egui::Rect::from_center_size(cell.rect.center(), egui::Vec2::splat(22.0));
                self.project_badge(&mut ui.new_child(egui::UiBuilder::new().max_rect(mark)), &list.none, 22.0, Sense::hover());
                bar_dot(ui, cell.rect, of(NO_PROJECT));
                self.hot.insert("bar-none", cell.rect);
                if cell.on_hover_text(format!("{NO_PROJECT}{}", of(NO_PROJECT).words())).clicked() {
                    self.show_project(Some(String::new()));
                }
            }
            self.drop_held(ui, &slots, list, &mut HashSet::new(), true);
        });
        let add = bar_cell(ui, "Open project", false);
        let ink = if add.hovered() { p().text } else { p().muted };
        ui.painter().text(add.rect.center(), egui::Align2::CENTER_CENTER, icon::PLUS, icon_font(16.0), ink);
        if add.on_hover_text("Open project").clicked() {
            self.open_project();
        }
        renamed
    }

    fn sidebar_menu(&mut self, ui: &mut Ui) {
        if row(ui, "New thread", false, 0.0, |ui| {
            ui.add_sized([16.0, 16.0], egui::Label::new(ico(icon::PLUS).color(p().faint)));
            ui.label(RichText::new("New thread").font(medium(14.0)).color(p().text));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                keycap(ui, &self.keys.label(keys::Action::NewThread));
            });
        })
        .clicked()
        {
            self.new_thread_on_show();
        }
        let setting_up = self.cloning.as_ref().map(|cloning| cloning.summary());
        if row(ui, "Open project", false, 0.0, |ui| {
            ui.add_sized([16.0, 16.0], egui::Label::new(ico(icon::FOLDER_SIMPLE).color(p().faint)));
            match &setting_up {
                Some((status, failed)) => {
                    let ink = if *failed { p().bad } else { p().agent };
                    ui.add(egui::Label::new(RichText::new(status).color(ink)).truncate().selectable(false));
                }
                None => {
                    ui.label(RichText::new("Open project").color(p().muted));
                }
            }
        })
        .clicked()
        {
            self.open_project();
        }
        let (live_agents, waiting_agents) = {
            let st = self.core.lock();
            st.threads.iter().filter(|t| !t.archived && !t.is_side_chat() && t.busy()).fold((0usize, 0usize), |(b, w), t| {
                (b + 1, w + usize::from(t.status == Status::WaitingApproval))
            })
        };
        let on_agents = self.on_page(Overview::Agents);
        let agents = row(ui, "Agents", on_agents, 0.0, |ui| {
            ui.add_sized([16.0, 16.0], egui::Label::new(ico(icon::USERS_THREE).color(if live_agents > 0 { p().running } else { p().faint })));
            ui.label(RichText::new("Agents").color(if on_agents { p().text } else { p().muted }));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if live_agents > 0 {
                    let badge = if waiting_agents > 0 { format!("{waiting_agents}!") } else { live_agents.to_string() };
                    ui.label(RichText::new(badge).font(medium(11.5)).color(if waiting_agents > 0 { p().warn } else { p().running }));
                }
            });
        });
        self.hot.insert("agents", agents.rect);
        if agents.clicked() {
            self.toggle_agents();
        }
        let on_history = self.on_page(Overview::History);
        let history = row(ui, "History", on_history, 0.0, |ui| {
            ui.add_sized([16.0, 16.0], egui::Label::new(ico(icon::CLOCK_COUNTER_CLOCKWISE).color(p().faint)));
            ui.label(RichText::new("History").color(if on_history { p().text } else { p().muted }));
        });
        self.hot.insert("history", history.rect);
        if history.clicked() {
            self.toggle_overview(Overview::History);
        }
    }

    /// The menu, the filter and the list. The list scrolls by itself down to `end`; with no `end` a short window
    /// scrolls all three together and the filter stops at the top.
    fn sidebar_body(&mut self, ui: &mut Ui, end: Option<f32>) {
        let whole = ui.clip_rect();
        ui.add_space(4.0);
        self.sidebar_menu(ui);
        sidebar_divider(ui);
        let filter_id = egui::Id::new(FILTER);
        let rename_id = egui::Id::new(RENAME);
        let delete_id = egui::Id::new(DELETE);
        let mut filter = ui.data(|data| data.get_temp::<String>(filter_id)).unwrap_or_default();
        let escape = ui.input(|input| input.events.iter().any(first_escape));
        if escape && !egui::Popup::is_any_open(ui.ctx()) && self.sidebar_wants_escape(ui.ctx()) {
            ui.ctx().input_mut(|input| input.consume_key(egui::Modifiers::NONE, Key::Escape));
            let handled = dismiss_guarded_modal(ui.ctx(), delete_id)
                || dismiss_guarded_modal(ui.ctx(), egui::Id::new(REMOVE))
                || ui.data_mut(|data| {
                    data.remove_temp::<(String, String)>(rename_id).is_some()
                        || data.remove_temp::<(String, String)>(egui::Id::new(PROJECT_RENAME)).is_some()
                        || data.remove_temp::<(String, String)>(egui::Id::new(FOLDER_RENAME)).is_some()
                });
            if !handled {
                filter.clear();
                ui.memory_mut(|memory| memory.surrender_focus(egui::Id::new(FILTER_EDIT)));
            }
        }
        let edit_id = egui::Id::new(FILTER_EDIT);
        // Leave room on the right for the match count.
        let pad = ((32.0 - ui.text_style_height(&egui::TextStyle::Body)) / 2.0).round() as i8;
        let margin = Margin { left: 12, right: if filter.is_empty() { 12 } else { 76 }, top: pad, bottom: pad };
        let (place, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 32.0), Sense::hover());
        let bar = place.translate(egui::vec2(0.0, (whole.top() - place.top()).max(0.0)));
        let edit = {
            let ui = &mut ui.new_child(egui::UiBuilder::new().max_rect(bar).layout(Layout::right_to_left(Align::Center)));
            ui.spacing_mut().item_spacing.x = 4.0;
            self.view_menu(ui);
            ui.add(egui::TextEdit::singleline(&mut filter)
                .id(edit_id)
                .hint_text("Filter threads")
                .background_color(p().tint)
                .margin(margin)
                .desired_width(f32::INFINITY))
        };
        if edit.changed() {
            ui.ctx().request_repaint();
            ui.data_mut(|data| data.remove::<(String, String)>(rename_id));
        }
        let listed = self.sidebar_list();
        let threads = &listed.threads;
        let filtering = !filter.is_empty();
        let saved = self.core.lock().folded.clone();
        let mut collapsed = saved.clone();
        let sections = self.rows(&listed, self.bar.as_deref(), &filter, &collapsed);
        if filtering {
            let remote_hits = if self.bar.is_none() && self.has_linked_macs() { self.remote_palette_threads(&filter).len() } else { 0 };
            let total = sections.matches + remote_hits;
            let hit = total > 0 || !sections.list.is_empty();
            let text = match total {
                _ if !hit => "No matches".to_string(),
                1 => "1 match".to_string(),
                n => format!("{n} matches"),
            };
            let font = egui::FontId { size: 12.0, ..egui::TextStyle::Body.resolve(ui.style()) };
            ui.painter().text(
                egui::pos2(edit.rect.right() - 12.0, edit.rect.center().y),
                egui::Align2::RIGHT_CENTER,
                text,
                font,
                p().faint,
            );
        }
        ui.data_mut(|data| data.insert_temp(filter_id, filter.clone()));
        {
            let st = self.core.lock();
            self.row_fields = (st.settings.row_status, st.settings.row_plan, st.settings.row_branch);
        }
        let one = self.bar.is_some();
        let has_remote_macs = !one && self.has_linked_macs();
        let mut list = |ui: &mut Ui| {
            let show_local = if has_remote_macs { self.this_mac_header(ui) } else { true };
            self.slots.clear();
            self.snoozing.open_row = None;
            if self.jump.since.is_none() && !self.sidebar_hidden {
                self.jump.rows.clear();
            }
            if show_local {
                if !filtering {
                    self.captain_rows(ui, &listed.captains(), threads);
                    ui.add_space(6.0);
                }
                if !filtering && !one && sections.list.len() > 1 {
                    self.projects_heading(ui, &sections.list, &mut collapsed);
                }
                for (i, section) in sections.list.iter().enumerate() {
                    if i > 0 {
                        ui.add_space(8.0);
                    }
                    self.project_section(ui, section, &listed, filtering, &mut collapsed);
                }
                let slots = std::mem::take(&mut self.slots);
                self.drop_held(ui, &slots, &listed, &mut collapsed, false);
                self.drop_folders(ui, &slots, &listed, &mut collapsed);
                self.slots = slots;
            }
            if has_remote_macs {
                self.remote_mac_sections(ui, &filter);
            }
        };
        match end {
            Some(end) => {
                ui.scope(|ui| {
                    slim_bar(ui);
                    egui::ScrollArea::vertical().id_salt("projects").max_height((end - ui.cursor().top()).max(0.0)).auto_shrink(false).show(ui, list);
                });
            }
            None => {
                ui.scope(|ui| {
                    ui.set_clip_rect(whole.with_min_y(bar.bottom() + 4.0));
                    list(ui);
                });
            }
        }
        if collapsed != saved {
            self.core.set_folded(collapsed);
        }
        if let Some(id) = ui.data(|data| data.get_temp::<String>(delete_id)) {
            if let Some(t) = threads.iter().find(|t| t.id == id) {
                let outside = t.project.is_empty() && t.captain.is_none();
                if outside && self.left_files.as_ref().is_none_or(|(of, ..)| *of != id) {
                    let home = self.core.store.chat_home(&id);
                    self.left_files = Some((id.clone(), spawn_job(ui.ctx(), move || crate::core::moves::try_count_files(&home).map_err(|_| ()))));
                }
                let files = self.left_files.as_ref().filter(|(of, _)| *of == id).and_then(|(_, job)| *job.lock().unwrap_or_else(|e| e.into_inner()));
                let body = {
                    let st = self.core.lock();
                    let family = st.family_ids(&id);
                    let workers = family.iter().filter(|fid| st.thread(fid).is_some_and(|x| x.id != id && !x.is_side_chat())).count();
                    let has_worktree = family.iter().any(|fid| st.thread(fid).is_some_and(|x| x.cwd.is_some()));
                    let is_captain = st.thread(&id).is_some_and(State::is_captain_lead);
                    let removed = match (is_captain, workers) {
                        (true, 0) => "Its chat and notes are removed.".into(),
                        (true, 1) => "Its chat, notes, and 1 worker are removed.".into(),
                        (true, n) => format!("Its chat, notes, and {n} workers are removed."),
                        (false, 0) => "The chat is removed.".into(),
                        (false, 1) => "The chat and its worker are removed.".into(),
                        (false, n) => format!("The chat and its {n} workers are removed."),
                    };
                    let kept = if outside {
                        match files {
                            None => "Counting its files…".into(),
                            Some(Err(())) => "Couldn't count its files. Cancel and try again.".into(),
                            Some(Ok(0)) => "This can't be undone.".to_string(),
                            Some(Ok(1)) => "Its 1 file is deleted too.".into(),
                            Some(Ok(n)) => format!("Its {} are deleted too.", crate::core::moves::files_word(n)),
                        }
                    } else if has_worktree { "The project folder and merged commits stay.".into() } else { "The files it changed stay.".into() };
                    format!("{removed} {kept}")
                };
                let (core, tid) = (self.core.clone(), id.clone());
                let run: Run = Arc::new(move |anyway| if anyway { core.delete_anyway(&tid); Ok(()) } else { core.delete(&tid) });
                let title = format!("Delete “{}”?", t.title);
                let ready = !outside || matches!(files, Some(Ok(_)));
                if let Some(done) = guarded_modal(ui.ctx(), delete_id, &title, &body, "Delete", ready, run) {
                    self.left_files = None;
                    ui.data_mut(|data| data.remove::<String>(delete_id));
                    if done {
                        self.forget(None);
                    }
                }
            } else {
                ui.data_mut(|data| data.remove::<String>(delete_id));
                ui.data_mut(|data| data.remove::<Phase>(delete_id.with("phase")));
                self.forget(None);
            }
        } else {
            self.left_files = None;
        }
    }

    pub(super) fn rows<'a>(&self, list: &'a SidebarList, bar: Option<&str>, query: &str, folded: &HashSet<String>) -> Sections<'a> {
        let query = query.to_lowercase();
        let filtering = !query.is_empty();
        let sort = self.core.lock().settings.sidebar_sort;
        let closed: HashSet<&str> = list.projects.iter().filter(|p| p.archived).map(|p| p.id.as_str()).collect();
        let captains: HashSet<&str> = list.threads.iter().filter(|t| standing(t)).map(|t| t.id.as_str()).collect();
        let within = |id: &str| bar.is_none_or(|bar| list.main_of(id) == bar);
        let scope: Vec<&'a Thread> = list.threads.iter().filter(|t| {
            (filtering || !(t.archived || closed.contains(t.project.as_str()))) && within(&t.project) && !t.is_side_chat()
                && !captains.contains(t.id.as_str()) && !t.parent.as_deref().is_some_and(|lead| captains.contains(lead))
        }).collect();
        let mut visible = matching_threads(&scope, &list.projects, &query);
        let called = |f: &Folder| filtering && f.name.to_lowercase().contains(&query);
        visible.extend(scope.iter().filter(|t| t.parent.is_none() && list.folder_of(t).is_some_and(called)).map(|t| t.id.as_str()));
        let open = self.picked_thread().and_then(|id| list.lead(id)).map(|t| t.id.as_str());
        let shown: Vec<&'a Project> = list.projects.iter().filter(|p| (filtering || !p.archived) && within(&p.id)).collect();
        let named = |p: &Project| filtering && p.name.to_lowercase().contains(&query);
        let hit = |p: &Project| !filtering || named(p) || list.folders.iter().any(|f| f.project == p.id && called(f)) || scope.iter().any(|t| t.project == p.id && visible.contains(t.id.as_str()));
        let held = |p: &Project| shown.iter().any(|main| main.holds_repos && p.parent.as_ref() == Some(&main.id));
        let section = |project: &'a Project, inside: bool, repos: Vec<Section<'a>>| {
            let mut leads: Vec<&'a Thread> = scope.iter().copied().filter(|t| t.project == project.id && !(t.project.is_empty() && t.walled) && t.parent.is_none() && visible.contains(t.id.as_str())).rev().collect();
            let had_threads = !leads.is_empty();
            leads.retain(|t| filtering || !t.settled && t.snooze.is_none());
            let leads = arrange(leads, sort, |t| list.agents(&t.id).1 > 0, |t| self.thread_unread(t));
            let (pinned, rest): (Vec<_>, Vec<_>) = leads.into_iter().partition(|t| t.pinned && t.snooze.is_none());
            let mut folders: Vec<Group<'a>> = list.folders.iter().filter(|f| f.project == project.id)
                .map(|folder| Group { folder, open: filtering || !folder.closed, all: vec![], rows: vec![] }).collect();
            let mut loose = vec![];
            for t in rest {
                let home = list.home(t).map(|f| f.id.as_str());
                match folders.iter_mut().find(|g| home == Some(g.folder.id.as_str())) {
                    Some(group) => group.all.push(t),
                    None => loose.push(t),
                }
            }
            folders.retain(|g| !filtering || !g.all.is_empty() || called(g.folder));
            for group in &mut folders {
                group.rows = group.all.iter().copied().filter(|t| group.open || open == Some(t.id.as_str())).collect();
            }
            Section { project, inside, folded: !filtering && folded.contains(&project.id), had_threads, pinned, folders, loose, repos }
        };
        let mut sections: Vec<_> = shown.iter().copied().filter(|p| !held(p)).filter_map(|main| {
            let repos: Vec<_> = shown.iter().copied()
                .filter(|repo| main.holds_repos && repo.parent.as_ref() == Some(&main.id) && (named(main) || hit(repo)))
                .map(|repo| section(repo, true, vec![])).collect();
            (hit(main) || !repos.is_empty()).then(|| section(main, false, repos))
        }).collect();
        if bar.is_none_or(str::is_empty) {
            sections.extend(Some(section(&list.none, false, vec![])).filter(|none| bar.is_some() || !none.threads().is_empty()));
        }
        Sections { list: sections, matches: visible.len() }
    }

    fn projects_heading(&mut self, ui: &mut Ui, sections: &[Section], collapsed: &mut HashSet<String>) {
        let all = sections.iter().all(|s| s.folded);
        let (glyph, label) = if all { (icon::ARROWS_OUT_LINE_VERTICAL, "Open all") } else { (icon::ARROWS_IN_LINE_VERTICAL, "Fold all") };
        ui.horizontal(|ui| {
            ui.add_space(8.0);
            ui.label(RichText::new("Projects").size(12.0).color(p().faint));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let button = toggle_button(ui, glyph, label, "", false);
                self.hot.insert("fold-all", button.rect);
                if button.clicked() {
                    for section in sections {
                        if all {
                            collapsed.remove(&section.project.id);
                        } else {
                            collapsed.insert(section.project.id.clone());
                        }
                    }
                }
            });
        });
    }

    fn project_section(&mut self, ui: &mut Ui, section: &Section, list: &SidebarList, filtering: bool, collapsed: &mut HashSet<String>) {
        let (proj, inside, folded) = (section.project, section.inside, section.folded);
        let none = proj.id.is_empty();
        let selected_project = self.project.as_deref() == Some(&proj.id);
        let project_rename_id = egui::Id::new(PROJECT_RENAME);
        let project_edit_id = project_rename_id.with(&proj.id);
        let mut draft = ui
            .data(|data| data.get_temp::<(String, String)>(project_rename_id))
            .filter(|(id, _)| id == &proj.id)
            .map(|(_, name)| name);
        let here = selected_project && self.thread.is_none() && !self.page_open() && !self.show_settings;
        let mut header = None;
        let can_settle = self.can_settle(list, proj);
        let hidden_threads = if folded { section.pinned.len() + section.folders.iter().map(|g| g.all.len()).sum::<usize>() + section.loose.len() } else { 0 };
        let news = if folded { self.section_news(list, section) } else { News::None };
        let fold_id = egui::Id::new(("project-fold", &proj.id));
        let openness = disclosure_openness(ui.ctx(), fold_id, !folded);
        let held = Held::Project(proj.id.clone());
        let opacity = ui.opacity();
        if Self::holding(ui.ctx(), &held) {
            ui.multiply_opacity(0.4);
        }
        let slot = self.slots.len();
        let height = if self.compact_sidebar { 26.0 } else { 32.0 };
        let near_id = fold_id.with("near");
        let near = ui.data(|d| d.get_temp::<bool>(near_id)).unwrap_or_default();
        let mut draw = |ui: &mut Ui| row_of(ui, height, &format!("{}{}", proj.name, news.words()), here, 0.0, |ui| {
            ui.spacing_mut().interact_size.y = 20.0;
            ui.spacing_mut().item_spacing.x = 4.0;
            let badge = self.project_icon(ui, proj, if inside { 16.0 } else { 18.0 });
            ui.add_space(5.0);
            let hovered = ui.rect_contains_pointer(ui.max_rect().expand2(egui::vec2(8.0, 0.0)));
            let acts = draft.is_none() && (hovered || near);
            let (can_add, can_act) = (acts && !proj.archived, acts && !none);
            let count = RichText::new(hidden_threads.to_string()).size(12.0).color(p().faint);
            let counted = (hidden_threads > 0 && !acts).then(|| ui.painter().layout_no_wrap(hidden_threads.to_string(), egui::FontId::proportional(12.0), p().faint).size().x);
            let label = if let Some(name) = &mut draft {
                let (font, ink) = if inside { (egui::FontId::proportional(13.0), p().text) } else { (strong(13.5), p().text) };
                Some(rename_field(ui, project_edit_id, name, font, ink, height))
            } else {
                let buttons = 26.0 * f32::from(u8::from(can_add) + u8::from(can_act));
                let reserve = 24.0 + buttons + counted.map_or(0.0, |width| width + 4.0) + if news == News::None { 0.0 } else { 12.0 };
                let size = egui::vec2((ui.available_width() - reserve).max(0.0), 24.0);
                ui.allocate_ui_with_layout(size, Layout::left_to_right(Align::Center), |ui| {
                    ui.set_min_size(size);
                    let name = if inside {
                        RichText::new(&proj.name).size(13.0).color(if selected_project || hovered { p().text } else { p().muted })
                    } else {
                        RichText::new(&proj.name).font(strong(13.5)).color(p().text)
                    };
                    let name = egui::Label::new(name).truncate().selectable(false);
                    if proj.muted {
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            ui.label(ico(icon::BELL_SLASH).size(12.0).color(p().faint)).on_hover_text("Notifications muted");
                            ui.with_layout(Layout::left_to_right(Align::Center), |ui| ui.add(name));
                        });
                    } else {
                        let name = ui.add(name).rect;
                        let rest = egui::Rangef::new(name.right() + 6.0, ui.max_rect().right() - 4.0);
                        if inside && rest.span() > 8.0 {
                            ui.painter().hline(rest, name.center().y, Stroke::new(1.0, p().line));
                        }
                    }
                });
                if let Some(color) = news.color() {
                    let (at, _) = ui.allocate_exact_size(egui::vec2(8.0, 16.0), Sense::hover());
                    ui.painter().circle_filled(at.center(), 4.0, color);
                }
                if counted.is_some() {
                    ui.add(egui::Label::new(count).selectable(false));
                }
                None
            };
            let more = can_act.then(|| row_button(ui, icon::DOTS_THREE, "Project actions"));
            let add = can_add.then(|| row_button(ui, icon::PLUS, "New thread"));
            for (name, button) in [("project-more", &more), ("project-add", &add)] {
                if let Some(button) = button {
                    self.hot.insert(name, button.rect);
                }
            }
            let caret = draft.is_none().then(|| {
                let (space, caret) = ui.allocate_exact_size(egui::vec2(20.0, 24.0), Sense::click());
                disclosure_caret(ui, space, openness, p().faint, 12.0);
                self.hot.entry("project-fold").or_insert(space);
                caret.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, if folded { "Expand project" } else { "Collapse project" }));
                caret
            });
            header = Some((caret, badge, label, more, add));
        });
        let row = draw(ui);
        let Some((caret, badge, label, more, add)) = header else { return };
        let menu_open = more.as_ref().is_some_and(|more| egui::Popup::is_id_open(ui.ctx(), egui::Popup::default_response_id(more)));
        let focused = [Some(&row), caret.as_ref(), more.as_ref(), add.as_ref()].into_iter().flatten().any(egui::Response::has_focus);
        if near != (menu_open || focused) {
            ui.data_mut(|d| d.insert_temp(near_id, !near));
            ui.ctx().request_repaint();
        }
        ui.set_opacity(opacity);
        let within = if none { NO_PROJECT.into() } else { proj.parent.clone().filter(|_| inside).unwrap_or_default() };
        self.slots.push(carry::Slot { held: held.clone(), within, rect: row.rect, head: row.rect });
        if draft.is_none() && !filtering && !none {
            self.hold(&row, held);
        }
        let asked = add.is_some_and(|add| add.clicked());
        if none && (badge.clicked() || row.clicked() || asked) {
            self.ask_without_project();
        } else if asked || (badge.clicked() && !proj.archived) {
            self.select_project(proj.id.clone());
        }
        if caret.as_ref().is_some_and(egui::Response::clicked) && !collapsed.remove(&proj.id) {
            collapsed.insert(proj.id.clone());
        }
        let mut rename = false;
        if let Some(name) = draft
            && let Some(label) = label
        {
            if label.lost_focus() {
                if ui.input(|input| input.key_pressed(Key::Enter)) {
                    self.core.rename_project(&proj.id, &name);
                }
                ui.data_mut(|data| data.remove::<(String, String)>(project_rename_id));
            } else if label.changed() {
                ui.data_mut(|data| data.insert_temp(project_rename_id, (proj.id.clone(), name)));
            }
        } else if none {
            if can_settle {
                row.context_menu(|ui| {
                    menu_rows(ui);
                    ui.set_width(204.0);
                    self.settle_item(ui, "");
                });
            }
        } else {
            if row.clicked() && !proj.archived {
                self.select_project(proj.id.clone());
            }
            rename = row.double_clicked();
            if let Some(more) = &more {
                egui::Popup::menu(more).show(|ui| rename |= self.project_menu(ui, proj, can_settle));
            }
            for part in [&row, &badge].into_iter().chain(&caret) {
                part.context_menu(|ui| rename |= self.project_menu(ui, proj, can_settle));
            }
        }
        if rename {
            self.rename_project_row(ui.ctx(), &proj.id);
        }
        let proj_open = filtering || !collapsed.contains(&proj.id);
        let mut body = |ui: &mut Ui| {
            let archived_leads = list.threads.iter().filter(|t| t.project == proj.id && t.parent.is_none() && !t.is_side_chat() && t.archived).count();
            let bare = !section.had_threads && (inside || !section.repos.is_empty());
            if section.pinned.is_empty() && section.folders.is_empty() && section.loose.is_empty() && !bare {
                let empty_msg = if section.had_threads {
                    "No active threads".to_string()
                } else if archived_leads > 0 && !filtering {
                    format!("No active threads · {archived_leads} in History")
                } else {
                    "No threads yet".to_string()
                };
                ui.allocate_ui_with_layout(egui::vec2(ui.available_width(), 32.0), Layout::left_to_right(Align::Center), |ui| {
                    ui.add_space(8.0);
                    ui.add(egui::Label::new(RichText::new(empty_msg).color(p().faint)).truncate());
                });
            }
            if !section.pinned.is_empty() {
                ui.allocate_ui_with_layout(egui::vec2(ui.available_width(), 22.0), Layout::left_to_right(Align::Center), |ui| {
                    ui.add_space(8.0);
                    ui.label(ico(icon::PUSH_PIN).size(12.0).color(p().faint));
                    ui.label(RichText::new("Pinned").size(11.5).color(p().faint));
                });
                self.thread_rows(ui, &section.pinned, list);
                if !section.folders.is_empty() || !section.loose.is_empty() {
                    let (gap, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 8.0), Sense::hover());
                    ui.painter().hline(gap.shrink2(egui::vec2(8.0, 0.0)).x_range(), gap.center().y, Stroke::new(1.0, p().line));
                }
            }
            for group in &section.folders {
                self.folder_group(ui, group, list, filtering);
            }
            if !section.folders.is_empty() && !section.loose.is_empty() {
                ui.add_space(5.0);
            }
            self.thread_rows(ui, &section.loose, list);
            for repo in &section.repos {
                self.project_section(ui, repo, list, filtering, collapsed);
            }
        };
        disclosure_body(ui, fold_id, proj_open, |ui| if inside { body(ui) } else { hanging(ui, body) });
        let bottom = ui.min_rect().bottom();
        if let Some(slot) = self.slots.get_mut(slot) {
            slot.rect.max.y = bottom.max(slot.head.bottom());
        }
    }

    pub(super) fn rename_project_row(&self, ctx: &egui::Context, id: &str) {
        let Some(name) = self.core.lock().project(id).map(|p| p.name.clone()) else { return };
        start_rename(ctx, PROJECT_RENAME, id, name);
    }

    fn rename_folder_row(&self, ctx: &egui::Context, id: &str) {
        let Some(name) = self.core.lock().folder(id).map(|f| f.name.clone()) else { return };
        start_rename(ctx, FOLDER_RENAME, id, name);
    }

    fn start_folder(&mut self, ctx: &egui::Context, project: &str, thread: Option<&str>) {
        let Some(id) = self.core.new_folder(project, thread) else { return };
        let list = self.sidebar_list();
        let main = list.main_of(project);
        let mut folded = self.core.lock().folded.clone();
        if folded.remove(project) | folded.remove(main) {
            self.core.set_folded(folded);
        }
        if self.bar.as_deref().is_some_and(|bar| bar != main) {
            self.show_project(Some(main.to_string()));
        }
        ctx.data_mut(|data| data.remove::<String>(egui::Id::new(FILTER)));
        self.rename_folder_row(ctx, &id);
    }

    fn folder_group(&mut self, ui: &mut Ui, group: &Group, list: &SidebarList, filtering: bool) {
        let folder = group.folder;
        let fold_id = egui::Id::new(("folder-fold", &folder.id));
        let openness = disclosure_openness(ui.ctx(), fold_id.with("caret"), group.open);
        let rename_id = egui::Id::new(FOLDER_RENAME);
        let edit_id = rename_id.with(&folder.id);
        let mut draft = ui.data(|data| data.get_temp::<(String, String)>(rename_id)).filter(|(id, _)| id == &folder.id).map(|(_, name)| name);
        let renaming = draft.is_some();
        let news = if group.open { News::None } else { self.folder_news(list, &group.all) };
        let held = Held::Folder(folder.id.clone());
        let opacity = ui.opacity();
        if Self::holding(ui.ctx(), &held) {
            ui.multiply_opacity(0.4);
        }
        let height = if self.compact_sidebar { 26.0 } else { 32.0 };
        let mut edit = None;
        let row = row_of(ui, height, &format!("{}{}", folder.name, news.words()), false, 0.0, |ui| {
            ui.spacing_mut().interact_size.y = 20.0;
            let (space, _) = ui.allocate_exact_size(egui::vec2(12.0, 16.0), Sense::hover());
            disclosure_caret(ui, space, openness, p().faint, 12.0);
            ui.add_sized([16.0, 16.0], egui::Label::new(ico(icon::FOLDER_SIMPLE).color(p().faint)));
            if let Some(name) = &mut draft {
                edit = Some(rename_field(ui, edit_id, name, egui::TextStyle::Body.resolve(ui.style()), p().text, height));
                return;
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.label(RichText::new(group.all.len().to_string()).size(12.0).color(p().faint));
                if let Some(color) = news.color() {
                    let (at, _) = ui.allocate_exact_size(egui::vec2(8.0, 16.0), Sense::hover());
                    ui.painter().circle_filled(at.center(), 4.0, color);
                }
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    ui.add(egui::Label::new(RichText::new(&folder.name).color(p().muted)).truncate().selectable(false));
                });
            });
        });
        ui.set_opacity(opacity);
        if renaming && !ui.is_rect_visible(row.rect) {
            ui.scroll_to_rect(row.rect, None);
        }
        let slot = self.slots.len();
        self.slots.push(carry::Slot { held: held.clone(), within: format!("{}/folders", folder.project), rect: row.rect, head: row.rect });
        if !renaming && !filtering {
            self.hold(&row, held);
        }
        if let Some((edit, name)) = edit.zip(draft) {
            if edit.lost_focus() {
                self.core.rename_folder(&folder.id, &name);
                ui.data_mut(|data| data.remove::<(String, String)>(rename_id));
            } else if edit.changed() {
                ui.data_mut(|data| data.insert_temp(rename_id, (folder.id.clone(), name)));
            }
        } else if row.clicked() && !filtering {
            self.core.close_folder(&folder.id, group.open);
        }
        row.context_menu(|ui| {
            menu_rows(ui);
            ui.set_width(204.0);
            ui.spacing_mut().item_spacing.y = 1.0;
            if menu_item(ui, icon::PENCIL_SIMPLE, "Rename", "", p().text).clicked() {
                self.rename_folder_row(ui.ctx(), &folder.id);
                ui.close();
            }
            let settle = ui.add_enabled_ui(self.settle_job.is_none(), |ui| menu_item(ui, icon::CHECK, "Settle finished", "", p().text)).inner;
            if settle.clicked() {
                let (core, project, id) = (self.core.clone(), folder.project.clone(), folder.id.clone());
                self.settle_job = Some(spawn_job(ui.ctx(), move || core.settle_folder(&project, &id)));
                ui.close();
            }
            ui.separator();
            if menu_item(ui, icon::X, "Remove folder", "", p().text).clicked() {
                if let Some(undo) = self.core.remove_folder(&folder.id) {
                    self.toast_with_action(format!("Removed {}", folder.name), "Undo", ToastAction::Refile(undo));
                }
                ui.close();
            }
        });
        let rows = if group.open || group.rows.is_empty() { &group.all } else { &group.rows };
        disclosure_body(ui, fold_id, group.open || !group.rows.is_empty(), |ui| {
            if rows.is_empty() {
                ui.allocate_ui_with_layout(egui::vec2(ui.available_width(), 28.0), Layout::left_to_right(Align::Center), |ui| {
                    ui.add_space(24.0);
                    ui.add(egui::Label::new(RichText::new("No threads").color(p().faint)).truncate());
                });
            }
            self.thread_rows(ui, rows, list);
        });
        let bottom = ui.min_rect().bottom();
        if let Some(slot) = self.slots.get_mut(slot) {
            slot.rect.max.y = bottom.max(slot.head.bottom());
        }
    }

    pub(super) fn file_thread(&mut self, t: &Thread, folder: Option<&str>) {
        let (new, old) = {
            let st = self.core.lock();
            let name = |f: Option<&Folder>| f.map(|f| f.name.clone()).unwrap_or_default();
            (name(folder.and_then(|id| st.folder(id))), name(st.folder_of(t)))
        };
        let Some(undo) = self.core.file_thread(&t.id, folder) else { return };
        let text = match (folder.is_some(), t.pinned) {
            (true, true) => format!("Goes to {new} when unpinned"),
            (true, false) => format!("Added to {new}"),
            (false, true) => "Took out of the folder".to_string(),
            (false, false) => format!("Took out of {old}"),
        };
        self.toast_with_action(text, "Undo", ToastAction::Refile(undo));
    }

    fn folder_menu(&mut self, ui: &mut Ui, t: &Thread, list: &SidebarList) {
        if t.settled || t.snooze.is_some() || t.archived || !self.core.lock().fileable(t) {
            return;
        }
        let own = list.folder_of(t).map(|f| f.id.as_str());
        let (mut picked, mut make) = (None, false);
        let more = submenu_button(icon::FOLDER_SIMPLE, "Move to folder");
        more.ui(ui, |ui| {
            menu_rows(ui);
            ui.set_width(204.0);
            ui.spacing_mut().item_spacing.y = 1.0;
            egui::ScrollArea::vertical().max_height(300.0).show(ui, |ui| {
                for folder in list.folders.iter().filter(|f| f.project == t.project) {
                    if menu_choice(ui, Some(ico(icon::FOLDER_SIMPLE).size(14.0).into()), &folder.name, "", own == Some(folder.id.as_str())).clicked() {
                        picked = Some(Some(folder.id.as_str()));
                    }
                }
            });
            if menu_choice(ui, Some(ico(icon::MINUS).size(14.0).into()), "No folder", "", own.is_none()).clicked() {
                picked = Some(None);
            }
            ui.separator();
            make = menu_item(ui, icon::FOLDER_PLUS, "New folder…", "", p().text).clicked();
        });
        if make || picked.is_some() {
            egui::Popup::close_all(ui.ctx());
        }
        if make {
            self.start_folder(ui.ctx(), &t.project, Some(&t.id));
        } else if let Some(folder) = picked {
            self.file_thread(t, folder);
        }
    }

    fn can_settle(&self, list: &SidebarList, proj: &Project) -> bool {
        let none = proj.id.is_empty();
        !proj.archived && list.threads.iter().any(|t| t.project == proj.id && !(none && t.walled) && !t.settled && t.snooze.is_none() && !t.kept && t.can_fold() && !self.thread_unread(t))
    }

    fn settle_item(&mut self, ui: &mut Ui, project: &str) {
        let settle = ui.add_enabled_ui(self.settle_job.is_none(), |ui| menu_item(ui, icon::CHECK, "Settle finished", "", p().text)).inner;
        if settle.clicked() {
            let (core, project) = (self.core.clone(), project.to_string());
            self.settle_job = Some(spawn_job(ui.ctx(), move || core.settle_finished(Some(&project))));
            ui.close();
        }
    }

    fn project_menu(&mut self, ui: &mut Ui, proj: &Project, can_settle: bool) -> bool {
        let mut rename = false;
        menu_rows(ui);
        ui.set_width(204.0);
        ui.spacing_mut().item_spacing.y = 1.0;
        if !proj.archived && menu_item(ui, icon::PLUS, "New thread", "", p().text).clicked() {
            self.select_project(proj.id.clone());
            ui.close();
        }
        if !proj.archived && menu_item(ui, icon::FOLDER_PLUS, "New folder", "", p().text).clicked() {
            self.start_folder(ui.ctx(), &proj.id, None);
            ui.close();
        }
        if can_settle {
            self.settle_item(ui, &proj.id);
        }
        if menu_item(ui, icon::PENCIL_SIMPLE, "Rename", "", p().text).clicked() {
            rename = true;
            ui.close();
        }
        let (bell, mute_label) = if proj.muted { (icon::BELL, "Unmute notifications") } else { (icon::BELL_SLASH, "Mute notifications") };
        if menu_item(ui, bell, mute_label, "", p().text).clicked() {
            self.core.set_project_muted(&proj.id, !proj.muted);
            ui.close();
        }
        if menu_item(ui, icon::GEAR_SIX, "Project settings…", "", p().text).clicked() {
            self.open_project_settings(ui.ctx(), &proj.id);
            ui.close();
        }
        let (main, repos) = {
            let st = self.core.lock();
            let main = proj.parent.as_deref().and_then(|id| st.project(id)).filter(|_| st.may_leave(proj)).map(|main| main.name.clone());
            (main, if proj.combined() { st.repos(&proj.id).map(|p| p.id.clone()).collect() } else { vec![] })
        };
        if let Some(main) = main && menu_item(ui, icon::ARROW_UP_RIGHT, &format!("Take out of {main}"), "", p().text).clicked() {
            self.take_out(std::slice::from_ref(&proj.id));
            ui.close();
        }
        if !repos.is_empty() && menu_item(ui, icon::GIT_FORK, "Split up", "", p().text).clicked() {
            self.take_out(&repos);
            ui.close();
        }
        if !proj.combined() && menu_item(ui, icon::FOLDER_OPEN, "Show in Finder", "", p().text).clicked() {
            let path = proj.path.clone();
            std::thread::spawn(move || {
                let _ = std::process::Command::new("open").arg("-R").arg(path).status();
            });
            ui.close();
        }
        ui.separator();
        let (close_icon, close_label) = if proj.archived { (icon::ARROW_COUNTER_CLOCKWISE, "Reopen project") } else { (icon::X, "Close project") };
        if menu_item(ui, close_icon, close_label, "", p().text).clicked() {
            self.core.set_project_archived(&proj.id, !proj.archived);
            if proj.archived {
                self.select_project(proj.id.clone());
            } else if self.project.as_deref() == Some(&proj.id) {
                self.project = self.core.lock().projects.iter().find(|p| !p.archived).map(|p| p.id.clone());
                self.thread = None;
                self.compare = None;
                self.drawer_shells.discard_shown();
            }
            ui.close();
        }
        if menu_item(ui, icon::TRASH, "Remove from Leo…", "", p().danger).clicked() {
            ui.data_mut(|data| data.insert_temp(egui::Id::new(REMOVE), proj.id.clone()));
            ui.close();
        }
        rename
    }

    fn thread_rows(&mut self, ui: &mut Ui, rows: &[&Thread], list: &SidebarList) {
        let leave_scope = ui.id().with("thread-leaving");
        for (i, t) in rows.iter().enumerate() {
            draw_leaving::<String>(ui, leave_scope, i, |ui, title| {
                row_of(ui, self.thread_row_height(), title, false, 0.0, |ui| {
                    ui.add(egui::Label::new(RichText::new(title).color(p().muted)).truncate());
                });
            });
            let paired = t.pair.is_some() && rows.iter().any(|x| x.id != t.id && x.pair == t.pair);
            if paired && (i == 0 || rows[i - 1].pair != t.pair) {
                self.pair_row(ui, t, if list.home(t).is_some() && !t.settled && t.snooze.is_none() { 16.0 } else { 0.0 });
            }
            self.thread_row(ui, t, list, paired, leave_scope, i);
        }
        draw_leaving_after::<String>(ui, leave_scope, rows.len(), |ui, title| {
            row_of(ui, self.thread_row_height(), title, false, 0.0, |ui| {
                ui.add(egui::Label::new(RichText::new(title).color(p().muted)).truncate());
            });
        });
    }

    fn thread_row_height(&self) -> f32 {
        if self.compact_sidebar { 25.0 } else { CARD_ROW }
    }

    fn pair_row(&mut self, ui: &mut Ui, t: &Thread, indent: f32) {
        let Some(pair) = t.pair.clone() else { return };
        let selected = !self.show_agents && self.compare.as_ref().is_some_and(|c| c.pair == pair);
        let color = if selected { p().text } else { p().muted };
        let height = if self.compact_sidebar { 25.0 } else { 32.0 };
        let resp = row_of(ui, height, &format!("Compare: {}", t.title), selected, indent, |ui| {
            ui.add_sized([10.0, 16.0], egui::Label::new(ico(icon::GIT_FORK).size(13.0).color(p().faint)));
            ui.add(egui::Label::new(RichText::new(&t.title).color(color)).truncate());
        });
        self.hot.insert("pair", resp.rect);
        if resp.on_hover_text("Compare the two attempts").clicked() {
            self.open_compare(t.project.clone(), pair);
        }
    }

    fn thread_row(&mut self, ui: &mut Ui, t: &Thread, list: &SidebarList, paired: bool, leave_scope: egui::Id, row_idx: usize) {
        let rename_id = egui::Id::new(RENAME);
        let edit_id = rename_id.with(&t.id);
        let mut draft = ui.data(|data| data.get_temp::<(String, String)>(rename_id)).filter(|(id, _)| id == &t.id).map(|(_, title)| title);
        let renaming = draft.is_some();
        let filtering = ui.data(|d| d.get_temp::<String>(egui::Id::new(FILTER))).is_some_and(|q| !q.is_empty());
        let away = (t.settled || t.snooze.is_some()) && !filtering;
        let (show_status, show_plan, show_branch) = self.row_fields;
        let card = !away && !self.compact_sidebar;
        let folder = list.home(t).filter(|_| !away);
        let running = show_status && matches!(t.status, Status::Running | Status::Stopping) && !t.archived;
        let height = if away { SETTLED_HEIGHT } else { self.thread_row_height() };
        let slot = egui::Rect::from_min_size(ui.cursor().min, egui::vec2(ui.available_width(), height));
        if away {
            let key = egui::Id::new(SETTLED).with("reveal");
            if ui.data(|d| d.get_temp::<String>(key)).as_ref() == Some(&t.id) {
                ui.scroll_to_rect(slot, None);
                ui.data_mut(|d| d.remove::<String>(key));
            }
        }
        let held = Held::Thread(t.id.clone());
        if !away && !paired {
            let within = folder.map_or_else(|| format!("{}/{}", t.project, t.pinned), |f| format!("{}/f/{}", t.project, f.id));
            self.slots.push(carry::Slot { held: held.clone(), within, rect: slot, head: slot });
        }
        if !away && t.snooze.is_none() && self.jump.since.is_none() && !self.sidebar_hidden && self.jump.rows.len() < picker::KEYS.len() && ui.clip_rect().expand(4.0).contains_rect(slot) {
            self.jump.rows.push(t.id.clone());
        }
        let number = self.jump.rows.iter().position(|id| self.jump.shown && !away && *id == t.id);
        if draft.is_none()
            && !ui.is_rect_visible(slot)
            && !ui.memory(|m| m.has_focus(ui.next_auto_id()))
            && !egui::Popup::is_any_open(ui.ctx())
        {
            // Scrolled out of view: hold the row's place and both auto ids `row` takes (row and content), so the rows
            // after it keep their ids, and skip the rest. Laying out hundreds of hidden rows cost most of a frame.
            ui.allocate_space(slot.size());
            ui.skip_ahead_auto_ids(1);
            return;
        }
        let branch = (running && card || show_branch).then(|| worktree_branch(&self.core.lock(), t)).flatten();
        let selected = self.picked_thread().is_some_and(|open| {
            std::iter::successors(list.get(open), |x| list.get(x.parent.as_deref()?)).any(|x| x.id == t.id)
        });
        let model = paired.then(|| model_label(&self.core.lock(), &t.model));
        let mut title_rect = None;
        let mut edit = None;
        let mut archive = false;
        let mut fold = false;
        let mut wake = false;
        let mut over_action = false;
        let unread = !t.archived && (t.unread || (!selected && self.thread_unread(t)));
        let project = list.projects.iter().find(|p| p.id == t.project).or_else(|| t.project.is_empty().then_some(&list.none));
        let pull = if !t.settled && t.snooze.is_none() && !t.archived && t.status == Status::Idle {
            row_pull(t, ui.data(|d| d.get_temp(egui::Id::new(("thread-pull", &t.id)))))
        } else { None };
        let quiet = (running && card).then(|| {
            let st = self.core.lock();
            st.thread(&t.id).and_then(|live| st.quiet_minutes(live))
        }).flatten();
        let (working, waiting) = list.agents(&t.id);
        let word = match t.status {
            _ if t.archived => None,
            Status::WaitingApproval => Some(("Needs you", p().warn)),
            Status::Running | Status::Stopping => Some(("Working", p().muted)),
            Status::Failed => Some(("Failed", p().bad)),
            _ => None,
        };
        let shown_word = word.filter(|_| t.status == Status::WaitingApproval || show_status);
        let color = if t.archived || t.settled || t.snooze.is_some() {
            p().faint
        } else if selected || unread {
            p().text
        } else {
            p().muted
        };
        let opacity = ui.opacity();
        if let Some((_, at)) = self.pinned_at.as_ref().filter(|(id, _)| id == &t.id) {
            ui.multiply_opacity(0.25 + 0.75 * reveal(ui.ctx(), *at, BASE));
        }
        if Self::holding(ui.ctx(), &held) {
            ui.multiply_opacity(0.4);
        }
        let now = crate::core::unix_now();
        let age_text = match (pull, shown_word) {
            _ if t.snooze.is_some() => crate::core::snooze::short_label(now, t.snooze.map_or(now, |s| s.until)),
            _ if card && t.busy() => "now".to_string(),
            _ if card => compact_age(now, t.last_active),
            (Some((n, _)), _) => format!("PR #{n}"),
            (_, Some((word, _))) => word.to_string(),
            _ if t.archived => "archived".to_string(),
            _ => compact_age(now, t.last_active),
        };
        let status = card.then(|| {
            if let Some((start, _)) = running.then(|| self.core.turn_started_at(&t.id, t.turn)).flatten() {
                let (elapsed, next) = working_time(start.elapsed());
                ui.ctx().request_repaint_after(next);
                return Some(quiet.map_or_else(|| (format!("Working {elapsed}"), p().running), |minutes| (format!("Quiet {minutes} min"), p().warn)));
            }
            if running {
                return Some(("Working".into(), p().running));
            }
            shown_word.map(|(word, color)| (word.to_string(), color)).or_else(|| {
                let word = match t.status {
                    _ if !show_status => return None,
                    _ if t.archived => "Archived",
                    _ if t.status == Status::Cancelled || t.last_turn_stopped => "Stopped",
                    _ if t.turn == 0 => if t.imported.is_some() { "Imported" } else { "New" },
                    _ if t.harness.pull.merge && pull.is_some_and(|(_, merged)| !merged) => return Some(("Merging".into(), p().faint)),
                    _ => "Done",
                };
                Some((word.into(), p().faint))
            })
        }).flatten();
        let mut end_slot = |ui: &mut Ui, hovered: bool, dim: bool| {
            if renaming {
                return;
            }
            if let Some(at) = number {
                return kbd_styled(ui, &format!("⌘{}", at + 1), p().selected(), p().line, p().text);
            }
            let min_slot = if t.archived || t.settled || t.snooze.is_some() { 52.0 } else { 28.0 };
            let slot_w = if !card && (pull.is_some() || shown_word.is_some() || t.snooze.is_some()) {
                ui.painter().layout_no_wrap(age_text.clone(), medium(12.0), p().text).size().x.max(min_slot)
            } else if card { ui.painter().layout_no_wrap(age_text.clone(), egui::FontId::proportional(12.0), p().text).size().x.max(20.0) } else { min_slot };
            let can_fold = t.can_fold() && working + waiting == 0;
            let slot_id = ui.id().with(("thread-end", &t.id));
            row_end_slot(
                ui,
                slot_id,
                hovered,
                slot_w,
                20.0,
                |ui| {
                    if card {
                        ui.label(RichText::new(&age_text).size(11.5).color(p().faint));
                    } else if let Some((_, merged)) = pull {
                        ui.label(RichText::new(&age_text).font(medium(12.0)).color(if merged { p().merged } else { p().good }));
                    } else if let Some((word, color)) = shown_word.filter(|_| t.snooze.is_none()) {
                        ui.label(RichText::new(word).font(medium(12.0)).color(color)).on_hover_text(compact_age(now, t.last_active));
                    } else if away {
                        if dim { ui.multiply_opacity(0.49); }
                        ui.label(RichText::new(&age_text).size(12.0).color(p().muted));
                    } else if !age_text.is_empty() {
                        ui.label(RichText::new(&age_text).size(11.5).color(p().faint));
                    }
                },
                |ui| {
                    // small() skips Button's interact_size.y (28pt) clamp that shifted the icon 4pt below center.
                    let mut action = |ui: &mut Ui, glyph, label| {
                        let button = ui.add(egui::Button::new(ico(glyph).color(p().muted)).frame(false).small().min_size(egui::vec2(20.0, 20.0)));
                        button.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, label));
                        over_action |= button.contains_pointer();
                        button.on_hover_text(label).clicked()
                    };
                    if t.archived || t.settled || t.snooze.is_some() || !can_fold {
                        archive = action(ui, icon::ARCHIVE, if t.archived { "Unarchive" } else { "Archive" });
                    }
                    if t.settled {
                        fold = action(ui, icon::ARROW_COUNTER_CLOCKWISE, "Unsettle");
                    } else if t.snooze.is_some() {
                        wake = action(ui, icon::ALARM, "Wake now");
                    } else if can_fold {
                        fold = action(ui, icon::CHECK, "Settle now");
                    }
                },
            );
        };
        let later = t.later.first().map(|later| later::when(&self.core.lock(), t, later, now));
        let marks = |ui: &mut Ui| {
            if let Some((words, held)) = &later {
                let tip = if *held { words.clone() } else { format!("Waiting message: {words}") };
                ui.label(ico(icon::CLOCK).size(12.0).color(p().faint)).on_hover_text(tip);
            }
            if unread && !away {
                let (at, seen) = ui.allocate_exact_size(egui::vec2(8.0, 16.0), Sense::hover());
                ui.painter().circle_filled(at.center(), 4.0, p().agent);
                seen.on_hover_text("Unread");
            }
            if !away && t.muted {
                ui.label(ico(icon::BELL_SLASH).size(12.0).color(p().faint)).on_hover_text("Notifications muted");
            }
            if !away && t.pinned && (!card || filtering) {
                ui.label(ico(icon::PUSH_PIN).size(12.0).color(p().faint)).on_hover_text("Pinned");
            }
        };
        let counts = |ui: &mut Ui| {
            for (count, glyph, color, what) in [(waiting, icon::WARNING, p().warn, "need you"), (working, icon::CIRCLE_NOTCH, p().running, "working")] {
                if count > 0 {
                    ui.label(RichText::new(count.to_string()).size(12.0).color(color)).on_hover_text(format!("Agents {what}: {count}"));
                    ui.label(ico(glyph).size(12.0).color(color));
                }
            }
            if let Some((done, total)) = t.harness.progress().filter(|(done, total)| !away && show_plan && (t.busy() || done < total)) {
                ui.label(RichText::new(format!("{done}/{total}")).size(12.0).color(p().faint)).on_hover_text("Plan steps done");
            }
        };
        let mut name = |ui: &mut Ui, dim: bool| {
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                if let Some(title) = &mut draft {
                    let font = if !card { egui::TextStyle::Body.resolve(ui.style()) } else if unread { medium(13.0) } else { reading(13.0) };
                    edit = Some(rename_field(ui, edit_id, title, font, p().text, 32.0));
                    return;
                }
                if dim { ui.multiply_opacity(0.68); }
                let title = RichText::new(model.as_deref().unwrap_or(&t.title)).color(if away { p().text } else { color });
                let title = if card { title.font(if unread { medium(13.0) } else { reading(13.0) }) } else if unread { title.font(medium(egui::TextStyle::Body.resolve(ui.style()).size)) } else { title };
                title_rect = Some(ui.add(egui::Label::new(title).truncate().show_tooltip_when_elided(false)).rect);
            });
        };
        let resp = row_of(ui, height, &t.title, selected, if paired { 16.0 } else { 0.0 } + if folder.is_some() { 16.0 } else { 0.0 }, |ui| {
            if !renaming && !ui.is_rect_visible(ui.max_rect()) {
                return;
            }
            let hovered = ui.rect_contains_pointer(ui.max_rect());
            if card {
                let text = CardText { status, mac: None, branch: branch.as_deref() };
                return thread_card(ui, &face(t), t.provider, text, |ui| {
                    end_slot(ui, hovered, false);
                    marks(ui);
                    name(ui, false);
                }, |ui| {
                    if let Some((n, merged)) = pull {
                        ui.spacing_mut().item_spacing.x = 3.0;
                        ui.label(RichText::new(n.to_string()).size(11.5).color(p().faint)).on_hover_text(format!("Pull request #{n}{}", if merged { ", merged" } else { "" }));
                        ui.label(ico(if merged { icon::GIT_MERGE } else { icon::GIT_PULL_REQUEST }).size(12.0).color(p().faint));
                        ui.add_space(5.0);
                    }
                    counts(ui);
                });
            }
            let dim = away && !selected && !hovered;
            if away {
                if let Some(project) = project {
                    ui.scope(|ui| {
                        if dim { ui.multiply_opacity(0.49); }
                        self.project_badge(ui, project, 16.0, Sense::hover());
                    });
                }
            } else {
                let mark = if t.busy() {
                    blot(ui, 10.0, if t.archived { p().faint } else if t.status == Status::WaitingApproval { p().warn } else { p().running })
                } else {
                    dot(ui, if t.archived { p().faint } else { status_color(t) })
                };
                if let Some((word, _)) = word {
                    mark.on_hover_text(word);
                }
            }
            ui.scope(|ui| {
                if dim || !away && (t.archived || t.settled || t.snooze.is_some()) {
                    ui.multiply_opacity(0.5);
                }
                agent_mark(ui, &face(t), t.provider, None);
            });
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                end_slot(ui, hovered, dim);
                marks(ui);
                counts(ui);
                if let Some(branch) = branch.as_ref().filter(|_| !away && ui.available_width() >= 140.0) {
                    let size = egui::vec2((ui.available_width() * 0.4).min(96.0), 20.0);
                    ui.allocate_ui_with_layout(size, Layout::right_to_left(Align::Center), |ui| {
                        ui.add(egui::Label::new(RichText::new(branch).font(mono(11.0)).color(p().faint)).truncate().show_tooltip_when_elided(false));
                    });
                }
                name(ui, dim);
            });
        });
        ui.set_opacity(opacity);
        if !away && !paired && !renaming && !filtering {
            self.hold(&resp, held);
        }
        if !over_action && draft.is_none() {
            self.peek_thread(&resp, t, project);
        }
        if let Some((edit, title)) = edit.zip(draft) {
            if edit.lost_focus() {
                if ui.input(|input| input.key_pressed(Key::Enter)) {
                    self.core.rename(&t.id, &title);
                }
                ui.data_mut(|data| data.remove::<(String, String)>(rename_id));
            } else if edit.changed() {
                ui.data_mut(|data| data.insert_temp(rename_id, (t.id.clone(), title)));
            }
        }
        if self.beside_on_screen() == Some(t.id.as_str()) {
            ui.painter().rect_stroke(resp.rect, 8, Stroke::new(1.0, p().line), egui::StrokeKind::Inside);
        }
        let mut rename =
            resp.double_clicked() && resp.interact_pointer_pos().is_some_and(|pos| title_rect.is_some_and(|rect| rect.contains(pos)));
        resp.context_menu(|ui| {
            menu_rows(ui);
            ui.set_width(204.0);
            ui.spacing_mut().item_spacing.y = 1.0;
            if menu_item(ui, icon::PENCIL_SIMPLE, "Rename", "", p().text).clicked() {
                rename = true;
                ui.close();
            }
            if menu_item(ui, icon::COPY, "Copy title", "", p().text).clicked() {
                ui.ctx().copy_text(t.title.clone());
                ui.close();
            }
            if t.snooze.is_none() && menu_item(ui, icon::PUSH_PIN, if t.pinned { "Unpin" } else { "Pin to top" }, "", p().text).clicked() {
                self.pinned_at = Some((t.id.clone(), Instant::now()));
                let pinned = !t.pinned;
                for id in pair_ids(t, &list.threads) {
                    self.core.set_thread(&id, |t| t.pinned = pinned);
                }
                ui.close();
            }
            let (eye_icon, unread_label) = if unread { (icon::EYE_SLASH, "Mark as read") } else { (icon::EYE, "Mark as unread") };
            if menu_item(ui, eye_icon, unread_label, "", p().text).clicked() {
                if unread {
                    self.seen_turn.insert(t.id.clone(), t.turn);
                    self.core.mark_seen(&t.id);
                } else {
                    self.seen_turn.remove(&t.id);
                    self.core.set_thread(&t.id, |t| t.unread = true);
                }
                ui.close();
            }
            let (bell_icon, mute_label) = if t.muted { (icon::BELL, "Unmute notifications") } else { (icon::BELL_SLASH, "Mute notifications") };
            if menu_item(ui, bell_icon, mute_label, "", p().text).clicked() {
                self.core.set_thread(&t.id, |t| t.muted = !t.muted);
                ui.close();
            }
            if beside::can_open(t) && menu_item(ui, icon::SQUARE_SPLIT_HORIZONTAL, "Open beside", "", p().text).clicked() {
                self.open_beside(&t.id);
                ui.close();
            }
            if popout::can_pop(t) && menu_item(ui, icon::PICTURE_IN_PICTURE, "Pop out", "", p().text).clicked() {
                self.pop_out(ui.ctx(), &t.id);
                ui.close();
            }
            self.folder_menu(ui, t, list);
            self.snooze_menu(ui, t, Some((leave_scope, row_idx, height)));
            if !t.settled && t.snooze.is_none() && !t.busy() && working + waiting == 0 {
                self.move_menu(ui, t);
            }
            ui.separator();
            if (t.settled || t.can_fold() && working + waiting == 0)
                && menu_item(ui, if t.settled { icon::ARROW_COUNTER_CLOCKWISE } else { icon::CHECK }, if t.settled { "Unsettle" } else { "Settle" }, "", p().text).clicked() {
                fold = true;
                ui.close();
            }
            if menu_item(ui, icon::ARCHIVE, if t.archived { "Unarchive" } else { "Archive" }, "", p().text).clicked() {
                archive = true;
                ui.close();
            }
            if menu_item(ui, icon::TRASH, "Delete", "", p().danger).clicked() {
                ui.data_mut(|data| data.insert_temp(egui::Id::new(DELETE), t.id.clone()));
                ui.close();
            }
        });
        if selected {
            self.snoozing.open_row = Some((leave_scope, row_idx, height));
        }
        if wake {
            self.wake_thread(&t.id);
            self.uncover(list, t);
            mark_leaving(ui.ctx(), leave_scope, row_idx, t.title.clone(), height);
        } else if fold {
            if self.core.set_settled(&t.id, !t.settled) {
                mark_leaving(ui.ctx(), leave_scope, row_idx, t.title.clone(), height);
                if !t.settled {
                    self.toast_with_action(format!("Settled “{}”", t.title), "Undo", ToastAction::Unsettle(vec![t.id.clone()]));
                } else {
                    self.uncover(list, t);
                }
            }
        } else if archive {
            if !t.archived {
                mark_leaving(ui.ctx(), leave_scope, row_idx, t.title.clone(), height);
            }
            self.core.set_archived(&t.id, !t.archived);
            if !t.archived {
                let held = match t.later.len() {
                    0 => String::new(),
                    1 => ". Its waiting message is held".into(),
                    n => format!(". Its {n} waiting messages are held"),
                };
                self.toast_with_action(format!("Archived “{}”{held}", t.title), "Undo", ToastAction::Unarchive(t.id.clone()));
            }
        } else if resp.clicked() {
            self.open_thread(t.project.clone(), t.id.clone());
        }
        if rename {
            start_rename(ui.ctx(), RENAME, &t.id, t.title.clone());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all_of<'a>(a: &'a Thread, b: &'a Thread, c: &'a Thread) -> Vec<&'a Thread> {
        vec![a, b, c]
    }

    #[test]
    fn rows_sort_with_pinned_first_and_pairs_together() {
        let thread = |title: &str, last_active: i64| {
            let value = serde_json::json!({
                "id": title, "name": title, "project": "p", "parent": null, "title": title, "provider": "claude", "model": "default",
                "effort": "high", "cwd": null, "tier": null, "status": "Idle", "session": null, "depth": 0, "final_text": null,
                "last_active": last_active,
            });
            serde_json::from_value::<Thread>(value).unwrap()
        };
        let (mut newest, mut middle, oldest) = (thread("b", 1), thread("c", 3), thread("a", 2));
        assert!(!oldest.pinned && !oldest.muted && !oldest.unread);
        middle.status = Status::WaitingApproval;
        let titles = |list: Vec<&Thread>| list.iter().map(|t| t.title.clone()).collect::<String>();
        let order = |all: &[&Thread], sort| titles(arrange(all.to_vec(), sort, |_| false, |_| false));
        let all = [&newest, &middle, &oldest];
        assert_eq!(order(&all, SidebarSort::Created), "bca");
        assert_eq!(order(&all, SidebarSort::Recent), "cab");
        assert_eq!(order(&all, SidebarSort::Alphabetical), "abc");
        assert_eq!(order(&all, SidebarSort::Status), "cba");
        let mut pinned = oldest.clone();
        pinned.pinned = true;
        assert_eq!(order(&[&newest, &middle, &pinned], SidebarSort::Created), "abc");
        newest.pair = Some("x".into());
        let mut partner = oldest.clone();
        partner.pair = Some("x".into());
        assert_eq!(order(&[&newest, &middle, &partner], SidebarSort::Created), "abc");
        let waiting = titles(arrange(all_of(&middle, &oldest, &newest), SidebarSort::Status, |t| t.title == "a", |_| false));
        assert_eq!(waiting, "cab");
        assert_eq!(pair_ids(&newest, &[newest.clone(), middle.clone(), partner.clone()]), ["b", "a"]);
        assert_eq!(pair_ids(&middle, &[newest.clone(), middle.clone(), partner.clone()]), ["c"]);
    }

    #[test]
    fn old_settings_keep_todays_behavior() {
        let s: Settings = serde_json::from_str("{}").unwrap();
        assert_eq!(s, Settings::default());
        assert!(!s.send_on_enter && !s.steer_mid_turn && !s.notify_sound && s.notify_finished && s.notify_approval && s.notify_failed);
        assert_eq!((s.ui_zoom, s.transcript_font.as_str(), s.transcript_size, s.chat_width), (1.0, "inter", 14.0, 760.0));
        assert_eq!((s.sidebar_sort, s.row_status, s.row_plan, s.row_branch), (SidebarSort::Created, true, true, false));
        assert_eq!(s.background_strength.as_str(), "normal");
        assert_eq!(s.accent.as_str(), "default");
        assert_eq!((s.code_size.as_str(), s.background.as_str(), s.auto_move), ("13", "none", AutoMove::AtLimit));
        assert!(!s.compact_sidebar && !s.tools_open && s.sidebar_usage && !s.clock_24h && !s.agents_board);
        let bad: Settings = serde_json::from_str(r#"{"background":"mars","background_strength":"max","accent":"neon","code_size":"xl"}"#).unwrap();
        assert_eq!(super::sky::scene(&bad.background), "none");
        assert_eq!(super::sky::strength(&bad.background_strength), "normal");
        assert_eq!(crate::theme::accent_id(&bad.accent), "default");
        assert_eq!(crate::theme::code_points(&bad.code_size), 13.0);
    }

    #[test]
    fn sidebar_draws_only_rows_in_view_and_keeps_their_place() {
        let dir = crate::core::tests::TestDir::new();
        let store = crate::store::Store::open(dir.0.clone());
        let lock = store.lock().unwrap();
        let mut app = App::new(crate::core::Core::new(store, || {}), lock, Default::default());
        let project = app.core.open_project(&dir.0.to_string_lossy());
        for i in 0..200 {
            let id = app.core.new_thread(&project, Provider::Claude, "default", None);
            app.core.edit(&id, |t| t.title = format!("Row {i:03}"));
        }
        let ctx = egui::Context::default();
        crate::theme::install(&ctx);
        let titles = |height: f32, app: &mut App| {
            let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(260.0, height))), ..Default::default() };
            let mut rows: Vec<(String, f32)> = Vec::new();
            for _ in 0..3 {
                let output = ctx.run_ui(input.clone(), |ui| app.sidebar(ui));
                rows = output.shapes.iter().filter_map(|s| match &s.shape {
                    egui::Shape::Text(t) if t.galley.text().starts_with("Row ") => Some((t.galley.text().to_string(), t.pos.y)),
                    _ => None,
                }).collect();
            }
            rows
        };
        let short = titles(600.0, &mut app);
        let tall = titles(12000.0, &mut app);
        assert!(!short.is_empty() && short.len() < 30, "only rows in view are drawn: {}", short.len());
        assert_eq!(tall.len(), 200);
        for (title, y) in &short {
            let full = tall.iter().find(|(t, _)| t == title).unwrap();
            assert!((full.1 - y).abs() < 0.5, "{title} moved from {} to {y}", full.1);
        }
    }

    #[test]
    fn settled_rows_fold_at_narrow_and_wide_widths() {
        let dir = crate::core::tests::TestDir::new();
        let store = crate::store::Store::open(dir.0.clone());
        let lock = store.lock().unwrap();
        let mut app = App::new(crate::core::Core::new(store, || {}), lock, Default::default());
        let project = app.core.open_project(&dir.0.to_string_lossy());
        let id = app.core.new_thread(&project, Provider::Agy, "default", None);
        app.core.rename(&id, "Folded reply");
        assert!(app.core.set_settled(&id, true));
        let ctx = egui::Context::default();
        crate::theme::install(&ctx);
        for width in [200.0, 320.0] {
            let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(width, 700.0))), ..Default::default() };
            let output = ctx.run_ui(input, |ui| app.sidebar(ui));
            let labels: Vec<_> = output.shapes.iter().filter_map(|s| match &s.shape {
                egui::Shape::Text(t) => Some(t.galley.text()),
                _ => None,
            }).collect();
            assert!(labels.contains(&"Settled"), "{labels:?}");
            assert!(!labels.contains(&"Folded reply"));
        }
    }

    #[test]
    fn settled_list_orders_projects_together_and_restores_a_row() {
        let dir = crate::core::tests::TestDir::new();
        let store = crate::store::Store::open(dir.0.clone());
        let lock = store.lock().unwrap();
        let core = crate::core::Core::new(store, || {});
        let mut app = App::new(core.clone(), lock, Default::default());
        let add = |title: &str, age| {
            let path = dir.0.join(title);
            std::fs::create_dir(&path).unwrap();
            let project = core.open_project(&path.to_string_lossy());
            let id = core.new_thread(&project, Provider::Claude, "default", None);
            core.rename(&id, title);
            core.edit(&id, |t| t.last_active = crate::core::unix_now() - age);
            assert!(core.set_settled(&id, true));
            id
        };
        let old = add("Older", 300);
        let new = add("Newer", 60);
        core.rename(&old, "Old task");
        core.rename(&new, "New task");
        app.thread = Some(new.clone());
        let ctx = egui::Context::default();
        crate::theme::install(&ctx);
        ctx.data_mut(|d| d.insert_temp(egui::Id::new(SETTLED), true));
        let mut frame = |events| {
            let input = egui::RawInput { events, screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(320.0, 800.0))), ..Default::default() };
            let output = ctx.run_ui(input, |ui| app.sidebar(ui));
            output.shapes.into_iter().filter_map(|s| match s.shape {
                egui::Shape::Text(t) => Some((t.galley.text().to_owned(), t.pos + t.galley.size() / 2.0, t.galley.rows.first()?.visuals.mesh.vertices.first()?.color)),
                _ => None,
            }).collect::<Vec<_>>()
        };
        let labels = frame(vec![]);
        let row = |name: &str| labels.iter().rev().find(|x| x.0 == name).unwrap();
        assert_eq!(labels.iter().filter(|x| x.0.starts_with("Settled")).count(), 1);
        assert_eq!(labels.iter().filter(|x| x.0 == "No active threads").count(), 2);
        assert!(row("Settled").1.y < row("New task").1.y && row("New task").1.y < row("Old task").1.y);
        assert_ne!(row("New task").2, row("Old task").2);
        let hover = egui::Event::PointerMoved(row("Old task").1);
        let mut labels = Vec::new();
        for _ in 0..15 { labels = frame(vec![hover.clone()]); }
        let pos = labels.iter().find(|x| x.0 == icon::ARROW_COUNTER_CLOCKWISE).unwrap().1;
        frame(vec![egui::Event::PointerMoved(pos)]);
        for pressed in [true, false] {
            frame(vec![egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() }]);
        }
        assert!(!core.lock().thread(&old).unwrap().settled);
        assert!(core.lock().thread(&new).unwrap().settled);
        ctx.data_mut(|d| d.insert_temp(egui::Id::new(FILTER), "New task".to_string()));
        let labels = frame(vec![]);
        assert!(!labels.iter().any(|x| x.0 == "Settled"));
        assert!(labels.iter().any(|x| x.0 == "New task"));
    }

    #[test]
    fn settled_attempts_of_a_pair_stay_together() {
        let dir = crate::core::tests::TestDir::new();
        let store = crate::store::Store::open(dir.0.clone());
        let core = crate::core::Core::new(store, || {});
        let project = core.open_project(&dir.0.to_string_lossy());
        let threads: Vec<Thread> = [(30, Some("p")), (20, None), (10, Some("p"))].into_iter().map(|(at, pair)| {
            let id = core.new_thread(&project, Provider::Claude, "default", None);
            core.edit(&id, |t| {
                t.last_active = at;
                t.pair = pair.map(str::to_string);
            });
            core.lock().thread(&id).unwrap().list_entry()
        }).collect();
        let order: Vec<_> = settled_order(threads.iter().rev().collect()).iter().map(|t| t.last_active).collect();
        assert_eq!(order, [10, 30, 20]);
    }

    struct Stage {
        app: App,
        core: Arc<Core>,
        ctx: egui::Context,
        time: f64,
        step: f64,
        dir: Arc<crate::core::tests::TestDir>,
    }

    impl Stage {
        fn new() -> Self {
            let dir = crate::core::tests::TestDir::new();
            let store = crate::store::Store::open(dir.0.join("data"));
            let lock = store.lock().unwrap();
            let core = Core::new(store, || {});
            let ctx = egui::Context::default();
            crate::theme::install(&ctx);
            Self { app: App::new(core.clone(), lock, Default::default()), core, ctx, time: 0.0, step: 0.4, dir }
        }

        fn project(&self, name: &str) -> String {
            let path = self.dir.0.join(name);
            std::fs::create_dir_all(&path).unwrap();
            self.core.open_project(&path.to_string_lossy())
        }

        fn thread(&self, project: &str, title: &str) -> String {
            let id = self.core.new_thread(project, Provider::Claude, "default", None);
            self.core.rename(&id, title);
            id
        }

        fn frame(&mut self, modifiers: egui::Modifiers, events: Vec<egui::Event>) -> Vec<(String, egui::Pos2)> {
            self.time += self.step;
            let screen_rect = Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(300.0, 1400.0)));
            let input = egui::RawInput { screen_rect, time: Some(self.time), modifiers, events, ..Default::default() };
            let app = &mut self.app;
            let output = self.ctx.run_ui(input, |ui| {
                app.shortcuts(ui);
                app.sidebar(ui);
            });
            output.shapes.iter().filter_map(|s| match &s.shape {
                egui::Shape::Text(t) => Some((t.galley.text().to_string(), t.pos + t.galley.size() / 2.0)),
                _ => None,
            }).collect()
        }

        fn rest(&mut self) -> Vec<(String, egui::Pos2)> {
            (0..3).for_each(|_| drop(self.frame(Default::default(), vec![])));
            self.frame(Default::default(), vec![])
        }

        fn titles(&mut self) -> Vec<String> {
            let known: HashSet<String> = self.core.lock().threads.iter().map(|t| t.title.clone()).collect();
            let mut shown = self.rest();
            shown.retain(|(text, _)| known.contains(text));
            shown.sort_by(|a, b| a.1.y.total_cmp(&b.1.y));
            shown.into_iter().map(|(text, _)| text).collect()
        }
    }

    fn place_of(shown: &[(String, egui::Pos2)], text: &str) -> egui::Pos2 {
        shown.iter().find(|(s, _)| s == text).unwrap_or_else(|| panic!("{text}: {shown:?}")).1
    }

    #[test]
    fn threads_without_a_project_get_a_group_only_when_there_are_some() {
        let mut stage = Stage::new();
        let project = stage.project("campus");
        stage.thread(&project, "Campus work");
        let group = |stage: &mut Stage| stage.rest().iter().any(|(text, _)| text == NO_PROJECT);
        assert!(!group(&mut stage));
        let captain = stage.thread("", "A walled job");
        stage.core.edit(&captain, |t| t.walled = true);
        assert!(!group(&mut stage), "a captain's job is not a question");
        let id = stage.core.new_chat(Provider::Claude, "default");
        stage.core.rename(&id, "Why is the sky blue");
        assert!(group(&mut stage));
        assert!(stage.titles().contains(&"Why is the sky blue".to_string()));
        stage.app.show_project(Some(project));
        assert!(!group(&mut stage), "a single project shows only its own threads");
        stage.app.show_project(Some(String::new()));
        assert_eq!(stage.titles(), ["Why is the sky blue"], "the No project folder shows only its own threads");
        stage.app.new_thread_on_show();
        assert!(stage.app.no_project(), "a new thread starts where the list is");
        stage.core.set_settled(&id, true);
        assert!(group(&mut stage), "the open folder stays when it is empty");
    }

    #[test]
    fn a_draft_follows_the_picked_project_and_back() {
        let mut stage = Stage::new();
        let project = stage.project("campus");
        stage.app.project = Some(project.clone());
        stage.app.new_thread();
        stage.app.sync_draft();
        stage.app.draft = "why is the sky blue".into();
        stage.app.start_in(String::new());
        assert_eq!((stage.app.project.as_deref(), stage.app.draft.as_str()), (Some(""), "why is the sky blue"));
        assert!(stage.app.no_project() && !stage.app.can_copy());
        stage.app.sync_draft();
        assert_eq!(stage.app.project.as_deref(), Some(""), "the choice stays while writing");
        stage.app.start_in(project.clone());
        assert_eq!((stage.app.project.as_ref(), stage.app.draft.as_str()), (Some(&project), "why is the sky blue"));
        stage.app.ask_without_project();
        stage.app.sync_draft();
        assert_eq!(stage.app.draft, "", "the text moved, it was not copied");
        stage.app.new_thread();
        assert_eq!(stage.app.project, Some(project), "a plain new thread goes back to a project");
    }

    #[test]
    fn the_drawing_and_the_next_thread_keys_follow_one_order() {
        let mut stage = Stage::new();
        let project = stage.project("campus");
        let ids: Vec<String> = ["One", "Two", "Three", "Four"].iter().map(|title| stage.thread(&project, title)).collect();
        stage.core.set_thread(&ids[0], |t| t.pinned = true);
        assert!(stage.core.set_settled(&ids[2], true));
        let want = ["One", "Four", "Two"];
        assert_eq!(stage.titles(), want);
        let list = stage.app.sidebar_list();
        let sections = stage.app.rows(&list, None, "", &Default::default());
        assert_eq!(sections.of(&project).unwrap().threads().iter().map(|t| t.title.as_str()).collect::<Vec<_>>(), want);
        (stage.app.project, stage.app.thread) = (Some(project), Some(ids[0].clone()));
        let (app, mut walked) = (&mut stage.app, vec![]);
        let _ = stage.ctx.run_ui(Default::default(), |ui| {
            walked.clear();
            for _ in 0..3 {
                app.cycle_thread(ui, false);
                walked.push(app.thread.clone().unwrap());
            }
        });
        assert_eq!(walked, [ids[3].clone(), ids[1].clone(), ids[0].clone()]);
    }

    #[test]
    fn holding_command_numbers_the_rows_and_a_digit_opens_the_numbered_one() {
        let mut stage = Stage::new();
        let (campus, notes) = (stage.project("campus"), stage.project("notes"));
        let ids: Vec<String> = ["One", "Two"].iter().map(|title| stage.thread(&campus, title)).collect();
        let read = stage.thread(&notes, "Read");
        stage.rest();
        let cmd = egui::Modifiers::COMMAND;
        let digit = |key| [true, false].map(|pressed| egui::Event::Key { key, physical_key: None, pressed, repeat: false, modifiers: cmd }).to_vec();
        let caps = |shown: &[(String, egui::Pos2)]| shown.iter().filter(|(text, _)| text.starts_with('⌘') && text.ends_with(|c: char| c.is_ascii_digit())).cloned().collect::<Vec<_>>();
        assert!(caps(&stage.frame(cmd, vec![])).is_empty(), "a quick ⌘ shows nothing");
        let shown = stage.frame(cmd, vec![]);
        let numbers = caps(&shown);
        assert_eq!(numbers.iter().map(|(text, _)| text.as_str()).collect::<Vec<_>>(), ["⌘1", "⌘2", "⌘3"]);
        for ((_, at), title) in numbers.iter().zip(["Two", "One", "Read"]) {
            assert!((at.y - place_of(&shown, title).y).abs() < 6.0, "{title}");
        }
        stage.core.set_thread(&ids[0], |t| t.pinned = true);
        stage.frame(cmd, digit(Key::Num3));
        assert_eq!(stage.app.thread.as_ref(), Some(&read));
        stage.frame(cmd, digit(Key::Num1));
        assert_eq!(stage.app.thread.as_ref(), Some(&ids[1]), "the order waits until ⌘ is let go");
        assert!(caps(&stage.rest()).is_empty());
        stage.frame(cmd, digit(Key::Num1));
        assert_eq!(stage.app.thread.as_ref(), Some(&ids[0]), "a quick press needs no numbers");

        stage.app.show_shortcuts = true;
        stage.frame(cmd, digit(Key::Num3));
        assert_eq!(stage.app.thread.as_ref(), Some(&ids[0]));
        stage.app.show_shortcuts = false;
        egui::Popup::open_id(&stage.ctx, egui::Id::new("model-menu"));
        stage.frame(cmd, digit(Key::Num3));
        assert_eq!(stage.app.thread.as_ref(), Some(&ids[0]), "an open menu keeps its own numbers");
    }

    #[test]
    fn one_click_folds_every_project_and_a_restart_keeps_them_folded() {
        let mut stage = Stage::new();
        let (campus, notes) = (stage.project("campus"), stage.project("notes"));
        let id = stage.thread(&campus, "One");
        stage.thread(&notes, "Two");
        assert_eq!(stage.titles().len(), 2);
        let click = |stage: &mut Stage| {
            let at = stage.app.hot["fold-all"].center();
            let button = |pressed| egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
            stage.frame(Default::default(), vec![egui::Event::PointerMoved(at), button(true)]);
            stage.frame(Default::default(), vec![button(false)]);
        };
        stage.core.set_folded([notes.clone()].into());
        click(&mut stage);
        assert!(stage.titles().is_empty(), "a mixed list folds");
        let saved = serde_json::to_string(&*stage.core.lock()).unwrap();
        let again: State = serde_json::from_str(&saved).unwrap();
        assert_eq!(again.folded, [campus.clone(), notes.clone()].into());

        stage.app.open_thread(campus, id);
        assert_eq!(stage.titles(), ["One"], "opening a thread opens its project");
        click(&mut stage);
        assert!(stage.titles().is_empty(), "the open thread's project folds too");
        click(&mut stage);
        assert_eq!(stage.titles().len(), 2);
    }

    #[test]
    fn a_folded_project_marks_what_needs_you_inside_it() {
        let mut stage = Stage::new();
        let (campus, notes) = (stage.project("campus"), stage.project("notes"));
        let id = stage.thread(&campus, "One");
        stage.thread(&notes, "Two");
        let folder = stage.core.new_folder(&campus, Some(&id)).unwrap();
        stage.core.close_folder(&folder, true);
        stage.core.set_folded([campus.clone(), notes.clone()].into());
        let marks = |stage: &mut Stage, color: Color32| {
            stage.rest();
            let app = &mut stage.app;
            let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(300.0, 1400.0))), ..Default::default() };
            let output = stage.ctx.run_ui(input, |ui| app.sidebar(ui));
            output.shapes.iter().filter(|s| matches!(&s.shape, egui::Shape::Circle(c) if c.center.x > BAR && c.fill == color)).count()
        };
        assert_eq!(marks(&mut stage, p().warn), 0);
        stage.core.edit(&id, |t| t.status = Status::WaitingApproval);
        assert_eq!(marks(&mut stage, p().warn), 1);
        stage.core.edit(&id, |t| t.status = Status::Running);
        assert_eq!((marks(&mut stage, p().warn), marks(&mut stage, p().running)), (0, 1));
        stage.core.update(|st| {
            for project in &mut st.projects {
                project.holds_repos = project.id == notes;
                project.parent = (project.id == campus).then(|| notes.clone());
            }
        });
        assert_eq!(marks(&mut stage, p().running), 1, "a repo's threads count for its project");
    }

    #[test]
    fn a_thread_brought_back_is_in_sight_in_a_folded_project() {
        for snoozed in [false, true] {
            let mut stage = Stage::new();
            let project = stage.project("campus");
            let id = stage.thread(&project, "One");
            let folder = stage.core.new_folder(&project, Some(&id)).unwrap();
            stage.core.close_folder(&folder, true);
            stage.core.set_folded([project].into());
            if snoozed {
                assert!(stage.core.snooze(&id, crate::core::unix_now() + 3600));
            } else {
                assert!(stage.core.set_settled(&id, true));
            }
            stage.ctx.data_mut(|d| d.insert_temp(egui::Id::new(if snoozed { SNOOZED } else { SETTLED }), true));
            let row = place_of(&stage.rest(), "One");
            stage.step = 1.0 / 60.0;
            for _ in 0..15 {
                stage.frame(Default::default(), vec![egui::Event::PointerMoved(row)]);
            }
            let shown = stage.frame(Default::default(), vec![egui::Event::PointerMoved(row)]);
            let at = place_of(&shown, if snoozed { icon::ALARM } else { icon::ARROW_COUNTER_CLOCKWISE });
            stage.frame(Default::default(), vec![egui::Event::PointerMoved(at)]);
            for pressed in [true, false] {
                stage.frame(Default::default(), vec![egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() }]);
            }
            stage.step = 0.4;
            let list = stage.app.sidebar_list();
            let back = list.get(&id).unwrap();
            assert!(!back.settled && back.snooze.is_none());
            assert_eq!(stage.titles(), ["One"], "snoozed: {snoozed}");
        }
    }

    #[test]
    fn a_moved_thread_opens_the_folded_project_it_lands_in() {
        let mut stage = Stage::new();
        let (campus, notes) = (stage.project("campus"), stage.project("notes"));
        let id = stage.thread(&campus, "One");
        stage.core.set_folded([notes.clone()].into());
        let moved = stage.core.move_thread(&id, &notes);
        assert!(moved.is_ok());
        stage.app.move_job = Some(Arc::new(Mutex::new(Some(moved))));
        stage.app.take_move();
        assert_eq!(stage.titles(), ["One"]);
    }

    #[test]
    fn a_snoozed_thread_waits_in_its_own_list_and_returns_to_its_place() {
        let mut stage = Stage::new();
        let project = stage.project("campus");
        let ids: Vec<String> = ["One", "Two", "Three"].iter().map(|title| stage.thread(&project, title)).collect();
        stage.core.set_thread(&ids[1], |t| (t.pinned, t.unread) = (true, true));
        assert_eq!(stage.titles(), ["Two", "Three", "One"]);
        let now = crate::core::unix_now();
        assert!(stage.core.snooze(&ids[1], now + 7200) && stage.core.snooze(&ids[2], now + 3600));
        assert_eq!(stage.titles(), ["One"]);
        place_of(&stage.rest(), "Snoozed");
        let list = stage.app.sidebar_list();
        assert!(stage.app.news(&list).is_empty());
        stage.ctx.data_mut(|d| d.insert_temp(egui::Id::new(SNOOZED), true));
        assert_eq!(stage.titles(), ["One", "Three", "Two"], "the next one due is first, and each is drawn once");
        let shown = stage.rest();
        place_of(&shown, &crate::core::snooze::short_label(now, now + 3600));
        assert_eq!(stage.app.jump.rows, [ids[0].clone()]);

        stage.ctx.data_mut(|d| d.insert_temp(egui::Id::new(FILTER), "two".to_string()));
        assert_eq!(stage.titles(), ["Two"]);
        assert!(stage.app.jump.rows.is_empty());
        stage.ctx.data_mut(|d| d.remove::<String>(egui::Id::new(FILTER)));

        stage.core.wake_due(now + 7200, false);
        assert_eq!(stage.titles(), ["Two", "Three", "One"]);
    }

    #[test]
    fn a_thread_in_a_folder_is_drawn_once_and_pins_snoozes_and_settling_come_first() {
        let mut stage = Stage::new();
        let project = stage.project("campus");
        let ids: Vec<String> = ["One", "Two", "Three", "Four"].iter().map(|title| stage.thread(&project, title)).collect();
        assert_eq!(stage.titles(), ["Four", "Three", "Two", "One"]);
        let later = stage.core.new_folder(&project, None).unwrap();
        stage.core.rename_folder(&later, "Later ideas");
        place_of(&stage.rest(), "No threads");
        for id in &ids[..2] {
            stage.core.file_thread(id, Some(&later)).unwrap();
        }
        let inside = ["Two", "One", "Four", "Three"];
        assert_eq!(stage.titles(), inside);
        let walk = |stage: &mut Stage| {
            let list = stage.app.sidebar_list();
            stage.app.rows(&list, None, "", &Default::default()).of(&project).unwrap().threads().iter().map(|t| t.title.clone()).collect::<Vec<_>>()
        };
        assert_eq!(walk(&mut stage), inside);

        stage.core.set_thread(&ids[0], |t| t.pinned = true);
        assert_eq!(stage.titles(), ["One", "Two", "Four", "Three"]);
        stage.core.set_thread(&ids[0], |t| t.pinned = false);
        let now = crate::core::unix_now();
        assert!(stage.core.snooze(&ids[0], now + 3600));
        assert_eq!(stage.titles(), ["Two", "Four", "Three"]);
        assert!(stage.core.unsnooze(&ids[0]) && stage.core.set_settled(&ids[0], true));
        assert_eq!(stage.titles(), ["Two", "Four", "Three"]);
        stage.core.set_settled(&ids[0], false);
        assert_eq!(stage.titles(), inside, "each returns to its folder");

        stage.app.open_thread(project.clone(), ids[1].clone());
        stage.rest();
        stage.core.close_folder(&later, true);
        assert_eq!(stage.titles(), ["Two", "Four", "Three"], "the open thread stays in sight");
        assert_eq!((walk(&mut stage).len(), stage.app.jump.rows.len()), (3, 3));
        stage.app.open_thread(project.clone(), ids[3].clone());
        assert_eq!(stage.titles(), ["Four", "Three"]);
        stage.app.open_thread(project.clone(), ids[0].clone());
        assert_eq!(stage.titles(), inside, "opening a thread opens its folder");

        stage.core.close_folder(&later, true);
        for (filter, want) in [("later", vec!["Two", "One"]), ("two", vec!["Two"]), ("four", vec!["Four"])] {
            stage.ctx.data_mut(|d| d.insert_temp(egui::Id::new(FILTER), filter.to_string()));
            assert_eq!(stage.titles(), want, "{filter}");
            assert_eq!(stage.rest().iter().any(|(text, _)| text == "Later ideas"), filter != "four", "{filter}");
        }
        assert!(stage.core.lock().folder(&later).unwrap().closed, "filtering leaves the folder as it was");
        stage.ctx.data_mut(|d| d.remove::<String>(egui::Id::new(FILTER)));

        stage.core.remove_folder(&later);
        assert_eq!(stage.titles(), ["Four", "Three", "Two", "One"]);
    }

    #[test]
    fn a_new_folder_waits_for_its_name_and_a_click_folds_it() {
        let mut stage = Stage::new();
        let project = stage.project("campus");
        let id = stage.thread(&project, "One");
        stage.rest();
        let ctx = stage.ctx.clone();
        stage.app.start_folder(&ctx, &project, Some(&id));
        stage.frame(Default::default(), vec![]);
        stage.frame(Default::default(), vec![egui::Event::Text("Later".into())]);
        stage.frame(Default::default(), vec![egui::Event::Key { key: Key::Enter, physical_key: None, pressed: true, repeat: false, modifiers: Default::default() }]);
        let shown = stage.rest();
        let at = place_of(&shown, "Later");
        assert!(at.y < place_of(&shown, "One").y);
        for pressed in [true, false] {
            stage.frame(Default::default(), vec![egui::Event::PointerMoved(at), egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() }]);
        }
        assert!(stage.titles().is_empty());
        assert!(stage.core.lock().folders[0].closed);
    }

    #[test]
    fn cycling_threads_skips_collapsed_settled_rows() {
        let dir = crate::core::tests::TestDir::new();
        let store = crate::store::Store::open(dir.0.clone());
        let lock = store.lock().unwrap();
        let core = crate::core::Core::new(store, || {});
        let mut app = App::new(core.clone(), lock, Default::default());
        let project = core.open_project(&dir.0.to_string_lossy());
        let active = core.new_thread(&project, Provider::Claude, "default", None);
        let settled = core.new_thread(&project, Provider::Claude, "default", None);
        assert!(core.set_settled(&settled, true));
        app.project = Some(project);
        app.thread = Some(active.clone());
        let ctx = egui::Context::default();
        let _ = ctx.run_ui(Default::default(), |ui| {
            app.cycle_thread(ui, false);
            assert_eq!(app.thread.as_ref(), Some(&active));
            ui.data_mut(|d| d.insert_temp(egui::Id::new(SETTLED), true));
            app.cycle_thread(ui, false);
            assert_eq!(app.thread.as_ref(), Some(&settled));
            app.cycle_thread(ui, true);
            assert_eq!(app.thread.as_ref(), Some(&active));
        });
    }

    #[test]
    fn sidebar_shows_working_rows_status_words_pull_states_and_the_configured_shortcut() {
        assert_eq!(working_time(Duration::from_millis(59500)), ("59s".into(), Duration::from_millis(500)));
        assert_eq!(working_time(Duration::from_secs(245)), ("4m".into(), Duration::from_secs(55)));
        let dir = crate::core::tests::TestDir::new();
        let store = crate::store::Store::open(dir.0.clone());
        let lock = store.lock().unwrap();
        let core = crate::core::Core::new(store, || {});
        let mut app = App::new(core.clone(), lock, Default::default());
        app.keys = Keys::new(&[("NewThread".into(), "cmd+shift+N".into())].into());
        let project = core.open_project(&dir.0.to_string_lossy());
        let id = core.new_thread(&project, Provider::Claude, "default", None);
        core.edit(&id, |t| {
            t.harness.pull.number = 84;
            t.cwd = Some("/demo/.leo/worktrees/checkout".into());
            assert_eq!(row_pull(t, None), Some((84, false)));
            assert_eq!(row_pull(t, Some((84, None))), None);
            assert_eq!(row_pull(t, Some((84, Some(true)))), Some((84, true)));
        });
        let ctx = egui::Context::default();
        crate::theme::install(&ctx);
        let mut labels = || {
            let output = ctx.run_ui(Default::default(), |ui| app.sidebar(ui));
            output.shapes.into_iter().filter_map(|s| match s.shape {
                egui::Shape::Text(t) => Some(t.galley.text().to_string()),
                _ => None,
            }).collect::<Vec<_>>()
        };
        let shown = labels();
        for word in ["84", "New", "⇧", "⌘", "N"] {
            assert!(shown.iter().any(|s| s == word), "{word}: {shown:?}");
        }
        core.edit(&id, |t| {
            t.harness.pull.number = 0;
            assert_eq!(row_pull(t, Some((84, Some(false)))), Some((84, false)));
            t.settled_pull = 84;
            assert_eq!(row_pull(t, None), None);
            t.merged = true;
            assert_eq!(row_pull(t, None), Some((84, true)));
        });
        for status in [Status::Running, Status::Stopping] {
            core.edit(&id, |t| t.status = status);
            let shown = labels();
            assert!(shown.iter().any(|s| s.starts_with("Working")), "{shown:?}");
            assert_eq!(shown.iter().filter(|s| s.ends_with("checkout")).count(), 1, "{shown:?}");
            assert!(!shown.iter().any(|s| s == "84"));
        }
        for (status, word) in [(Status::WaitingApproval, "Needs you"), (Status::Failed, "Failed")] {
            core.edit(&id, |t| t.status = status);
            assert!(labels().iter().any(|s| s == word));
        }
        core.update(|st| st.settings.row_status = false);
        assert!(!labels().iter().any(|s| s == "Failed"));
        core.edit(&id, |t| t.status = Status::Running);
        assert!(!labels().iter().any(|s| s.starts_with("Working") || s.ends_with("checkout")));
    }

    #[test]
    fn the_sidebar_button_stays_put_while_the_sidebar_slides() {
        let dir = crate::core::tests::TestDir::new();
        let store = crate::store::Store::open(dir.0.join("data"));
        let lock = store.lock().unwrap();
        let core = crate::core::Core::new(store, || {});
        let mut app = App::new(core.clone(), lock, Default::default());
        let path = dir.0.join("api");
        std::fs::create_dir_all(&path).unwrap();
        let project = core.open_project(&path.to_string_lossy());
        let thread = core.new_thread(&project, Provider::Claude, "default", None);
        app.open_thread(project, thread);
        let ctx = egui::Context::default();
        crate::theme::install(&ctx);
        let mut time = 0.0;
        let mut frame = |app: &mut App, events: Vec<egui::Event>| {
            time += 0.04;
            let screen_rect = Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1100.0, 800.0)));
            let _ = ctx.run_ui(egui::RawInput { screen_rect, time: Some(time), events, ..Default::default() }, |ui| eframe::App::ui(app, ui, &mut eframe::Frame::_new_kittest()));
            app.hot["sidebar-toggle"]
        };
        for _ in 0..3 {
            frame(&mut app, vec![]);
        }
        let start = frame(&mut app, vec![]);
        for hidden in [true, false] {
            let pos = start.center();
            frame(&mut app, vec![egui::Event::PointerMoved(pos)]);
            for pressed in [true, false] {
                frame(&mut app, vec![egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() }]);
            }
            assert_eq!(app.sidebar_hidden, hidden);
            for _ in 0..12 {
                assert_eq!(frame(&mut app, vec![]), start);
            }
        }
    }

    #[test]
    fn projects_and_threads_are_dragged_and_right_clicked() {
        let dir = crate::core::tests::TestDir::new();
        let store = crate::store::Store::open(dir.0.join("data"));
        let lock = store.lock().unwrap();
        let core = crate::core::Core::new(store, || {});
        let mut app = App::new(core.clone(), lock, Default::default());
        let open = |name: &str| {
            let path = dir.0.join(name);
            std::fs::create_dir_all(&path).unwrap();
            core.open_project(&path.to_string_lossy())
        };
        let (api, web, docs) = (open("api"), open("web"), open("docs"));
        let first = core.new_thread(&api, Provider::Claude, "default", None);
        let second = core.new_thread(&api, Provider::Claude, "default", None);
        let ctx = egui::Context::default();
        crate::theme::install(&ctx);
        let mut time = 0.0;
        let mut frame = |app: &mut App, events: Vec<egui::Event>| {
            time += 0.4;
            let screen_rect = Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(900.0, 900.0)));
            let output = ctx.run_ui(egui::RawInput { screen_rect, time: Some(time), events, ..Default::default() }, |ui| {
                let column = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(280.0, 900.0));
                ui.scope_builder(egui::UiBuilder::new().max_rect(column), |ui| app.sidebar(ui));
            });
            output.shapes.iter().filter_map(|s| match &s.shape {
                egui::Shape::Text(t) => Some((t.galley.text().to_string(), t.pos + t.galley.size() / 2.0)),
                _ => None,
            }).collect::<Vec<_>>()
        };
        let button = |pos, button, pressed| egui::Event::PointerButton { pos, button, pressed, modifiers: Default::default() };
        let title = |id: &str| core.lock().thread(id).unwrap().title.clone();
        let find = |shown: &[(String, egui::Pos2)], text: &str| shown.iter().find(|(s, _)| s == text).unwrap_or_else(|| panic!("{text}: {shown:?}")).1;
        let order = || core.lock().projects.iter().filter(|p| p.parent.is_none()).map(|p| p.id.clone()).collect::<Vec<_>>();
        core.edit(&first, |t| t.title = "First".into());
        core.edit(&second, |t| t.title = "Second".into());
        let mut drag = |app: &mut App, from: &str, to: &str, down: f32| {
            frame(app, vec![]);
            let shown = frame(app, vec![]);
            let (a, b) = (find(&shown, from), find(&shown, to) + egui::vec2(0.0, down));
            frame(app, vec![egui::Event::PointerMoved(a)]);
            frame(app, vec![button(a, egui::PointerButton::Primary, true)]);
            frame(app, vec![egui::Event::PointerMoved(a + (b - a) / 2.0)]);
            frame(app, vec![egui::Event::PointerMoved(b)]);
            frame(app, vec![egui::Event::PointerMoved(b)]);
            frame(app, vec![button(b, egui::PointerButton::Primary, false)]);
            frame(app, vec![])
        };
        let before = order();
        let (top, bottom) = (before[0].clone(), before[2].clone());
        let name = |id: &str| core.lock().project(id).unwrap().name.clone();
        drag(&mut app, &name(&bottom), &name(&top), -13.0);
        assert_eq!(order()[0], bottom, "dropped on the top edge, the last project comes first");
        assert_eq!(core.lock().settings.sidebar_sort, SidebarSort::Created, "ordering projects leaves threads sorted as they were");

        let above = { let list = app.sidebar_list(); list.threads.iter().map(|t| t.id.clone()).collect::<Vec<_>>() };
        assert_eq!(above.len(), 2);
        let shown = drag(&mut app, "Second", "First", 24.0);
        let (a, b) = (find(&shown, "First").y, find(&shown, "Second").y);
        assert!(b > a, "Second went below First");
        drag(&mut app, "Second", "First", -10.0);
        let shown = drag(&mut app, "web", "web", 0.0);
        assert!(find(&shown, "Second").y < find(&shown, "First").y, "and back above it");
        assert_eq!((title(&first), title(&second)), ("First".into(), "Second".into()));

        drag(&mut app, "docs", "web", 0.0);
        let group = core.lock().project(&docs).unwrap().parent.clone().expect("dropped in the middle, they combine");
        assert_eq!(core.lock().project(&web).unwrap().parent.as_deref(), Some(group.as_str()));
        assert!(core.lock().project(&api).unwrap().parent.is_none());
        frame(&mut app, vec![egui::Event::Key { key: egui::Key::Enter, physical_key: None, pressed: true, repeat: false, modifiers: Default::default() }]);
        frame(&mut app, vec![]);
        let shown = frame(&mut app, vec![]);
        let at = find(&shown, &name(&group));
        for pressed in [true, false] {
            frame(&mut app, vec![egui::Event::PointerMoved(at), button(at, egui::PointerButton::Secondary, pressed)]);
        }
        let shown = frame(&mut app, vec![]);
        for item in ["New thread", "Rename", "Split up"] {
            find(&shown, item);
        }
        assert!(!shown.iter().any(|(s, _)| s == "Show in Finder"), "a combined project has no folder of its own to show");
        let at = find(&shown, "Split up");
        for pressed in [true, false] {
            frame(&mut app, vec![egui::Event::PointerMoved(at), button(at, egui::PointerButton::Primary, pressed)]);
        }
        frame(&mut app, vec![]);
        assert!(core.lock().project(&docs).unwrap().parent.is_none() && core.lock().project(&web).unwrap().parent.is_none());
        assert!(core.lock().project(&group).is_none());
    }

    #[test]
    fn the_kept_list_follows_every_state_change() {
        let dir = crate::core::tests::TestDir::new();
        let store = crate::store::Store::open(dir.0.clone());
        let lock = store.lock().unwrap();
        let mut app = App::new(crate::core::Core::new(store, || {}), lock, Default::default());
        let project = app.core.open_project(&dir.0.to_string_lossy());
        let lead = app.core.new_thread(&project, Provider::Claude, "default", None);
        let first = app.sidebar_list();
        assert!(Arc::ptr_eq(&first, &app.sidebar_list()), "unchanged state is not copied again");
        app.core.rename(&lead, "Renamed");
        assert_eq!(app.sidebar_list().get(&lead).unwrap().title, "Renamed");
        let worker = app.core.new_thread(&project, Provider::Claude, "default", Some(&lead));
        app.core.edit(&worker, |t| t.status = Status::Running);
        assert_eq!(app.sidebar_list().agents(&lead), (1, 0));
        app.core.edit(&worker, |t| t.status = Status::Idle);
        assert_eq!(app.sidebar_list().agents(&lead), (0, 0));
        app.core.rename_project(&project, "Other");
        assert_eq!(app.sidebar_list().projects[0].name, "Other");
    }

    #[test]
    fn working_modal_survives_escape() {
        let ctx = egui::Context::default();
        let id = egui::Id::new(DELETE);
        let phase = id.with("phase");
        ctx.data_mut(|d| {
            d.insert_temp(id, "thread".to_owned());
            d.insert_temp(phase, Phase::Working(Slot::default(), false));
        });
        assert!(dismiss_guarded_modal(&ctx, id));
        assert!(ctx.data(|d| d.get_temp::<String>(id)).is_some());
        assert!(matches!(ctx.data(|d| d.get_temp::<Phase>(phase)), Some(Phase::Working(..))));
        ctx.data_mut(|d| d.insert_temp(phase, Phase::Ask));
        assert!(dismiss_guarded_modal(&ctx, id));
        assert!(ctx.data(|d| d.get_temp::<String>(id)).is_none());
    }
    #[test]
    fn agent_counts_cover_nested_workers() {
        let thread = |id: &str, parent: Option<&str>, status: &str| -> Thread {
            serde_json::from_value(serde_json::json!({
                "id": id, "project": "p", "parent": parent, "title": id,
                "provider": "codex", "model": "default", "status": status
            }))
            .unwrap()
        };
        let threads = vec![
            thread("lead", None, "Idle"),
            thread("worker", Some("lead"), "Running"),
            thread("nested", Some("worker"), "WaitingApproval"),
            thread("done", Some("lead"), "Idle"),
        ];
        assert_eq!(agent_counts(&threads).get("lead"), Some(&(1, 1)));
    }


    #[test]
    fn filter_keeps_ancestors_of_case_insensitive_worker_match() {
        let thread = |id: &str, parent: Option<&str>, title: &str| -> Thread {
            serde_json::from_value(serde_json::json!({
                "id": id, "project": "p", "parent": parent, "title": title,
                "provider": "codex", "model": "default", "status": "Idle"
            }))
            .unwrap()
        };
        let threads = [
            thread("root", None, "Parent"),
            thread("worker", Some("root"), "Worker"),
            thread("nested", Some("worker"), "Build API"),
            thread("sibling", Some("root"), "Research"),
        ];
        let threads = threads.each_ref();
        assert_eq!(matching_threads(&threads, &[], "bUiLd"), HashSet::from(["root", "worker", "nested"]));
        let project = Project { id: "p".into(), name: "Acme".into(), path: "/tmp".into(), archived: false, setup: String::new(), cleanup: String::new(), scripts: vec![], checks: Default::default(), muted: false, overrides: Default::default(), parent: None, holds_repos: false, closed_with_main: false, icon: Default::default(), stack: None };
        assert_eq!(matching_threads(&threads, &[project], "acm").len(), 4);
    }



    #[test]
    fn deleting_a_chat_waits_for_its_file_count() {
        let mut stage = Stage::new();
        let id = stage.core.new_chat(Provider::Claude, "default");
        let delete = egui::Id::new(DELETE);
        let count = Job::default();
        stage.app.left_files = Some((id.clone(), count.clone()));
        stage.ctx.data_mut(|d| d.insert_temp(delete, id.clone()));
        let enter = |pressed| egui::Event::Key { key: Key::Enter, physical_key: None, pressed, repeat: false, modifiers: egui::Modifiers::NONE };
        for (result, words) in [(None, "Counting"), (Some(Err(())), "Couldn't count")] {
            *count.lock().unwrap() = result;
            assert!(stage.rest().iter().any(|(text, _)| text.contains(words)));
            stage.frame(Default::default(), vec![enter(true)]);
            assert!(matches!(stage.ctx.data(|d| d.get_temp::<Phase>(delete.with("phase"))), Some(Phase::Ask)));
            stage.frame(Default::default(), vec![enter(false)]);
        }
        *count.lock().unwrap() = Some(Ok(2));
        assert!(stage.rest().iter().any(|(text, _)| text.contains("2 files are deleted too")));
        assert!(dismiss_guarded_modal(&stage.ctx, delete));
        assert!(stage.core.lock().thread(&id).is_some());
    }

    #[test]
    fn enter_confirms_a_delete_only_after_the_dialog_is_up_and_never_forces_it() {
        let ctx = egui::Context::default();
        crate::theme::install(&ctx);
        let ran = Arc::new(Mutex::new(Vec::new()));
        let log = ran.clone();
        let run: Run = Arc::new(move |anyway| {
            log.lock().unwrap().push(anyway);
            Err("2 uncommitted changes".into())
        });
        let enter = |pressed| egui::Event::Key { key: Key::Enter, physical_key: None, pressed, repeat: false, modifiers: egui::Modifiers::NONE };
        let frame = |events: Vec<egui::Event>| {
            let _ = ctx.run_ui(egui::RawInput { events, ..Default::default() }, |ui| {
                guarded_modal(ui.ctx(), egui::Id::new("confirm"), "Delete?", "Body", "Delete", true, run.clone());
            });
        };
        frame(vec![enter(true)]);
        frame(vec![enter(true)]);
        assert!(ran.lock().unwrap().is_empty(), "the Enter that opened it, or its repeat, confirmed");
        frame(vec![enter(false)]);
        frame(vec![enter(true)]);
        for _ in 0..200 {
            if !ran.lock().unwrap().is_empty() {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        frame(vec![enter(false)]);
        frame(vec![]);
        frame(vec![enter(true)]);
        frame(vec![]);
        std::thread::sleep(Duration::from_millis(50));
        assert_eq!(*ran.lock().unwrap(), [false], "Enter must not delete unsaved work");
    }

    #[test]
    fn the_project_bar_follows_the_open_thread_and_falls_back_to_every_project() {
        let dir = crate::core::tests::TestDir::new();
        let store = crate::store::Store::open(dir.0.join("data"));
        let lock = store.lock().unwrap();
        let core = Core::new(store, || {});
        let mut app = App::new(core.clone(), lock, Default::default());
        let open = |name: &str| {
            let at = dir.0.join(name);
            std::fs::create_dir_all(at.join(".git")).unwrap();
            core.open_project(at.to_str().unwrap())
        };
        let (api, web, solo) = (open("api"), open("web"), open("solo"));
        let main = core.combine_projects(&api, &web).unwrap();
        let ask = core.new_thread(&web, Provider::Claude, "default", None);
        core.edit(&ask, |t| t.status = Status::WaitingApproval);
        let busy = core.new_thread(&solo, Provider::Claude, "default", None);
        core.edit(&busy, |t| t.status = Status::Running);
        let captain = core.new_captain("", Provider::Claude, "default", None, Default::default());
        core.edit(&captain, |t| t.status = Status::Running);

        let list = app.sidebar_list();
        let news = app.news(&list);
        assert_eq!((news[&main], news[&solo], news[""]), (News::NeedsYou, News::Working, News::Working));
        assert!(!news.contains_key(&web), "a repo reports on its project");

        let follow = |app: &mut App, project: &str, thread: Option<&String>| {
            (app.project, app.thread) = (Some(project.into()), thread.cloned());
            let list = app.sidebar_list();
            app.follow_project(&list);
            app.bar.clone()
        };
        assert_eq!(follow(&mut app, &web, None), None, "every project stays every project");
        app.show_project(Some(solo.clone()));
        assert_eq!(follow(&mut app, &web, None), Some(solo.clone()));
        assert_eq!(follow(&mut app, &web, Some(&ask)), Some(main.clone()), "the chosen project follows an opened thread");
        app.show_project(Some(solo.clone()));
        assert_eq!(follow(&mut app, &web, Some(&ask)), Some(solo.clone()), "looking at another project is not undone");
        let ctx = egui::Context::default();
        crate::theme::install(&ctx);
        for _ in 0..3 {
            let screen_rect = Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(280.0, 900.0)));
            app.hot.clear();
            let mut out = ctx.run_ui(egui::RawInput { screen_rect, ..Default::default() }, |ui| app.sidebar(ui));
            out.textures_delta.clear();
        }
        assert!(app.bar.is_some() && app.hot.contains_key("new-captain"), "captains show in every project");
        assert_eq!(follow(&mut app, "", Some(&captain)), Some(solo.clone()), "opening a captain keeps the project on show");
        follow(&mut app, &web, Some(&ask));
        app.show_project(Some(solo.clone()));
        app.new_thread();
        assert_eq!(app.project.as_deref(), Some(web.as_str()), "work started from a repo's own page stays in that repo");
        app.new_thread_on_show();
        assert_eq!(app.project.as_deref(), Some(solo.as_str()), "a new thread starts in the project on show");
        core.update(|st| st.projects.iter_mut().find(|p| p.id == solo).unwrap().archived = true);
        assert_eq!(follow(&mut app, &web, None), None, "a removed project shows every project again");
    }

    #[test]
    fn the_project_bar_reorders_on_a_drag_and_combines_only_after_a_rest() {
        let dir = crate::core::tests::TestDir::new();
        let store = crate::store::Store::open(dir.0.join("data"));
        let lock = store.lock().unwrap();
        let core = Core::new(store, || {});
        let mut app = App::new(core.clone(), lock, Default::default());
        for name in ["api", "web", "docs"] {
            let path = dir.0.join(name);
            std::fs::create_dir_all(&path).unwrap();
            core.open_project(&path.to_string_lossy());
        }
        let order = || core.lock().projects.iter().filter(|p| p.parent.is_none()).map(|p| p.name.clone()).collect::<Vec<_>>();
        let ctx = egui::Context::default();
        crate::theme::install(&ctx);
        let mut time = 0.0;
        let mut frame = |app: &mut App, events: Vec<egui::Event>| {
            time += 0.05;
            let screen_rect = Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(280.0, 900.0)));
            let output = ctx.run_ui(egui::RawInput { screen_rect, time: Some(time), events, ..Default::default() }, |ui| app.sidebar(ui));
            output.shapes.iter().filter_map(|s| match &s.shape {
                egui::Shape::LineSegment { points, stroke } if stroke.width == 3.0 => Some(points[0].y),
                _ => None,
            }).collect::<Vec<_>>()
        };
        let press = |pos, pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
        frame(&mut app, vec![]);
        frame(&mut app, vec![]);
        let first = app.hot["bar-all"].bottom() + 13.0 + BAR_CELL / 2.0;
        let cell = |n: usize| egui::pos2(app_bar_x(), first + n as f32 * (BAR_CELL + 4.0));
        let mut drag = |app: &mut App, from: usize, to: egui::Pos2, rest: usize| {
            let a = cell(from);
            frame(app, vec![egui::Event::PointerMoved(a)]);
            frame(app, vec![press(a, true)]);
            frame(app, vec![egui::Event::PointerMoved(a + (to - a) / 2.0)]);
            frame(app, vec![egui::Event::PointerMoved(to)]);
            for _ in 0..4 + rest {
                frame(app, vec![]);
            }
            let lines = frame(app, vec![]);
            frame(app, vec![press(to, false)]);
            for _ in 0..6 {
                frame(app, vec![]);
            }
            lines
        };
        let before = order();
        let moved = |from: usize, to: usize| {
            let mut names = before.clone();
            let name = names.remove(from);
            names.insert(to, name);
            names
        };
        let lines = drag(&mut app, 2, cell(0) - egui::vec2(0.0, 4.0), 0);
        assert_eq!(lines, [cell(0).y - BAR_CELL / 2.0 - 2.0], "a line shows where it will go");
        assert_eq!(order(), moved(2, 0), "near the middle of an icon still reorders");
        let lines = drag(&mut app, 0, cell(2) + egui::vec2(0.0, 4.0), 0);
        assert_eq!(lines, [cell(2).y + BAR_CELL / 2.0 + 2.0]);
        assert_eq!(order(), before, "and back to the end");
        drag(&mut app, 1, cell(1), 20);
        assert_eq!(order(), before, "dropped on itself nothing changes");
        assert!(core.lock().projects.iter().all(|p| p.parent.is_none()));
        let lines = drag(&mut app, 2, cell(0), 20);
        assert!(lines.is_empty());
        assert_eq!(core.lock().projects.iter().filter(|p| p.parent.is_some()).count(), 2, "resting on an icon combines the two");
    }

    fn app_bar_x() -> f32 {
        8.0 + BAR_CELL / 2.0
    }

    #[test]
    fn in_full_screen_the_sidebar_button_lines_up_with_the_projects() {
        let ctx = egui::Context::default();
        let mut at = 0.0;
        let mut input = egui::RawInput::default();
        input.viewports.entry(input.viewport_id).or_default().fullscreen = Some(true);
        let _ = ctx.run_ui(input, |ui| at = toggle_x(ui));
        assert_eq!(at + 12.0, app_bar_x());
    }
}
