use crate::core::Core;
use crate::git::FileChange;
use crate::state::*;
use crate::theme::*;
use crate::update::{self, Outcome};
use eframe::egui::{self, Align, Color32, CornerRadius, Frame, Key, Layout, Margin, RichText, Sense, Stroke, Ui};
use egui_phosphor::regular as icon;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

mod agents;
pub(crate) use agents::{activity as agent_activity, classify as agent_classify};
mod avatar;
mod beside;
pub(crate) use avatar::{blocks_picture, find as project_icon};
use avatar::{login_face, person};
mod captains;
mod carry;
mod changes;
mod chart;
mod checks;
mod opinion;
mod compare;
mod composer;
mod details;
mod diff;
mod drafts;
mod draw;
mod drawing;
mod environments;
mod filters;
mod git_history;
mod history;
pub(crate) use drawing::diagram_svg;
pub(crate) use history::past_matches;
mod schedules;
mod keys;
mod import;
mod issues;
mod later;
mod limits;
mod lines;
mod lists;
mod spend;
mod task;
mod media;
mod nav;
pub(crate) use later::{DATED, date as short_date, evening, when as later_when};
pub(crate) use media::{PAGE_CAP as MEDIA_PAGE_CAP, file_refs as media_file_refs, is_picture, resolve as media_resolve};
mod palette;
mod picker;
mod peek;
mod peers;
mod pictures;
mod popout;
mod preview;
mod pr_helper;
mod remote_view;
mod repos;
mod review;
mod shells;
mod ship;
mod activity;
mod animals;
mod anywhere;
mod sections;
mod selection;
mod settings;
mod setup;
#[cfg(not(test))]
pub(crate) use settings::check_signed_in;
pub(crate) use spend::used_lines;
mod side_chat;
mod sidebar;
mod overview;
mod sky;
mod spelling;
mod suggest;
pub(crate) use sky::{render as sky_render, scene as sky_scene};
mod sprites;
pub(crate) use sprites::web_art;
mod syntax;
mod thread;
pub(crate) use thread::code_fence;
pub(crate) use thread::{JOB_CARD, even_pace_left, job_fix_prompt, job_helpers, job_verdict};
mod tickets;
mod toast;
mod updates;
mod rules;
mod tools;
mod usage;
mod visit;
mod widgets;

use agents::Overview;
use keys::{Action, Bound, Keys, SHORTCUTS};
use picker::Approve;
use settings::*;
use toast::{Toast, ToastAction, Tone};
pub(crate) use widgets::tilde;
pub use widgets::*;

type Job<T> = Arc<Mutex<Option<T>>>;
type Trial<T, E> = Option<(Arc<std::sync::atomic::AtomicBool>, Job<Result<T, E>>)>;
type GitJob = (String, egui::Id, Option<String>, Job<Result<String, String>>);
type Conflicts = Arc<Mutex<Option<(egui::Id, Vec<String>)>>>;

enum UpdateState {
    Checking,
    Checked(std::io::Result<Outcome>),
}

const SCROLL_KEEPS_DRAWING: f32 = 0.04;

struct UpdateWatch {
    check: mpsc::SyncSender<bool>,
    results: mpsc::Receiver<UpdateState>,
    state: UpdateState,
}

enum Leaving {
    Quit,
    Restart(PathBuf),
}

#[derive(Default)]
struct QuitShortcut {
    last_press: Option<Instant>,
    hold_since: Option<Instant>,
}

impl QuitShortcut {
    fn press(&mut self, now: Instant, count: usize) -> bool {
        if count == 0 {
            return false;
        }
        self.hold_since = Some(now);
        let previous = self.last_press.replace(now);
        count > 1 || previous.is_some_and(|at| now - at <= Duration::from_millis(500))
    }

    fn hold_remaining(&mut self, now: Instant, held: bool) -> Option<Duration> {
        if !held {
            self.hold_since = None;
        }
        let elapsed = now - self.hold_since?;
        Some(Duration::from_millis(1_200).saturating_sub(elapsed))
    }
}

fn spawn_job<T: Send + 'static>(ctx: &egui::Context, run: impl FnOnce() -> T + Send + 'static) -> Job<T> {
    let slot = Job::default();
    let worker_slot = slot.clone();
    let ctx = ctx.clone();
    std::thread::spawn(move || {
        let result = run();
        *worker_slot.lock().unwrap_or_else(|e| e.into_inner()) = Some(result);
        ctx.request_repaint();
    });
    slot
}

pub struct App {
    core: Arc<Core>,
    _lock: std::fs::File,
    project: Option<String>,
    thread: Option<String>,
    /// ⌘N was pressed and nothing is selected yet; selecting or sending clears it.
    composing: bool,
    /// The next new thread gets its own git worktree and branch.
    worktree: bool,
    seeded_choice: Option<(String, Option<composer::Choice>)>,
    seeded_worktree: Option<(String, bool)>,
    copy_picks: HashMap<String, bool>,
    approval_picks: HashMap<String, bool>,
    own_choice: Option<composer::Choice>,
    /// ⌃O: thinking rows and expanded tool output. Per session, not a setting.
    details: bool,
    draft: String,
    /// Unsent drafts keyed by thread, or by project for a new thread.
    drafts: HashMap<Option<String>, (String, HashMap<String, String>)>,
    draft_owner: Option<String>,
    /// Large pastes shown as chips in the draft, chip text to full text; expanded on send.
    pastes: HashMap<String, String>,
    desk: drafts::Desk,
    spell: spelling::Speller,
    effort_pick: Option<(String, composer::Choice, Instant)>,
    effort_note: Option<(egui::Id, &'static str, Instant)>,
    side_draft: String,
    side_drafts: HashMap<String, (String, HashMap<String, String>)>,
    side_draft_owner: Option<String>,
    side_pastes: HashMap<String, String>,
    side_choice: Option<composer::Choice>,
    side_focused: Option<(u64, Thread)>,
    side_md: egui_commonmark::CommonMarkCache,
    side_focus_composer: bool,
    side_opened_at: Option<Instant>,
    in_side_chat: bool,
    selection_bar: Option<selection::SelectionBar>,
    selection_press: Option<egui::Pos2>,
    image_previews: HashMap<(PathBuf, u32), composer::ImagePreview>,
    sketch: Option<draw::Sketch>,
    shown_files: HashMap<(String, PathBuf), media::Card>,
    media_viewer: Option<media::Viewer>,
    provider: Provider,
    model: String,
    effort: String,
    show_agents: bool,
    overview: Overview,
    lists: lists::Lists,
    schedules_page_state: schedules::Page,
    show_settings: bool,
    settings_tab: usize,
    usage_provider: Option<Provider>,
    usage_day: Option<i64>,
    usage_window: Option<limits::UsageTab>,
    usage_requests: limits::LimitRequests,
    spend: spend::Spend,
    project_review: Option<(String, String)>,
    review_cli: HashMap<Provider, (Instant, String, bool)>,
    review_notes: Option<(String, String, Vec<diff::DiffNote>)>,
    sound_job: Option<Job<Option<String>>>,
    settings_search: String,
    show_shortcuts: bool,
    /// Command palette: (query, selected row) while open.
    palette: Option<palette::Palette>,
    /// The palette while it fades out.
    palette_leaving: Option<palette::Palette>,
    import: Option<import::Import>,
    issues: Option<issues::Issues>,
    tickets: tickets::Tickets,
    tools: tools::Tools,
    rules: rules::Rules,
    /// Project -> the issue or pull request its next thread starts from.
    picked: HashMap<String, crate::github::Picked>,
    links: HashMap<String, issues::Link>,
    cloning: Option<import::Cloning>,
    sidebar_hidden: bool,
    zoom: f32,
    default_seen: (String, String),
    row_fields: (bool, bool, bool),
    pinned_at: Option<(String, Instant)>,
    jump: sidebar::Jump,
    settle_job: Option<Job<Vec<String>>>,
    icon_job: Option<Job<Result<(), String>>>,
    folder_drag: carry::FolderDrag,
    move_ask: Option<carry::MoveAsk>,
    snoozing: later::Snoozing,
    move_job: Option<Job<Result<crate::core::moves::Moved, String>>>,
    /// Turn last viewed per thread this session; a finished turn beyond it is unread.
    seen_turn: std::collections::HashMap<String, u64>,
    toasts: Vec<Toast>,
    seen_busy: std::collections::HashSet<String>,
    seen_going: HashSet<String>,
    seen_stopping: HashSet<String>,
    seen_waiting: std::collections::HashSet<String>,
    watch_sig: Option<(u64, usize, bool, bool)>,
    last_pending: usize,
    awake: Option<std::sync::mpsc::Sender<()>>,
    reachable: Option<std::sync::mpsc::Sender<()>>,
    shown: Option<String>,
    git_project: Option<String>,
    git_thread: Option<String>,
    changes_at: Option<Instant>,
    active_at: Instant,
    agents_busy: bool,
    listed: Option<Arc<sidebar::SidebarList>>,
    left_files: Option<(String, Job<Result<usize, ()>>)>,
    changes_job: Option<(String, Job<Result<crate::git::ChangeView, String>>)>,
    git_job: Option<GitJob>,
    review: diff::Review,
    bringing: bool,
    pulling: bool,
    shipping: Option<ship::Run>,
    ship_asked: Option<(ship::Way, String)>,
    shipped: Option<ship::Shipped>,
    conflicts: Conflicts,
    second: Option<(Provider, String, String)>,
    second_picks: Option<(String, crate::options::Picks)>,
    compare: Option<compare::Compare>,
    captain_form: Option<captains::Form>,
    review_page: Option<review::ReviewPage>,
    bar: Option<String>,
    bar_follows: (Option<String>, Option<String>),
    keeping: Option<compare::Keeping>,
    uncommitted: compare::Uncommitted,
    providers: Option<ProviderChecks>,
    signed_in: [bool; Provider::ALL.len()],
    terminal_cmd: Option<String>,
    terminal_text: Option<shells::Typed>,
    recheck_on_terminal_exit: bool,
    turned_on: [bool; Provider::ALL.len()],
    extras: overview::Extras,
    update_wanted: bool,
    programs: updates::Updates,
    auth_shells: HashSet<u64>,
    sign_in: composer::SignIn,
    recheck_providers_due: bool,
    first_run: thread::FirstRun,
    focus_composer: bool,
    caret_at_end: bool,
    escape_text_edit: Option<egui::Id>,
    models_requested: bool,
    editor: changes::CodeEditor,
    preview: preview::Preview,
    side: details::Side,
    setup: setup::Setup,
    show_changes: bool,
    show_terminal: bool,
    expanded: HashSet<String>,
    tools_open: bool,
    tools_hidden: bool,
    visit: visit::Visit,
    tool_toggles: HashMap<String, bool>,
    compact_sidebar: bool,
    slots: Vec<carry::Slot>,
    md: egui_commonmark::CommonMarkCache,
    project_icons: HashMap<String, avatar::ProjectIcon>,
    /// The focused thread as of `rev`, re-cloned only when it changes.
    focused: Option<(u64, Thread)>,
    transcript_loads: HashMap<String, Job<()>>,
    child_lines: HashMap<String, thread::ChildLine>,
    /// ⇧⌘F: the open find-in-thread bar.
    find: Option<thread::Find>,
    find_next: Option<(String, String, String)>,
    prompt_step: Option<bool>,
    /// Active or recently finished workers of the focused lead that edited the same files.
    overlaps: Vec<thread::Overlap>,
    shot_image: Option<Arc<egui::ColorImage>>,
    shot_write: Option<Job<std::io::Result<()>>>,
    changes: Option<Result<crate::git::ChangeView, String>>,
    commit_msg: String,
    /// (whose changes, for the pull request form, its job)
    draft_job: Option<(egui::Id, bool, Job<changes::Drafted>)>,
    draft_error: Option<(egui::Id, String)>,
    pr_forms: HashMap<egui::Id, changes::PrForm>,
    git_note: Option<(egui::Id, Result<String, String>)>,
    drawer_shells: shells::Shells,
    shells: shells::Shells,
    pulls: activity::Pulls,
    pull_browser: pr_helper::Browser,
    git_history: git_history::GitHistory,
    repos: repos::Repos,
    quitting: bool,
    leaving: Option<Leaving>,
    quit_shortcut: QuitShortcut,
    first_frame: bool,
    /// What the last frame showed, and the thread picked since then that is still loading.
    viewed: Option<View>,
    opening: Option<Opening>,
    /// A side chat was picked and opens with the thread it belongs to.
    side_opening: bool,
    updates: Option<UpdateWatch>,
    restart: Arc<Mutex<Option<PathBuf>>>,
    shot: Option<String>,
    /// Frame the last screenshot request went out; resent if no image comes back.
    shot_sent: Option<u64>,
    /// Passes that ran the UI; a screenshot is only asked for once the window has really drawn.
    ui_passes: u32,
    driver: Option<crate::driver::Driver>,
    /// Screen rects of buttons the scripted driver can click, refreshed every frame.
    hot: std::collections::HashMap<&'static str, egui::Rect>,
    diag: Diag,
    keys: Keys,
    recording: Option<Action>,
    anywhere: anywhere::Anywhere,
    environments: environments::Panel,
    remote_ui: remote_view::RemoteUi,
    rebind_refused: Option<String>,
    rule_offers: HashMap<String, thread::RuleOffer>,
    nav: nav::Nav,
    popout: Option<popout::Popout>,
    beside: Option<beside::Beside>,
    in_beside: bool,
}

#[derive(Clone, PartialEq)]
struct View {
    project: Option<String>,
    thread: Option<String>,
    composing: bool,
    show_agents: bool,
}

struct Opening {
    to: View,
    at: Instant,
    focus: bool,
    side: bool,
}

/// How long a slow transcript may keep the last view up before the thread opens with a loading line.
const OPENING_HOLD: Duration = Duration::from_millis(300);

#[derive(Clone, Copy)]
enum ResizePanel {
    Sidebar,
    Changes,
    Terminal,
}

fn panel_size_range(minimum: f32, preferred_max: f32, space: f32, reserve: f32) -> std::ops::RangeInclusive<f32> {
    let max = preferred_max.min((space - reserve).max(minimum)).min(space);
    minimum.min(max)..=max
}

impl ResizePanel {
    fn show(self, ui: &mut Ui, open: bool, core: Arc<Core>, frame: Frame, contents: impl FnOnce(&mut Ui)) {
        let width = ui.available_width();
        let height = ui.available_height();
        let (id, panel, default, range, setting): (_, _, _, _, fn(&mut Settings) -> &mut Option<f32>) = match self {
            Self::Sidebar => ("sidebar", egui::Panel::left("sidebar"), 248.0,
                panel_size_range(200.0, (width - 560.0).clamp(248.0, 420.0), width, 360.0), |s| &mut s.sidebar_width),
            Self::Changes => ("changes", egui::Panel::right("changes"), (width * 0.34).clamp(280.0, 380.0),
                panel_size_range(200.0, 900.0, width, 360.0), |s| &mut s.changes_width),
            Self::Terminal => ("terminal", egui::Panel::bottom("terminal"), (height * 0.36).clamp(140.0, 300.0),
                panel_size_range(140.0, 620.0, height, 300.0), |s| &mut s.terminal_height),
        };
        let id = egui::Id::new(id);
        let slide = ui.ctx().animate_bool_responsive(id.with("animation"), open);
        if slide == 0.0 {
            ui.skip_ahead_auto_ids(1);
            return;
        }
        let handle = ui.read_response(id.with("__resize"));
        let reset = handle.as_ref().is_some_and(|r| r.double_clicked());
        let released = handle.as_ref().is_some_and(|r| r.drag_stopped());
        let saved = *setting(&mut core.lock().settings);
        let bar = if matches!(self, Self::Sidebar) { sidebar::BAR } else { 0.0 };
        let axis = matches!(self, Self::Terminal) as usize;
        ui.data_mut(|d| d.remove::<egui::panel::PanelState>(id));
        let panel = panel
            .resizable(true)
            .show_separator_line(false)
            .default_size(bar + if reset { default } else { saved.unwrap_or(default) })
            .size_range(range.start() + bar..=range.end() + bar)
            .frame(frame);
        let filled = |ui: &mut Ui| {
            if axis == 0 {
                ui.set_min_width(ui.available_width());
            } else {
                ui.set_min_height(ui.available_height());
            }
            contents(ui);
        };
        if slide < 1.0 {
            panel.show_collapsible(ui, &mut { open }, filled);
            return;
        }
        let response = panel.show(ui, filled);
        if reset || released {
            let size = (response.response.rect.size()[axis] - bar).clamp(*range.start(), *range.end());
            let next = (!reset).then_some(size);
            if next != saved {
                let mut settings = core.lock().settings.clone();
                *setting(&mut settings) = next;
                core.save_settings(settings);
            }
        }
    }
}

impl App {
    pub fn new(core: Arc<Core>, lock: std::fs::File, restart: Arc<Mutex<Option<PathBuf>>>) -> Self {
        let st = core.lock();
        let settings = st.settings.clone();
        let folds = st.folds.clone();
        let thread = st.threads.iter().rev().find(|t| {
            t.parent.is_none() && !t.is_side_chat() && !t.archived && !t.settled && t.snooze.is_none() && !State::is_captain_lead(t) && st.place(t).is_some_and(|(_, closed)| !closed)
        });
        let project = thread.map(|t| t.project.clone()).or_else(|| st.projects.iter().find(|p| !p.archived).map(|p| p.id.clone()));
        let thread = thread.map(|t| t.id.clone());
        let seen_turn = st.threads.iter().map(|t| (t.id.clone(), t.turn)).collect();
        drop(st);
        let mut app = App {
            keys: Keys::new(&settings.shortcuts),
            recording: None,
            anywhere: anywhere::Anywhere::new(&settings.shortcuts),
            environments: Default::default(),
            remote_ui: Default::default(),
            rebind_refused: None,
            rule_offers: HashMap::new(),
            nav: Default::default(),
            core,
            _lock: lock,
            draft_owner: thread.clone().or_else(|| project.clone()),
            bar_follows: (project.clone(), thread.clone()),
            project,
            thread,
            composing: false,
            worktree: false,
            seeded_choice: None,
            seeded_worktree: None,
            copy_picks: HashMap::new(),
            approval_picks: HashMap::new(),
            own_choice: None,
            details: false,
            draft: String::new(),
            drafts: Default::default(),
            pastes: Default::default(),
            desk: Default::default(),
            spell: Default::default(),
            effort_pick: None,
            effort_note: None,
            side_draft: String::new(),
            side_drafts: Default::default(),
            side_draft_owner: None,
            side_pastes: Default::default(),
            side_choice: None,
            side_focused: None,
            side_md: Default::default(),
            side_focus_composer: false,
            side_opened_at: None,
            in_side_chat: false,
            selection_bar: None,
            selection_press: None,
            image_previews: Default::default(),
            sketch: None,
            shown_files: Default::default(),
            media_viewer: None,
            provider: settings.provider(),
            model: settings.model.clone(),
            effort: settings.effort.clone(),
            default_seen: (settings.model.clone(), settings.effort.clone()),
            show_agents: false,
            overview: Default::default(),
            lists: Default::default(),
            schedules_page_state: Default::default(),
            show_settings: false,
            settings_tab: 0,
            usage_provider: None,
            usage_day: None,
            usage_window: None,
            usage_requests: Default::default(),
            spend: Default::default(),
            project_review: None,
            review_cli: Default::default(),
            review_notes: None,
            sound_job: None,
            settings_search: String::new(),
            show_shortcuts: false,
            palette: None,
            palette_leaving: None,
            import: None,
            issues: None,
            tickets: Default::default(),
            tools: Default::default(),
            rules: Default::default(),
            picked: HashMap::new(),
            links: HashMap::new(),
            cloning: None,
            sidebar_hidden: false,
            settle_job: None,
            icon_job: None,
            folder_drag: Default::default(),
            move_ask: None,
            snoozing: Default::default(),
            move_job: None,
            seen_turn,
            zoom: 1.0,
            row_fields: (true, true, false),
            compact_sidebar: settings.compact_sidebar,
            slots: vec![],
            pinned_at: None,
            jump: Default::default(),
            toasts: Vec::new(),
            seen_busy: Default::default(),
            seen_going: Default::default(),
            seen_stopping: HashSet::new(),
            seen_waiting: Default::default(),
            watch_sig: None,
            last_pending: 0,
            awake: None,
            reachable: None,
            shown: None,
            git_project: None,
            git_thread: None,
            changes_at: None,
            active_at: Instant::now(),
            agents_busy: false,
            listed: None,
            left_files: None,
            changes_job: None,
            git_job: None,
            review: Default::default(),
            bringing: false,
            pulling: false,
            shipping: None,
            ship_asked: None,
            shipped: None,
            conflicts: Default::default(),
            second: None,
            second_picks: None,
            compare: None,
            captain_form: None,
            bar: None,
            review_page: None,
            keeping: None,
            uncommitted: Default::default(),
            providers: Default::default(),
            signed_in: [false; Provider::ALL.len()],
            terminal_cmd: None,
            terminal_text: None,
            recheck_on_terminal_exit: false,
            turned_on: [false; Provider::ALL.len()],
            extras: Default::default(),
            update_wanted: false,
            programs: Default::default(),
            auth_shells: Default::default(),
            sign_in: Default::default(),
            recheck_providers_due: false,
            first_run: Default::default(),
            focus_composer: true,
            caret_at_end: false,
            escape_text_edit: None,
            models_requested: false,
            editor: Default::default(),
            preview: Default::default(),
            side: Default::default(),
            setup: Default::default(),
            show_changes: false,
            show_terminal: false,
            expanded: HashSet::new(),
            tools_open: settings.tools_open,
            tools_hidden: settings.tools_hidden,
            visit: Default::default(),
            tool_toggles: folds,
            md: Default::default(),
            project_icons: HashMap::new(),
            focused: None,
            transcript_loads: HashMap::new(),
            child_lines: HashMap::new(),
            find: None,
            find_next: None,
            prompt_step: None,
            overlaps: Vec::new(),
            shot_image: None,
            shot_write: None,
            changes: None,
            commit_msg: String::new(),
            draft_job: None,
            draft_error: None,
            pr_forms: HashMap::new(),
            git_note: None,
            drawer_shells: Default::default(),
            shells: Default::default(),
            pulls: Default::default(),
            pull_browser: Default::default(),
            git_history: Default::default(),
            repos: Default::default(),
            quitting: false,
            leaving: None,
            quit_shortcut: QuitShortcut::default(),
            first_frame: true,
            viewed: None,
            opening: None,
            side_opening: false,
            updates: None,
            restart,
            shot: std::env::var("LEO_SHOT").ok(),
            shot_sent: None,
            ui_passes: 0,
            driver: crate::driver::Driver::from_env(),
            hot: Default::default(),
            diag: Default::default(),
            popout: None,
            beside: None,
            in_beside: false,
        };
        match app.editor.restore_recovery(&app.core.store) {
            Ok(files) if !files.is_empty() => app.toast_as(Tone::Good, format!("Recovered editor drafts for {}", files.join(", "))),
            Ok(_) => {}
            Err(error) => app.toast_as(Tone::Bad, error),
        }
        app.restore_drafts();
        app
    }

    fn project_path(&self) -> Option<String> {
        let id = self.project.as_ref()?;
        self.core.lock().project(id).map(|p| p.path.clone())
    }

    fn select_project(&mut self, id: String) {
        self.clear_remote();
        self.editor.expanded = false;
        self.shells.wants_focus = false;
        if self.project.as_deref() != Some(&id) {
            self.drawer_shells.discard_shown();
        }
        self.show_agents = false;
        self.show_settings = false;
        (self.compare, self.captain_form, self.review_page) = (None, None, None);
        self.unseed();
        self.opening = None;
        self.project = Some(id);
        self.thread = None;
        self.composing = false;
        self.focus_composer = true;
    }

    fn open_thread(&mut self, project: String, thread: String) {
        self.find_next = None;
        self.clear_remote();
        self.editor.expanded = false;
        self.shells.wants_focus = false;
        self.show_agents = false;
        self.show_settings = false;
        self.opening = None;
        self.project = Some(project);
        self.clear_unread(&thread);
        let source = self.core.lock().thread(&thread).and_then(|t| t.side_of.clone());
        self.composing = false;
        self.focus_composer = source.is_none();
        self.side_opening = false;
        if let Some(source) = source {
            self.clear_unread(&source);
            self.side_opening = self.transcript_unloaded(&source);
            self.thread = Some(source);
            if !self.side_opening {
                self.show_side_chat();
            }
        } else {
            self.thread = Some(thread);
        }
    }

    pub(super) fn show_side_chat(&mut self) {
        self.editor.tab = changes::RightTab::SideChat;
        self.set_panel(true);
        self.side_focus_composer = true;
    }

    fn view(&self) -> View {
        View { project: self.project.clone(), thread: self.thread.clone(), composing: self.composing, show_agents: self.show_agents }
    }

    fn show_view(&mut self, view: View) {
        (self.project, self.thread, self.composing, self.show_agents) = (view.project, view.thread, view.composing, view.show_agents);
    }

    /// Keeps the last view on screen while the picked thread's transcript is read, so the switch is one clean cut.
    fn hold_view(&mut self, ctx: &egui::Context) {
        let picked = self.view();
        if let Some(viewed) = self.viewed.clone().filter(|viewed| *viewed != picked) {
            self.opening = None;
            let gone = viewed.thread.as_ref().is_some_and(|id| self.core.lock().thread(id).is_none());
            if !gone && picked.thread.as_ref().is_some_and(|id| self.transcript_unloaded(id)) {
                self.show_view(viewed);
                let (focus, side) = (std::mem::take(&mut self.focus_composer), std::mem::take(&mut self.side_opening));
                self.opening = Some(Opening { to: picked, at: Instant::now(), focus, side });
            }
        }
        let exists = |opening: &Opening| opening.to.thread.as_ref().is_some_and(|id| self.core.lock().thread(id).is_some());
        if let Some(opening) = self.opening.take().filter(exists) {
            let id = opening.to.thread.clone().unwrap_or_default();
            self.load_transcript(ctx, &id);
            let left = OPENING_HOLD.saturating_sub(opening.at.elapsed());
            if self.transcript_unloaded(&id) && !left.is_zero() {
                ctx.request_repaint_after(left);
                self.opening = Some(opening);
            } else {
                self.show_view(opening.to);
                self.focus_composer |= opening.focus;
                self.side_opening = opening.side;
            }
        }
        if self.opening.is_none() && std::mem::take(&mut self.side_opening) {
            self.show_side_chat();
        }
        self.viewed = Some(self.view());
    }

    /// The thread the person picked last, on screen or about to be.
    fn picked_thread(&self) -> Option<&str> {
        match &self.opening {
            Some(opening) => opening.to.thread.as_deref(),
            None => self.thread.as_deref().filter(|_| !self.show_agents),
        }
    }

    fn reveal_thread(&mut self, id: String) {
        let project = self.core.lock().thread(&id).map(|thread| thread.project.clone());
        if let Some(project) = project {
            self.open_thread(project, id);
            self.show_shortcuts = false;
            self.close_palette();
        }
    }

    fn open_clicked_notification(&mut self, ctx: &egui::Context) {
        let Some(id) = ctx.data_mut(|d| d.remove_temp::<String>(clicked_notification())) else { return };
        ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
        ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
        if let Some(rest) = id.strip_prefix("env:")
            && let Some((mac_id, thread_id)) = rest.split_once(':')
        {
            let exists = self.core.remote.get().is_some_and(|r| r.has_linked_mac(mac_id));
            if exists && !thread_id.is_empty() {
                self.open_remote_thread(mac_id.to_string(), thread_id.to_string());
                self.show_shortcuts = false;
                self.close_palette();
            }
            return;
        }
        self.reveal_thread(id);
    }

    fn side_chat_on_screen(&self) -> Option<String> {
        let source = self.thread.as_deref().filter(|_| self.panel_showing() && self.editor.tab == changes::RightTab::SideChat)?;
        self.core.lock().side_chat(source).map(|t| t.id.clone())
    }

    fn showing(&self, id: &str) -> bool {
        self.popped(id) || self.thread_view_visible() && (self.thread.as_deref() == Some(id) || self.side_chat_on_screen().as_deref() == Some(id) || self.beside_on_screen() == Some(id))
    }

    fn clear_unread(&self, thread: &str) {
        self.core.mark_seen(thread);
    }

    fn new_thread_on_show(&mut self) {
        if self.bar.as_deref() == Some("") {
            return self.ask_without_project();
        }
        {
            let st = self.core.lock();
            let main = self.project.as_deref().map(|id| st.main_project(id));
            if self.bar.is_some() && self.bar.as_deref() != main && self.bar.as_deref() != self.project.as_deref() {
                self.project.clone_from(&self.bar);
                self.drawer_shells.discard_shown();
            }
        }
        self.new_thread();
    }

    fn new_thread(&mut self) {
        self.clear_remote();
        self.editor.expanded = false;
        self.shells.wants_focus = false;
        let none = self.no_project();
        let st = self.core.lock();
        if self.project.as_ref().is_some_and(|id| st.project(id).is_none_or(|p| p.archived)) {
            self.project = st.projects.iter().find(|p| !p.archived).map(|p| p.id.clone()).or_else(|| none.then(String::new));
            self.drawer_shells.discard_shown();
        }
        drop(st);
        self.copy_picks.remove(self.project.as_deref().unwrap_or_default());
        self.approval_picks.remove(self.project.as_deref().unwrap_or_default());
        self.unseed();
        self.show_agents = false;
        self.show_settings = false;
        self.opening = None;
        self.thread = None;
        self.composing = true;
        self.focus_composer = true;
    }

    fn ask_without_project(&mut self) {
        self.new_thread();
        if self.project.as_deref() != Some("") {
            self.project = Some(String::new());
            self.drawer_shells.discard_shown();
        }
    }

    fn no_project(&self) -> bool {
        self.project.as_deref() == Some("") && self.thread.as_deref().is_none_or(|id| self.core.lock().thread(id).is_some_and(|t| t.captain.is_none()))
    }

    fn start_in(&mut self, id: String) {
        self.sync_draft();
        let from = self.project.clone().unwrap_or_default();
        if from == id || self.thread.is_some() {
            return;
        }
        let images = composer::take_images(Some(&from));
        let (text, pastes) = (std::mem::take(&mut self.draft), std::mem::take(&mut self.pastes));
        self.desk.forget(&from);
        if id.is_empty() {
            self.ask_without_project();
        } else {
            self.select_project(id.clone());
            self.composing = true;
        }
        self.sync_draft();
        images.into_iter().for_each(|path| composer::add_image(&id, path));
        if self.draft.trim().is_empty() {
            (self.draft, self.pastes) = (text, pastes);
        } else if !text.trim().is_empty() {
            self.draft = format!("{}\n\n{}", self.draft.trim_end(), composer::expand_pastes(&text, &pastes));
        }
        self.caret_at_end = true;
    }

    fn draft_key(&self) -> Option<&str> {
        self.thread.as_deref().or(self.project.as_deref())
    }

    /// Drafts follow their thread or project.
    fn sync_draft(&mut self) {
        if self.thread.is_none() && !self.composing && self.project.as_deref() == Some("") {
            self.project = self.core.lock().projects.iter().find(|p| !p.archived).map(|p| p.id.clone());
        }
        self.seed_defaults();
        if self.draft_key() == self.draft_owner.as_deref() {
            self.sync_side_draft();
            return;
        }
        let owner = self.draft_key().map(str::to_owned);
        let text = std::mem::take(&mut self.draft);
        let pastes = std::mem::take(&mut self.pastes);
        if !text.is_empty() {
            self.drafts.insert(self.draft_owner.take(), (text, pastes));
        }
        (self.draft, self.pastes) = self.drafts.remove(&owner).unwrap_or_default();
        self.draft_owner = owner;
        self.image_previews.clear();
        self.shown_files.clear();
        self.sync_side_draft();
    }

    fn follow_default(&mut self) {
        let (provider, default) = {
            let st = self.core.lock();
            (st.settings.provider(), (st.settings.model.clone(), st.settings.effort.clone()))
        };
        if default != self.default_seen {
            (self.own_choice, self.seeded_choice) = (None, None);
            (self.provider, self.model, self.effort) = (provider, default.0.clone(), default.1.clone());
            self.default_seen = default;
        }
    }

    fn seed_defaults(&mut self) {
        if self.thread.is_some() {
            return;
        }
        let project = self.project.clone().unwrap_or_default();
        let (choice, worktree) = {
            let st = self.core.lock();
            let worktree = self.copy_picks.get(&project).copied().unwrap_or_else(|| self.picked().map_or_else(|| st.starts_in_copy(&project), |p| !p.here));
            ((project.clone(), st.model_override(&project).cloned()), (project.clone(), worktree))
        };
        if self.seeded_choice.as_ref() != Some(&choice) {
            self.unseed_choice();
            if let Some(over) = choice.1.clone() {
                self.own_choice = Some((self.provider, std::mem::take(&mut self.model), std::mem::take(&mut self.effort)));
                (self.provider, self.model, self.effort) = over;
            }
            self.seeded_choice = Some(choice);
        }
        if self.seeded_worktree.as_ref() != Some(&worktree) {
            self.worktree = worktree.1;
            self.seeded_worktree = Some(worktree);
        }
    }

    fn pick_copy(&mut self, worktree: bool) {
        self.worktree = worktree;
        self.copy_picks.insert(self.project.clone().unwrap_or_default(), worktree);
    }

    fn unseed(&mut self) {
        self.unseed_choice();
        self.seeded_worktree = None;
    }

    fn unseed_choice(&mut self) {
        if let Some(choice) = self.own_choice.take() {
            (self.provider, self.model, self.effort) = choice;
        }
        self.seeded_choice = None;
    }

    fn clear_draft(&mut self) {
        self.preview.stop_pointing();
        self.draft.clear();
        self.pastes.clear();
        if let Some(owner) = &self.draft_owner {
            self.desk.forget(owner);
        }
    }

    fn can_copy(&self) -> bool {
        let st = self.core.lock();
        self.project.as_deref() != Some("") && self.project.as_ref().and_then(|id| st.project(id)).is_none_or(|p| !p.holds_repos)
    }

    fn page_open(&self) -> bool {
        self.show_agents || self.compare.is_some() || self.captain_form.is_some() || self.review_page.is_some()
    }

    fn provider_enabled(&mut self) -> bool {
        let enabled = {
            let st = self.core.lock();
            let provider = self.thread.as_deref().and_then(|id| st.thread(id)).map_or(self.provider, |t| t.provider);
            let second = self.thread.is_none().then_some(self.second.as_ref()).flatten();
            st.settings.prefs(provider).enabled && second.is_none_or(|(p, _, _)| st.settings.prefs(*p).enabled)
        };
        if !enabled {
            self.toast_as(Tone::Warn, "Enable the provider in Settings before sending.");
        }
        enabled
    }

    fn send(&mut self) {
        self.send_at(None);
    }

    fn send_at(&mut self, when: Option<(i64, Option<Provider>)>) {
        if self.remote_open() {
            return;
        }
        self.sync_draft();
        if let Some((at, _)) = when
            && let Some(why) = self.later_blocked().or_else(|| (at <= crate::core::unix_now()).then_some("That time has passed. Pick another."))
        {
            self.toast_as(Tone::Warn, why);
            return;
        }
        if composer::PASTING.load(std::sync::atomic::Ordering::SeqCst) > 0 {
            return;
        }
        if self.draft_held() {
            return;
        }
        self.settle_effort();
        if self.send_link(false) {
            return;
        }
        composer::command_first(&mut self.draft, &self.pastes);
        let text = composer::expand_pastes(self.draft.trim(), &self.pastes);
        if text.is_empty() && !composer::has_images(self.draft_key()) {
            return;
        }
        let Some(project) = self.project.clone() else { return };
        if self.thread.as_deref().is_some_and(|id| self.transcript_unloaded(id)) {
            return;
        }
        // leo's own commands run here and never reach the agent.
        let command = text.strip_prefix('/').map(|t| t.split_once(char::is_whitespace).unwrap_or((t, "")));
        if let Some((name, arg)) = command.filter(|(name, _)| crate::skills::LEO_COMMANDS.iter().any(|(n, _)| n == name)) {
            if self.thread.as_deref().is_some_and(|id| self.core.lock().thread(id).is_some_and(|t| t.worktree_pending)) {
                self.toast_as(Tone::Warn, "The worktree must be ready before running this command.");
                return;
            }
            if name.starts_with("leo:pr-") {
                if !self.pull_command(name, arg.trim()) {
                    return;
                }
            } else {
                let Some(id) = self.thread.clone() else {
                    self.toast_as(Tone::Warn, format!("Start a thread first, then use /{name}"));
                    return;
                };
                if matches!(name, "leo:review" | "leo:btw") && !self.provider_enabled() {
                    return;
                }
                self.leo_command(&id, name, arg.trim());
            }
            self.clear_draft();
            return;
        }
        if !self.provider_enabled() {
            return;
        }
        let copies = self.can_copy();
        if !copies {
            self.second = None;
        }
        if self.second.is_some() && self.thread.is_none() && self.project_path().is_none_or(|path| self.uncommitted.blocked(&path)) {
            self.toast_as(Tone::Warn, "Try two isn't ready in this folder. See the note under the models, or turn it off.");
            return;
        }
        let images = composer::take_images(self.draft_key());
        if let Some(second) = self.second.clone().filter(|_| self.thread.is_none()) {
            self.send_both(&project, second, &text, images);
            return;
        }
        let picked = self.project.as_ref().filter(|_| self.thread.is_none()).and_then(|p| self.picked.remove(p));
        if self.thread.is_none() {
            self.copy_picks.remove(&project);
        }
        let raw_text = text.clone();
        let text = picked.as_ref().map_or_else(|| text.clone(), |p| format!("{}\n\n{text}", p.block));
        let id = match &self.thread {
            Some(t) => t.clone(),
            None => {
                let t = if project.is_empty() { self.core.new_chat(self.provider, &self.model) } else { self.core.new_thread(&project, self.provider, &self.model, None) };
                let effort = self.effort.clone();
                self.core.use_last_options(&t);
                self.core.edit(&t, |x| {
                    x.effort = Some(effort).filter(|e| !e.is_empty());
                    x.worktree_pending = self.worktree && copies;
                    if let Some(picked) = picked {
                        x.title = picked.title;
                        x.harness.from = (x.worktree_pending || picked.here || picked.from.pull.is_none()).then_some(picked.from);
                    }
                });
                if let Some(free) = self.approval_picks.remove(&project) {
                    self.core.set_approvals(&t, Some(free));
                }
                self.thread = Some(t.clone());
                t
            }
        };
        if let Some((at, reset_of)) = when {
            let paths = images.iter().map(|p| p.to_string_lossy().into_owned()).collect();
            if let Err(why) = self.core.send_later(&id, &text, paths, at, reset_of) {
                images.into_iter().for_each(|path| composer::add_image(&id, path));
                self.toast_as(Tone::Warn, why);
                return;
            }
        } else {
            self.core.send_with(&id, &text, images);
            self.record_rule_offer(&id, &raw_text);
        }
        self.clear_draft();
        self.focus_composer = true;
    }

    fn record_rule_offer(&mut self, thread: &str, text: &str) {
        self.rule_offers.remove(thread);
        if crate::github::has_data(text) || crate::github::is_fix(text) {
            return;
        }
        if self.core.rule_eligible(thread).is_none() {
            return;
        }
        if let Some(draft) = crate::memory::detect_correction(text) {
            let state = if crate::memory::looks_secret(&draft.rule) {
                thread::RuleState::Secret
            } else {
                thread::RuleState::Offer
            };
            self.rule_offers.insert(
                thread.to_string(),
                thread::RuleOffer {
                    state,
                    editing: false,
                    namespace: draft.namespace,
                    key: draft.key,
                    rule: draft.rule,
                },
            );
        }
    }

    fn leo_command(&mut self, id: &str, name: &str, arg: &str) {
        if self.remote_open() {
            return;
        }
        match name {
            "leo:goal" => self.core.set_goal(id, arg),
            "leo:until" => self.core.set_until(id, arg),
            "leo:review" => self.core.review(id, arg),
            "leo:btw" => {
                if let Some(side) = self.core.side_question(id, arg) {
                    self.thread = Some(side);
                }
            }
            _ => {}
        }
    }

    /// Deliver the draft into the running turn now; the draft stays if that fails.
    fn steer(&mut self) {
        if self.remote_open() {
            return;
        }
        self.sync_draft();
        if self.draft_held() || self.send_link(true) {
            return;
        }
        if composer::has_images(self.draft_key()) || composer::PASTING.load(std::sync::atomic::Ordering::SeqCst) > 0 || composer::is_leo_command(&self.draft) {
            self.send();
            return;
        }
        let text = composer::expand_pastes(self.draft.trim(), &self.pastes);
        let Some(id) = self.thread.clone().filter(|_| !text.is_empty()) else { return };
        if self.transcript_unloaded(&id) {
            return;
        }
        if !self.provider_enabled() {
            return;
        }
        self.core.unsnooze(&id);
        match self.core.steer(&id, &text) {
            Ok(()) => {
                self.record_rule_offer(&id, &text);
                self.clear_draft();
                self.focus_composer = true;
            }
            Err(e) => self.toast_as(Tone::Bad, e),
        }
    }

    fn shortcuts(&mut self, ui: &Ui) -> bool {
        use egui::{KeyboardShortcut as K, Modifiers as M};
        let ctx = ui.ctx();
        self.jump_keys(ctx);
        if let Some(action) = self.recording.filter(|_| self.records_shortcuts()) {
            self.record_shortcut(ctx, action);
            return false;
        }
        if self.record_anywhere(ctx) {
            return false;
        }
        self.recording = None;
        if ctx.memory(|m| m.top_modal_layer().is_some()) {
            return false;
        }
        if self.keys.consume(ctx, Action::Shortcuts) {
            self.show_shortcuts = !self.show_shortcuts;
            return false;
        }
        for (action, page) in [(Action::Agents, Overview::Agents), (Action::Pulls, Overview::Pulls), (Action::Issues, Overview::Issues)] {
            if self.keys.consume(ctx, action) {
                self.show_shortcuts = false;
                self.close_palette();
                self.toggle_overview(page);
                return false;
            }
        }
        for (action, mode) in [
            (Action::Palette, palette::Mode::Commands),
            (Action::Threads, palette::Mode::Threads),
            (Action::Files, palette::Mode::Files),
            (Action::Symbols, palette::Mode::Symbols),
        ] {
            if self.keys.consume(ctx, action) {
                if self.remote_open() && matches!(mode, palette::Mode::Files | palette::Mode::Symbols) {
                    return false;
                }
                self.show_shortcuts = false;
                if self.palette.as_ref().is_none_or(|p| p.mode != mode) {
                    self.palette = Some(palette::Palette::new(mode));
                } else {
                    self.close_palette();
                }
                return false;
            }
        }
        if self.show_shortcuts || self.palette.is_some() {
            if ctx.input_mut(|i| {
                let escape = i.consume_key(M::NONE, Key::Escape);
                if escape {
                    i.raw.events.retain(
                        |event| !matches!(event, egui::Event::Key { key: Key::Escape, pressed: true, modifiers, .. } if !modifiers.any()),
                    );
                }
                escape
            }) {
                self.show_shortcuts = false;
                self.close_palette();
            }
            return false;
        }
        if self.remote_approval_shortcut(ui) || self.beside_shortcut(ui) || self.approval_shortcut(ui) {
            return false;
        }
        if self.keys.consume(ctx, Action::Sidebar) {
            self.sidebar_hidden = !self.sidebar_hidden;
        }
        if !self.show_settings && !self.page_open() && matches!(self.remote_ui.selected, Some(remote_view::RemoteTarget::Thread { .. })) && self.keys.consume(ctx, Action::Find) {
            self.remote_ui.find.get_or_insert_with(Default::default).focused = false;
        }
        if !self.show_settings && !self.page_open() && self.thread.is_some() && self.keys.consume(ctx, Action::Find) {
            self.find.get_or_insert_with(Default::default).focused = false;
        }
        if !self.show_settings && self.keys.consume(ctx, Action::Filter) {
            if !self.remote_open() && self.show_changes && !self.page_open() && self.editor.tab == changes::RightTab::Code && self.editor.open_path.is_some() {
                self.editor.open_find();
            } else {
                self.sidebar_hidden = false;
                ctx.memory_mut(|m| m.request_focus(egui::Id::new(sidebar::FILTER_EDIT)));
            }
        }
        if !self.show_settings && !self.page_open() {
            if self.remote_open() {
                let _ = self.keys.consume(ctx, Action::SendQueued);
            } else {
                let next = self.thread.as_ref().and_then(|id| {
                    let st = self.core.lock();
                    st.thread(id).and_then(|t| t.queue.first().map(|text| (id.clone(), text.clone())))
                });
                if let Some((id, text)) = next
                    && self.keys.consume(ctx, Action::SendQueued)
                    && let Err(Some(why)) = self.core.send_queued_now(&id, 0, &text)
                {
                    self.toast_as(Tone::Warn, why);
                }
            }
            for (action, back) in [(Action::PrevPrompt, true), (Action::NextPrompt, false)] {
                if self.keys.consume(ctx, action) {
                    if self.remote_open() {
                        self.remote_ui.prompt_step = Some(back);
                    } else {
                        self.prompt_step = Some(back);
                    }
                }
            }
        }
        if ctx.input_mut(|i| i.consume_key(M::CTRL | M::SHIFT, Key::Tab)) {
            if !self.remote_open() {
                self.cycle_thread(ui, true);
            }
        } else if ctx.input_mut(|i| i.consume_key(M::CTRL, Key::Tab)) && !self.remote_open() {
            self.cycle_thread(ui, false);
        }
        let terminal_focused = self.terminal_focused();
        if self.keys.consume(ctx, Action::Settings) {
            self.toggle_settings();
        }
        // Outside the input lock: reading the frame number takes the context lock again.
        let escape_taken = egui::Popup::is_any_open(ctx)
            || self.cancel_diff_draft(ctx)
            || self.cancel_lineage_popover(ctx)
            || composer::menu_open(ctx)
            || (!self.show_settings && !self.sidebar_hidden && self.sidebar_wants_escape(ctx))
            || (!self.page_open() && (self.find.is_some() || self.remote_ui.find.is_some()))
            || self.compare.as_ref().is_some_and(compare::Compare::dialog_open)
            || self.escape_text_edit.is_some();
        if !escape_taken && self.selection_bar.is_some() && ctx.input_mut(|i| i.consume_key(M::NONE, Key::Escape)) {
            self.dismiss_selection_bar(ctx);
            return false;
        }
        let [n, o, d, j, tick] = [Action::NewThread, Action::OpenProject, Action::Changes, Action::Waiting, Action::Terminal]
            .map(|action| self.keys.consume(ctx, action));
        // Another Mac's composer reads its own ⌘↵.
        let remote_open = self.remote_open();
        let commenting = pr_helper::typing_comment(ctx);
        let (enter, esc) = ctx.input_mut(|i| {
            (
                !remote_open && !commenting && i.consume_shortcut(&K::new(M::COMMAND, Key::Enter)),
                !escape_taken && (self.show_settings || !terminal_focused)
                    && i.events.iter().any(first_escape) && i.consume_key(M::NONE, Key::Escape),
            )
        });
        if n {
            self.new_thread_on_show();
        }
        if o {
            self.open_project();
        }
        if d {
            self.toggle_changes();
        }
        if j {
            self.jump_waiting();
        }
        if tick {
            self.toggle_terminal();
        }
        // The terminal gets its own ⌃O.
        if !terminal_focused && self.keys.consume(ctx, Action::Details) {
            self.toggle_details();
        }
        if enter && !self.remote_open() && !self.page_open() && !self.show_settings && !terminal_focused
            && ctx.memory(|m| m.focused()).is_none_or(|id| self.draft_key().is_some_and(|key| id == composer::draft_id().with(key)))
        {
            let (busy, queues) = {
                let st = self.core.lock();
                let busy = self.thread.as_ref().is_some_and(|id| st.thread(id).is_some_and(|t| t.busy()));
                (busy, st.settings.send_on_enter && st.settings.steer_mid_turn)
            };
            if busy && !queues {
                self.steer();
            } else {
                self.send();
            }
        }
        if esc && self.show_settings {
            self.show_settings = false;
            return false;
        }
        if esc && self.listing() && self.lists.opened.take().is_some() {
            return false;
        }
        if esc && self.page_open() {
            if !std::mem::take(&mut self.show_agents) {
                (self.compare, self.captain_form, self.review_page) = (None, None, None);
            }
            return false;
        }
        if esc && self.show_changes && ctx.viewport_rect().width() < 900.0 {
            self.show_changes = false;
            return false;
        }
        esc && !self.remote_open()
    }

    fn check_quit_shortcut(&mut self, ctx: &egui::Context) {
        let (focused, presses, held) = ctx.input(|i| {
            let command = if cfg!(target_os = "macos") { egui::Modifiers::MAC_CMD } else { egui::Modifiers::COMMAND };
            let presses = i.events.iter().filter(|event| {
                matches!(event, egui::Event::Key { key: Key::Q, pressed: true, repeat: false, modifiers, .. } if modifiers.matches_exact(command))
            }).count();
            (i.focused, presses, i.key_down(Key::Q) && i.modifiers.matches_exact(command))
        });
        if !focused {
            self.quit_shortcut = QuitShortcut::default();
            return;
        }
        let now = Instant::now();
        let double_press = self.quit_shortcut.press(now, presses);
        let remaining = self.quit_shortcut.hold_remaining(now, held);
        if double_press || remaining == Some(Duration::ZERO) {
            self.quit_shortcut = QuitShortcut::default();
            if self.leaving.is_some() {
                self.leave(ctx, Leaving::Quit);
            } else {
                self.ask_to_leave(ctx, Leaving::Quit);
            }
        } else {
            if presses > 0 {
                self.toast_quit_shortcut();
            }
            if let Some(delay) = remaining {
                ctx.request_repaint_after(delay);
            }
        }
    }

    fn cycle_thread(&mut self, ui: &Ui, previous: bool) {
        if self.show_settings {
            return;
        }
        if let Some(opening) = self.opening.take() {
            self.show_view(opening.to);
        }
        let Some(project) = self.project.clone() else { return };
        let list = self.sidebar_list();
        let query = ui.data(|d| d.get_temp::<String>(egui::Id::new(sidebar::FILTER))).unwrap_or_default();
        let sections = self.rows(&list, None, &query, &Default::default());
        let none = self.no_project();
        let mut threads = match sections.of(&project).filter(|_| none || !project.is_empty()) {
            Some(section) => section.threads(),
            None if none => vec![],
            None => list.captains().into_iter().filter(|t| t.project == project).collect(),
        };
        if query.is_empty() && ui.data(|d| d.get_temp::<bool>(egui::Id::new(sidebar::SETTLED))).unwrap_or(false) {
            threads.extend(list.settled().filter(|t| t.project == project));
        }
        threads.retain(|t| t.snooze.is_none());
        let len = threads.len();
        if len == 0 {
            return;
        }
        let current = threads.iter().position(|t| Some(&t.id) == self.thread.as_ref());
        let next = if previous { current.map_or(len - 1, |i| (i + len - 1) % len) } else { current.map_or(0, |i| (i + 1) % len) };
        if threads[next].settled && query.is_empty() {
            ui.data_mut(|d| d.insert_temp(egui::Id::new(sidebar::SETTLED).with("reveal"), threads[next].id.clone()));
        }
        self.thread = Some(threads[next].id.clone());
        self.show_agents = false;
    }

    fn record_shortcut(&mut self, ctx: &egui::Context, action: Action) {
        match take_press(ctx) {
            Some((Key::Escape, _, modifiers)) if !modifiers.any() => {
                self.recording = None;
                self.rebind_refused = None;
            }
            Some((key, _, modifiers)) => self.rebind(action, keys::chord(modifiers, key)),
            None => {}
        }
    }

    fn rebind(&mut self, action: Action, wanted: egui::KeyboardShortcut) {
        self.rebind_refused = self.keys.refusal(action, wanted).or_else(|| {
            self.anywhere.user_of(wanted).map(|what| format!("{} is already used by \"{what}\".", keys::show(wanted)))
        });
        if self.rebind_refused.is_some() {
            return;
        }
        let mut settings = self.core.lock().settings.clone();
        if wanted == Keys::default_chord(action) {
            settings.shortcuts.remove(&format!("{action:?}"));
        } else {
            settings.shortcuts.insert(format!("{action:?}"), keys::write(wanted));
        }
        self.keys = Keys::new(&settings.shortcuts);
        self.core.save_settings(settings);
        self.recording = None;
    }

    fn shortcuts_overlay(&mut self, ctx: &egui::Context) {
        let layer = egui::Id::new("shortcuts-overlay");
        let shown = presence(ctx, layer, self.show_shortcuts);
        if shown == 0.0 && !self.show_shortcuts {
            return;
        }
        let scrim_rect = ctx.content_rect();
        let mut close = scrim(ctx, "shortcuts-scrim", shown, self.show_shortcuts);
        let max_h = (scrim_rect.height() - 140.0).max(160.0);
        let send_on_enter = self.core.lock().settings.send_on_enter;
        let groups = keys::overlay_groups();
        egui::Area::new(layer)
            .order(egui::Order::Foreground)
            .anchor(egui::Align2::CENTER_CENTER, egui::vec2(0.0, (1.0 - shown) * 8.0))
            .fade_in(false)
            .interactable(self.show_shortcuts)
            .show(ctx, |ui| {
                ui.set_opacity(shown);
                Frame::new()
                    .fill(p().raised)
                    .stroke(Stroke::new(1.0, p().line))
                    .shadow(pop())
                    .corner_radius(16)
                    .inner_margin(Margin { left: 28, right: 28, top: 0, bottom: 20 })
                    .show(ui, |ui| {
                        ui.set_width((scrim_rect.width() - 112.0).clamp(280.0, 960.0));
                        let header = ui.allocate_ui_with_layout(egui::vec2(ui.available_width(), 60.0), Layout::left_to_right(Align::Center), |ui| {
                            ui.label(RichText::new("Shortcuts").font(medium(17.0)).color(p().text));
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                ui.spacing_mut().item_spacing.x = 10.0;
                                if close_button(ui, "Close", false, 28.0).clicked() {
                                    close = true;
                                }
                                ui.label(RichText::new("Change them in Settings").size(12.0).color(p().faint));
                            });
                        });
                        ui.painter().hline(header.response.rect.x_range(), header.response.rect.bottom(), Stroke::new(1.0, p().line));
                        let draw_group = |ui: &mut Ui, title: &str, list: &[&'static (Bound, &'static str)], top_space: f32| {
                            ui.add_space(top_space);
                            ui.label(RichText::new(title).font(medium(11.5)).color(p().faint));
                            ui.add_space(4.0);
                            ui.scope(|ui| {
                                ui.spacing_mut().item_spacing.y = 0.0;
                                for (i, &(bound, description)) in list.iter().enumerate() {
                                    let (keys_text, description) = match bound {
                                        Bound::Fixed(keys) => {
                                            let (keys, description) = keys::shown(keys, description, send_on_enter);
                                            (keys.to_string(), description)
                                        }
                                        Bound::Set(action, ..) => (self.keys.label(*action), *description),
                                    };
                                    let row = ui.allocate_ui_with_layout(egui::vec2(ui.available_width(), 34.0), Layout::left_to_right(Align::Center), |ui| {
                                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                            ui.spacing_mut().item_spacing.x = 3.0;
                                            for cap in keys::caps(&keys_text).into_iter().rev() {
                                                kbd(ui, cap);
                                            }
                                            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                                                ui.add(egui::Label::new(RichText::new(description).size(13.0).color(p().text)).truncate());
                                            });
                                        });
                                    });
                                    if i > 0 {
                                        ui.painter().hline(row.response.rect.x_range(), row.response.rect.top(), Stroke::new(1.0, p().line));
                                    }
                                }
                            });
                        };
                        let two_cols = ui.available_width() >= 600.0;
                        slim_bar(ui);
                        egui::ScrollArea::vertical()
                            .id_salt("shortcut-keys-scroll")
                            .min_scrolled_height(max_h)
                            .max_height(max_h)
                            .auto_shrink([false, true])
                            .show(ui, |ui| {
                                if two_cols {
                                    let col_w = ((ui.available_width() - 44.0) * 0.5).max(1.0);
                                    ui.horizontal_top(|ui| {
                                        ui.spacing_mut().item_spacing.x = 44.0;
                                        ui.vertical(|ui| {
                                            ui.set_width(col_w);
                                            draw_group(ui, groups[0].0, &groups[0].1, 18.0);
                                            draw_group(ui, groups[1].0, &groups[1].1, 22.0);
                                        });
                                        ui.vertical(|ui| {
                                            ui.set_width(col_w);
                                            draw_group(ui, groups[2].0, &groups[2].1, 18.0);
                                        });
                                    });
                                } else {
                                    draw_group(ui, groups[0].0, &groups[0].1, 18.0);
                                    draw_group(ui, groups[1].0, &groups[1].1, 22.0);
                                    draw_group(ui, groups[2].0, &groups[2].1, 22.0);
                                }
                            });
                    });
            });
        if close {
            self.show_shortcuts = false;
        }
    }

    fn toggle_settings(&mut self) {
        self.show_settings = !self.show_settings;
    }

    /// Select the next thread (sidebar order, wrapping) that is waiting for an approval.
    fn jump_waiting(&mut self) {
        fn walk<'a>(st: &'a State, id: &str, out: &mut Vec<&'a Thread>) {
            for c in st.threads.iter().filter(|c| c.parent.as_deref() == Some(id) || c.side_of.as_deref() == Some(id)) {
                out.push(c);
                walk(st, &c.id, out);
            }
        }
        let at = self.side_chat_on_screen().or_else(|| self.thread.clone());
        let hit = {
            let st = self.core.lock();
            let mut order = vec![];
            for proj in &st.projects {
                for t in st.threads.iter().rev().filter(|t| t.project == proj.id && t.parent.is_none() && !t.is_side_chat()) {
                    order.push(t);
                    walk(&st, &t.id, &mut order);
                }
            }
            let n = order.len();
            let start = order.iter().position(|t| Some(&t.id) == at.as_ref()).map_or(0, |i| i + 1);
            (0..n).map(|k| order[(start + k) % n]).find(|t| t.status == Status::WaitingApproval).map(|t| (t.project.clone(), t.id.clone()))
        };
        if let Some((project, id)) = hit {
            self.open_thread(project, id);
        }
    }

    fn toggle_changes(&mut self) {
        if self.remote_open() {
            return;
        }
        let showing = self.panel_showing() && self.editor.tab == changes::RightTab::Changes;
        self.editor.tab = changes::RightTab::Changes;
        self.set_panel(!showing);
    }

    fn panel_showing(&self) -> bool {
        self.show_changes && !self.page_open() && !self.show_settings
    }

    fn set_panel(&mut self, open: bool) {
        self.show_agents = false;
        (self.compare, self.captain_form, self.review_page) = (None, None, None);
        self.show_settings = false;
        self.show_changes = open;
        if self.show_changes && self.changes_job.is_none() {
            self.changes_at = None;
        }
    }
}

impl crate::driver::Host for App {
    fn open_dir(&mut self, dir: &str) {
        let id = self.core.open_project(dir);
        self.select_project(id);
    }
    fn set_provider(&mut self, provider: &str, model: &str) -> bool {
        self.provider = match provider {
            "claude" => Provider::Claude,
            "codex" => Provider::Codex,
            "agy" => Provider::Agy,
                "copilot" => Provider::Copilot,
            _ => return false,
        };
        self.model = model.to_string();
        true
    }
    fn draft(&self) -> &str {
        &self.draft
    }
    fn set_commit_message(&mut self, text: &str) {
        self.commit_msg = text.to_string();
    }
    fn hot(&self) -> &std::collections::HashMap<&'static str, egui::Rect> {
        &self.hot
    }
    fn observe(&self) -> (String, usize, usize) {
        let st = self.core.lock();
        let t = self.thread.as_ref().and_then(|id| st.thread(id));
        let status = match t.map(|t| t.status) {
            Some(Status::Running) => "running",
            Some(Status::WaitingApproval) => "waiting",
            Some(Status::Stopping) => "stopping",
            Some(Status::Idle) => "idle",
            Some(Status::Failed) => "failed",
            Some(Status::Cancelled) => "cancelled",
            None => "none",
        };
        let children = t.map(|t| st.descendants(&t.id).len()).unwrap_or(0);
        (status.to_string(), children, st.threads.len())
    }
    fn project_dir(&self) -> Option<String> {
        self.project_path()
    }
    fn select_thread(&mut self, text: &str) -> bool {
        let needle = text.to_lowercase();
        let hit = {
            let st = self.core.lock();
            let find = |top: bool| {
                st.threads.iter().rev().find(|t| !t.is_side_chat() && (!top || t.parent.is_none()) && t.title.to_lowercase().contains(&needle))
            };
            find(true).or_else(|| find(false)).map(|t| (t.project.clone(), t.id.clone()))
        };
        let Some((project, id)) = hit else { return false };
        self.project = Some(project);
        self.thread = Some(id);
        true
    }
    fn screenshot(&mut self, path: String) {
        self.shot = Some(path);
        self.shot_sent = None;
        self.shot_write = None;
    }
    fn quit(&mut self) {
        self.quitting = true;
    }
    fn shot_pending(&self) -> bool {
        self.shot.is_some()
    }
}

impl eframe::App for App {
    fn raw_input_hook(&mut self, ctx: &egui::Context, raw: &mut egui::RawInput) {
        if raw.viewport_id != egui::ViewportId::ROOT {
            let focused = main_focus(ctx);
            ctx.data_mut(|d| d.insert_temp(egui::Id::new(MAIN_FOCUS), focused));
            return self.popout_input(ctx, raw);
        }
        self.take_popout_draft();
        // Taken here, once per frame: a discarded pass would otherwise hide the event from `screenshot`.
        if let Some(img) = raw.events.iter().find_map(|e| match e {
            egui::Event::Screenshot { image, .. } => Some(image.clone()),
            _ => None,
        }) {
            self.shot_image = Some(img);
        }
        if let Some(mut d) = self.driver.take() {
            d.tick(self, ctx, raw);
            if self.quitting {
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
            self.driver = Some(d);
        }
        // egui may surrender text focus while processing Escape, before shortcuts run.
        self.escape_text_edit = if raw.events.iter().any(first_escape) {
            focused_text_edit(ctx).or_else(|| self.desk.focused_button(ctx))
        } else {
            None
        };
        ctx.data_mut(|d| d.remove::<Option<egui::Id>>(egui::Id::new(MAIN_FOCUS)));
    }

    fn logic(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        drawing::collect(ctx);
        if let Some(driver) = self.driver.as_mut().filter(|d| !d.done) {
            driver.watch(frame.info().cpu_usage.unwrap_or_default());
        }
        if ctx.input(|i| i.time_since_last_scroll()) < SCROLL_KEEPS_DRAWING {
            ctx.request_repaint();
        }
        if !self.first_frame && ctx.cumulative_frame_nr() > 0 && self.updates.is_none() && update::enabled() {
            self.start_updates(ctx);
        }
        if let Some(watch) = &mut self.updates
            && let Some(state) = watch.results.try_iter().last()
        {
            let ready = match &state {
                UpdateState::Checked(Ok(Outcome::Ready(version, bundle))) => Some((version.clone(), bundle.clone())),
                _ => None,
            };
            let status = match &state {
                UpdateState::Checking => "Checking for updates".into(),
                UpdateState::Checked(Ok(Outcome::Current)) => "Up to date".into(),
                UpdateState::Checked(Ok(Outcome::Available(version))) => format!("Version {version} is available"),
                UpdateState::Checked(Ok(Outcome::Ready(version, _))) => format!("Update available: {version}. Restart on your Mac."),
                UpdateState::Checked(Err(_)) => "Could not check for updates".into(),
            };
            self.core.update(|st| st.update_status = status);
            watch.state = state;
            let asked = self.update_wanted && !matches!(watch.state, UpdateState::Checking);
            if asked {
                self.update_wanted = false;
            }
            if let Some((version, bundle)) = ready {
                if !asked {
                    self.toast_with_action(format!("Leo Code {version} is ready"), "Restart to update", ToastAction::Restart(bundle));
                }
            } else if asked {
                self.programs.leo_failed();
                self.toast_as(Tone::Bad, "Could not install the update");
            }
        }
        // AppKit resets the buttons on resize and full screen; re-place them every frame (cheap).
        crate::mac::place_traffic_lights(20.0, 44.0 * f64::from(ctx.zoom_factor()) - 14.0);
        if std::env::var("LEO_SIZE").is_ok() && self.first_frame {
            if let Some(n) = crate::mac::window_number() {
                eprintln!("leo: window id {n}");
            }
            if self.driver.is_some() {
                crate::mac::show_for_tests();
            }
        }
        if self.driver.as_ref().is_some_and(|d| !d.done) {
            ctx.request_repaint_after(std::time::Duration::from_millis(100));
        }
        if ctx.data_mut(|d| d.remove_temp::<bool>(quit_asked())).is_some() {
            self.ask_to_leave(ctx, Leaving::Quit);
        }
        self.check_quit_shortcut(ctx);
        self.core.terminals.attach(ctx);
        self.reap_shells();
        if std::mem::take(&mut self.recheck_providers_due) {
            self.recheck_providers(ctx);
        }
        self.follow_sign_in();
        self.follow_updates(ctx);
        if ctx.input(|i| i.viewport().close_requested()) && !self.quitting {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            if self.has_popout() && !ctx.input(|i| i.viewport().fullscreen.unwrap_or(false)) {
                crate::mac::minimize();
            } else {
                crate::mac::hide_app();
            }
        }
        self.open_clicked_notification(ctx);
        self.follow_anywhere(ctx);
        self.run_popout(ctx);
        self.keep_loaded();
        let (front, seen) = ctx.input(|i| (i.viewport().focused.unwrap_or(true), i.viewport().visible() != Some(false)));
        let in_use = self.in_use(front);
        let acted = self.acted_in_popout() | ctx.input(|i| !i.events.is_empty());
        self.core.note_use(in_use, acted);
        self.watch_visit(front);
        let focused = in_use && seen;
        self.diag.frame(ctx.input(|i| i.unstable_dt));
        let pending = self.watch_agents(focused);
        self.watch_remote_alerts(focused);
        crate::mac::set_badge(if pending > 0 && !in_use { Some(pending.to_string()) } else { None }.as_deref());
    }

    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        if ui.input(|i| i.viewport().visible()) == Some(false) {
            return;
        }
        let started = Instant::now();
        self.hot.clear();
        self.preview.start_frame();
        let ctx = ui.ctx().clone();
        selection::install(&ctx);
        // ⌘+, ⌘− and ⌘0 change egui's zoom directly, so keep the setting in step with them.
        let keyed = ctx.zoom_factor();
        if (keyed - self.zoom).abs() > 0.001 {
            self.zoom = keyed;
            self.core.update(|st| st.settings.ui_zoom = keyed);
        }
        if ctx.input(|i| i.events.contains(&egui::Event::WindowFocused(true))) {
            crate::mac::recheck_notifications();
        }
        self.follow_default();
        let folder = self.project.as_ref().and_then(|id| self.core.lock().project(id).map(|p| p.path.clone()));
        if let Some(folder) = folder {
            self.git_history.warm_faces(&ctx, &folder);
        }
        let (theme, background, background_strength, reduce_motion, zoom) = {
            let st = self.core.lock();
            crate::theme::set_reading(&st.settings.transcript_font, st.settings.transcript_size, st.settings.chat_width);
            crate::theme::set_accent(&st.settings.accent);
            crate::theme::set_code_size(&st.settings.code_size);
            crate::theme::set_fonts(&ctx, &st.settings.interface_font, &st.settings.code_font);
            crate::theme::set_clock_24h(st.settings.clock_24h);
            crate::theme::set_diff_blue(st.settings.diff_blue);
            self.tools_open = st.settings.tools_open;
            self.tools_hidden = st.settings.tools_hidden;
            self.compact_sidebar = st.settings.compact_sidebar;
            (
                st.settings.theme.clone(),
                st.settings.background.clone(),
                st.settings.background_strength.clone(),
                st.settings.reduce_motion,
                st.settings.ui_zoom.clamp(0.5, 2.5),
            )
        };
        if zoom != self.zoom {
            self.zoom = zoom;
            ctx.set_zoom_factor(zoom);
        }
        crate::theme::follow_system(&ctx, &theme, reduce_motion);
        self.hold_view(&ctx);
        self.poll_remote(&ctx);
        if self.thread.is_some() || self.composing {
            (self.compare, self.captain_form) = (None, None);
        }
        if self.show_agents
            || self.compare.is_some()
            || self.captain_form.is_some()
            || self.remote_open()
            || self.composing
            || self.review_page.as_ref().is_some_and(|r| self.thread.as_deref() != Some(r.thread.as_str()))
        {
            self.review_page = None;
        }
        self.poll_keep();
        self.poll_sound();
        self.sync_draft();
        let was_settings = self.show_settings;
        self.sketch_ui(&ctx);
        let stop_shortcut = self.shortcuts(ui);
        self.palette_ui(&ctx);
        self.poll_cloning();
        self.import_ui(&ctx);
        self.issues_ui(&ctx);
        self.poll_links(&ctx);
        self.sidebar(ui);
        self.hold_view(&ctx);
        self.sync_draft();
        let stop_shortcut = self.follow_beside(&ctx, stop_shortcut);
        let bare = self.on_page(Overview::History) || self.compare.is_some() || self.captain_form.is_some() || self.review_page.is_some();
        let full = ctx.input(|i| i.viewport().fullscreen.unwrap_or(false));
        let sidebar_shown = ctx.animate_bool_responsive(egui::Id::new("sidebar").with("animation"), !self.sidebar_hidden);
        if bare && sidebar_shown < 1.0 && !full && cfg!(target_os = "macos") {
            egui::Panel::left("traffic-spacer")
                .show_separator_line(false)
                .exact_size(60.0 * (1.0 - sidebar_shown))
                .resizable(false)
                .frame(Frame::new().fill(p().page))
                .show(ui, |ui| {
                    let r = ui.allocate_response(ui.available_size(), Sense::click_and_drag());
                    window_drag(ui, &r);
                });
        }
        if self.show_settings && !was_settings {
            self.providers = Default::default();
        }
        self.settings_modal(&ctx);
        self.removal_modal(&ctx);
        self.usage_ui(&ctx);
        for id in ["usage-window", "issues", "import-project", "schedule-form", "pair-device", "add-mac", "remove-mac", "allow-terminal", "remove-device", "keep-attempt", "keep-conflicts", "comment-pull", "post-pull", draw::THROW_AWAY, sidebar::REMOVE] {
            linger(&ctx, egui::Id::new(id));
        }
        if let Some(text) = self.diag.take_copy() {
            ctx.copy_text(text);
            self.toast_as(Tone::Good, "Diagnostics copied");
        }
        if !self.remote_open() {
            self.update_git(&ctx);
        }
        self.tick_editor(&ctx);
        let remote_on = self.remote_open() && !self.page_open();
        let editor_workspace = !remote_on && self.editor.expanded && self.show_changes && !self.page_open();
        let overlay = ctx.viewport_rect().width() < changes::OVERLAY_BELOW;
        let was_changes = self.show_changes;
        // The full view has no slide of its own; snap the panel closed before clearing expanded.
        if self.editor.expanded && !self.show_changes {
            ctx.animate_bool_with_time(egui::Id::new("changes").with("animation"), false, 0.0);
            ctx.animate_bool_with_time(egui::Id::new("changes-overlay").with("animation"), false, 0.0);
            self.editor.expanded = false;
        }
        let room = ui.available_width();
        if !remote_on && !editor_workspace && !self.page_open() && !overlay {
            self.changes_panel(ui);
        }
        let was_terminal = self.show_terminal;
        let drawer = ctx.animate_bool_responsive(egui::Id::new("terminal").with("animation"), self.show_terminal && !remote_on);
        if drawer > 0.0 && !self.page_open() && !remote_on {
            self.terminal_drawer(ui);
        }
        let changes_bottom = ui.available_rect_before_wrap().bottom();
        let stage = egui::CentralPanel::default().frame(Frame::new().fill(p().page)).show(ui, |ui| {
            if remote_on {
                self.side.card = false;
                self.remote_main(ui);
            } else if editor_workspace {
                self.side.card = false;
                let full = ui.max_rect();
                Frame::new().fill(p().ground).show(ui, |ui| {
                    ui.set_min_size(ui.available_size());
                    self.changes_content(ui);
                });
                if !self.sidebar_hidden {
                    ui.painter().vline(full.left() + 0.5, full.y_range(), Stroke::new(1.0, p().line));
                }
            } else {
                let full = ui.max_rect();
                // Once the side panel is closing, judge by the room it leaves, so the card slides in with it instead of popping in halfway.
                self.side.fits = if self.show_changes { full.width() } else { room } >= details::CARD_NEEDS;
                let card = !self.page_open() && self.side.fits && !self.show_changes && self.core.lock().settings.details_card;
                if !self.page_open() {
                    let shown = ctx.animate_bool_responsive(egui::Id::new("overview-card").with("animation"), card);
                    let column = full.width() - details::CARD_WIDTH * shown;
                    let reading = Some((full.left() + column / 2.0, (column - 40.0).clamp(0.0, crate::theme::chat_width())));
                    sky::paint(ui, full, &background, &background_strength, reading);
                }
                self.side.card = card;
                let held = self.beside_active().then(|| beside::hold_keys(&ctx));
                self.main(ui, stop_shortcut);
                beside::give_back(&ctx, held);
            }
        }).response.rect;
        let overlay_slide = ctx.animate_bool_responsive(
            egui::Id::new("changes-overlay").with("animation"),
            !remote_on && self.show_changes && overlay && !editor_workspace && !self.page_open(),
        );
        if !remote_on && !editor_workspace && overlay && !self.page_open() && overlay_slide > 0.0 {
            self.changes_overlay(&ctx, changes_bottom, overlay_slide);
        }
        if !remote_on && !self.page_open() && self.project.is_some() {
            self.window_toggles(&ctx);
        }
        self.sidebar_toggle(ui);
        self.selection_bar_ui(&ctx);
        self.terminal_bar_ui(&ctx);
        self.shortcuts_overlay(&ctx);
        self.draw_toasts(&ctx);
        self.leave_dialog(&ctx);
        linger(&ctx, egui::Id::new(LEAVE_DIALOG));
        self.recording_dialog(&ctx);
        self.media_viewer_ui(&ctx);
        drawing::big(&ctx);
        self.preview.settle(&ctx);
        self.navigate(&ctx, stage);
        self.tick_drafts(&ctx);
        self.tick_effort(&ctx);
        if self.draft_key() != self.draft_owner.as_deref() {
            ctx.request_repaint();
        }
        if self.show_changes != was_changes || self.show_terminal != was_terminal {
            ctx.request_repaint();
        }
        if self.first_frame {
            self.first_frame = false;
            let click_ctx = ctx.clone();
            crate::mac::watch_clicks(move || click_ctx.request_repaint_after(Duration::from_millis(50)));
            crate::mac::watch_page_keys();
            crate::mac::accept_direct_text();
            anywhere::watch(&ctx);
            let paste_ctx = ctx.clone();
            let data_dir = crate::store::Store::default_dir();
            crate::mac::watch_paste(move |pasted| {
                let Some(owner) = paste_ctx.data(|d| d.get_temp::<String>(composer::draft_id())) else { return false };
                if main_focus(&paste_ctx) != Some(composer::draft_id().with(&owner)) {
                    return false;
                }
                match pasted {
                    crate::mac::Pasted::File(path) => composer::paste_file(owner, path),
                    crate::mac::Pasted::Image(bytes) => {
                        let (ctx, dir) = (paste_ctx.clone(), data_dir.clone());
                        composer::PASTING.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                        std::thread::spawn(move || {
                            match crate::store::Store::save_attachment(&dir, &bytes) {
                                Ok(path) => composer::paste_file(owner, path),
                                Err(err) => eprintln!("leo: could not save pasted image: {err}"),
                            }
                            composer::PASTING.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
                            ctx.request_repaint();
                        });
                    }
                }
                paste_ctx.request_repaint();
                true
            });
            if update::enabled() {
                // The old app stays beside this one until this one has survived its first seconds.
                let core = self.core.clone();
                std::thread::spawn(move || {
                    std::thread::sleep(Duration::from_secs(10));
                    if let Err(error) = update::remove_previous() {
                        core.log_event("update_cleanup_failed", "", serde_json::json!({ "error": error.to_string() }));
                    }
                });
                ctx.request_repaint();
            }
            if let Some(t0) = std::env::var("LEO_T0").ok().and_then(|v| v.parse::<u128>().ok()) {
                let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
                eprintln!("leo: first frame {:.1} ms after launch", (now.saturating_sub(t0)) as f64 / 1e6);
            }
        }
        self.ui_passes = self.ui_passes.saturating_add(1);
        self.diag.record_ui(started.elapsed());
        self.screenshot(&ctx);
    }

    fn on_exit(&mut self) {
        self.anywhere.release();
        self.put_popout_away();
        self.end_visit();
        self.stop_cloning();
        self.editor.flush_sync();
        self.save_editor_recovery();
        self.save_drafts();
        self.settle_effort();
        self.drawer_shells.clear();
        self.shells.clear();
        self.core.shutdown();
    }
}

impl App {
    fn start_updates(&mut self, ctx: &egui::Context) {
        let (check, requests) = mpsc::sync_channel(1);
        let (report, results) = mpsc::channel();
        let core = self.core.clone();
        let ctx = ctx.clone();
        self.updates = Some(UpdateWatch { check, results, state: UpdateState::Checking });
        std::thread::spawn(move || {
            let mut wanted = false;
            loop {
                if report.send(UpdateState::Checking).is_err() {
                    break;
                }
                ctx.request_repaint();
                let result = update::check(|| wanted || core.lock().settings.auto_update);
                if let Err(error) = &result {
                    core.log_event("update_failed", "", serde_json::json!({ "error": error.to_string() }));
                }
                let ready = matches!(&result, Ok(Outcome::Ready(..)));
                if report.send(UpdateState::Checked(result)).is_err() {
                    break;
                }
                ctx.request_repaint();
                if ready {
                    break;
                }
                match requests.recv_timeout(Duration::from_secs(6 * 3600)) {
                    Ok(install) => wanted = install,
                    Err(mpsc::RecvTimeoutError::Timeout) => wanted = false,
                    Err(mpsc::RecvTimeoutError::Disconnected) => break,
                }
            }
        });
    }

    fn restart_into(&mut self, ctx: &egui::Context, bundle: PathBuf) {
        self.ask_to_leave(ctx, Leaving::Restart(bundle));
    }

    fn ask_to_leave(&mut self, ctx: &egui::Context, how: Leaving) {
        if crate::core::agents_at_work(&self.core.lock()) == 0 {
            self.leave(ctx, how);
        } else {
            self.leaving = Some(how);
            crate::mac::come_forward();
            ctx.request_repaint();
        }
    }

    fn leave(&mut self, ctx: &egui::Context, how: Leaving) {
        if let Leaving::Restart(bundle) = how {
            *self.restart.lock().unwrap() = Some(bundle);
        }
        self.leaving = None;
        self.quitting = true;
        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
    }

    fn leave_dialog(&mut self, ctx: &egui::Context) {
        let Some(how) = &self.leaving else { return };
        let (count, waiting) = {
            let st = self.core.lock();
            (crate::core::agents_at_work(&st), st.waiting_messages(crate::core::unix_now()))
        };
        if count == 0 {
            self.leaving = None;
            return;
        }
        let (title, they) = if count == 1 { ("1 agent is still working".to_string(), "It’ll") } else { (format!("{count} agents are still working"), "They’ll") };
        let verb = if matches!(how, Leaving::Quit) { "Quit" } else { "Restart" };
        let modal = dialog(ctx, egui::Id::new(LEAVE_DIALOG)).show(ctx, |ui| {
            ui.set_width((ctx.content_rect().width() - 64.0).clamp(220.0, 380.0));
            ui.spacing_mut().item_spacing = egui::vec2(8.0, 5.0);
            ui.add(egui::Label::new(RichText::new(title).font(medium(16.0)).color(p().text)).wrap());
            ui.add(egui::Label::new(RichText::new(format!("{they} stop if you {}.", verb.to_lowercase())).color(p().muted)).wrap());
            if waiting > 0 {
                let words = if waiting == 1 { "1 message is waiting to be sent.".to_string() } else { format!("{waiting} messages are waiting to be sent.") };
                ui.add(egui::Label::new(RichText::new(words).color(p().muted)).wrap());
            }
            ui.add_space(15.0);
            ui.allocate_ui_with_layout(egui::vec2(ui.available_width(), 32.0), Layout::right_to_left(Align::Center), |ui| {
                let stay = ui.add(primary_button("Keep working").min_size(egui::vec2(0.0, 32.0)));
                let go = ui.add(secondary_button(verb).min_size(egui::vec2(0.0, 32.0)));
                if !stay.has_focus() && !go.has_focus() {
                    stay.request_focus();
                }
                self.hot.insert("leave-stay", stay.rect);
                self.hot.insert("leave-go", go.rect);
                (stay.clicked(), go.clicked())
            })
            .inner
        });
        let (stay, go) = modal.inner;
        if go {
            if let Some(how) = self.leaving.take() {
                self.leave(ctx, how);
            }
        } else if stay || modal.should_close() {
            self.leaving = None;
        }
    }

    fn screenshot(&mut self, ctx: &egui::Context) {
        let Some(path) = self.shot.clone() else { return };
        if let Some(write) = &self.shot_write {
            if let Some(result) = write.lock().unwrap().take() {
                match result {
                    Ok(()) => {
                        eprintln!("leo: screenshot saved to {path}");
                        self.shot = None;
                    }
                    Err(e) => eprintln!("leo: could not save screenshot to {path}: {e}"),
                }
            }
        } else if let Some(img) = self.shot_image.take() {
            self.shot_write = Some(spawn_job(ctx, move || {
                let [w, h] = img.size;
                let mut ppm = format!("P6\n{w} {h}\n255\n").into_bytes();
                for p in &img.pixels {
                    ppm.extend_from_slice(&[p.r(), p.g(), p.b()]);
                }
                std::fs::write(path, ppm)
            }));
        } else if self.ui_passes >= 3 && ctx.cumulative_frame_nr() >= 30 && self.shot_sent.is_none_or(|at| ctx.cumulative_frame_nr() > at + 60) {
            // A request made in a discarded pass can be lost, so ask again after a second of frames.
            ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(Default::default()));
            self.shot_sent = Some(ctx.cumulative_frame_nr());
            ctx.request_repaint();
        } else {
            ctx.request_repaint();
        }
    }
}

fn take_press(ctx: &egui::Context) -> Option<(Key, Option<Key>, egui::Modifiers)> {
    ctx.input_mut(|i| {
        let pressed = i.events.iter().find_map(|event| match event {
            egui::Event::Key { key, physical_key, pressed: true, repeat: false, modifiers } => Some((*key, *physical_key, *modifiers)),
            _ => None,
        });
        i.events.retain(|event| {
            !matches!(event, egui::Event::Key { .. } | egui::Event::Text(_) | egui::Event::Copy | egui::Event::Cut | egui::Event::Paste(_))
        });
        pressed
    })
}

fn first_escape(event: &egui::Event) -> bool {
    matches!(event, egui::Event::Key { key: Key::Escape, pressed: true, repeat: false, modifiers, .. } if !modifiers.any())
}

const MAIN_FOCUS: &str = "main-focus";

fn main_focus(ctx: &egui::Context) -> Option<egui::Id> {
    ctx.data(|d| d.get_temp::<Option<egui::Id>>(egui::Id::new(MAIN_FOCUS))).unwrap_or_else(|| ctx.memory(|m| m.focused()))
}

fn focused_text_edit(ctx: &egui::Context) -> Option<egui::Id> {
    main_focus(ctx).filter(|id| egui::TextEdit::load_state(ctx, *id).is_some())
}

pub(crate) const SOUNDS: [(&str, &str); 4] = [("Tink", "Subtle chime"), ("Glass", "Glass"), ("Ping", "Ping"), ("Pop", "Pop")];

const OWN_SOUND: &str = "custom";
const SOUND_TYPES: [&str; 6] = ["aiff", "aif", "wav", "mp3", "m4a", "caf"];
const SOUND_BYTES: u64 = 5 << 20;
const SOUND_LIMIT: Duration = Duration::from_secs(10);

pub(crate) fn sound_choices(settings: &Settings) -> Vec<(&'static str, &str)> {
    let own = (!settings.sound_file.is_empty()).then_some((OWN_SOUND, settings.sound_file.as_str()));
    SOUNDS.into_iter().chain(own).collect()
}

pub(crate) fn sound_label(settings: &Settings) -> &str {
    sound_choices(settings).into_iter().find(|(id, _)| *id == settings.sound_name).map_or(SOUNDS[0].1, |(_, label)| label)
}

fn sound_type(path: &Path) -> Option<&'static str> {
    let ext = path.extension()?.to_str()?;
    SOUND_TYPES.into_iter().find(|known| ext.eq_ignore_ascii_case(known))
}

fn sound_path(settings: &Settings, data: &Path) -> PathBuf {
    let own = sound_type(Path::new(&settings.sound_file)).filter(|_| settings.sound_name == OWN_SOUND).map(|ext| data.join("sounds").join(format!("alert.{ext}")));
    own.filter(|path| path.is_file()).unwrap_or_else(|| {
        let name = SOUNDS.iter().find(|(file, _)| *file == settings.sound_name).map_or(SOUNDS[0].0, |(file, _)| file);
        format!("/System/Library/Sounds/{name}.aiff").into()
    })
}

fn import_sound(store: &crate::store::Store, path: &Path) -> Option<String> {
    use std::io::Read;
    let ext = sound_type(path)?;
    let name = path.file_name()?.to_str()?.to_string();
    let mut bytes = Vec::new();
    std::fs::File::open(path).ok()?.take(SOUND_BYTES + 1).read_to_end(&mut bytes).ok()?;
    if bytes.len() as u64 > SOUND_BYTES {
        return None;
    }
    let (status, ..) = crate::env::run_capped(std::process::Command::new("/usr/bin/afinfo").arg(path), SOUND_LIMIT, 0).ok()?;
    if !status.success() {
        return None;
    }
    store.save_sound(ext, &bytes).ok()?;
    Some(name)
}

pub(super) fn play_sound(settings: &Settings, data: &Path) {
    let volume = settings.sound_volume.clamp(0.0, 1.0);
    if volume > 0.0 && cfg!(all(target_os = "macos", not(test))) {
        let (settings, data) = (settings.clone(), data.to_path_buf());
        std::thread::spawn(move || {
            let mut play = std::process::Command::new("afplay");
            play.args(["-v", &volume.to_string()]).arg(sound_path(&settings, &data));
            let _ = crate::env::run_capped(&mut play, SOUND_LIMIT, 0);
        });
    }
}

fn alerts_on(settings: &Settings, status: Status) -> bool {
    settings.notify
        && match status {
            Status::WaitingApproval => settings.notify_approval,
            Status::Failed => settings.notify_failed,
            _ => settings.notify_finished,
        }
}

const LEAVE_DIALOG: &str = "leave-agents";

fn quit_asked() -> egui::Id {
    egui::Id::new("quit-asked")
}

pub fn watch_quit(ctx: &egui::Context, core: &Arc<Core>) {
    let (ctx, core) = (ctx.clone(), Arc::downgrade(core));
    crate::mac::watch_quit(move || {
        let works = core.upgrade().is_some_and(|core| crate::core::agents_at_work(&core.lock()) > 0);
        if works {
            crate::mac::come_forward();
            ctx.data_mut(|d| d.insert_temp(quit_asked(), true));
            ctx.request_repaint();
        }
        works
    });
}

fn clicked_notification() -> egui::Id {
    egui::Id::new("clicked-notification")
}

pub fn watch_notification_clicks(ctx: &egui::Context) {
    let ctx = ctx.clone();
    crate::mac::watch_notification_clicks(move |thread| {
        ctx.data_mut(|d| d.insert_temp(clicked_notification(), thread));
        ctx.request_repaint();
    });
}

fn notify(thread: Option<&str>, title: &str, body: &str) {
    if crate::mac::notify(thread, title, body) {
        return;
    }
    let esc = |t: &str| t.replace('\\', "").replace('"', "'");
    let script = format!("display notification \"{}\" with title \"Leo\" subtitle \"{}\"", esc(body), esc(title));
    std::thread::spawn(move || {
        let _ = crate::env::run_capped(std::process::Command::new("osascript").args(["-e", &script]), Duration::from_secs(10), 0);
    });
}

impl App {
    fn thread_view_visible(&self) -> bool {
        !self.show_settings && !self.show_agents
    }

    /// Notifications while leo is in the background, and keeping the Mac awake while agents work.
    /// Returns the count of unanswered approvals and unread answers so the Dock badge shares the same state lock.
    fn watch_agents(&mut self, focused: bool) -> usize {
        use std::hash::{DefaultHasher, Hash, Hasher};
        let visible = self.thread_view_visible();
        let (busy, going, waiting, stopping, names, settings, pending, sig) = {
            let st = self.core.lock();
            let mut h = DefaultHasher::new();
            let mut busy_count = 0usize;
            let mut all_seen = true;
            let mut rev_mix = 0u64;
            for t in &st.threads {
                if t.busy() {
                    busy_count += 1;
                    if all_seen && !self.seen_busy.contains(&t.id) {
                        all_seen = false;
                    }
                    rev_mix = rev_mix.wrapping_add(t.rev.wrapping_mul(0x9e37_79b9_7f4a_7c15) ^ (t.status as u64));
                }
            }
            (st.settings.notify, st.settings.keep_awake, st.settings.remote, st.settings.stay_reachable, self.first_frame, self.thread.as_deref(), self.core.revision()).hash(&mut h);
            self.seen_turn.values().fold(0u64, |sum, turn| sum.wrapping_add(*turn)).hash(&mut h);
            let sig = (h.finish() ^ rev_mix, busy_count, focused, visible);
            if all_seen && busy_count == self.seen_busy.len() && self.watch_sig == Some(sig) {
                let notify_enabled = st.settings.notify;
                drop(st);
                for (text, left) in self.core.take_usage_warnings() {
                    if notify_enabled && !focused {
                        notify(None, "Plan usage", &text);
                    }
                    self.toast_usage(text, left);
                }
                self.show_settled_pulls();
                self.show_woken(focused, notify_enabled);
                self.show_cleanup_notes();
                for (thread, text) in self.core.take_steer_notices() {
                    if self.thread.as_deref() == Some(thread.as_str()) {
                        self.toast_as(Tone::Warn, text);
                    }
                }
                return self.last_pending;
            }
            let busy: std::collections::HashSet<String> = st.threads.iter().filter(|t| t.busy()).map(|t| t.id.clone()).collect();
            let held = crate::core::still_working(&st);
            let unread = |t: &&Thread| self.thread_unread(t) && !t.busy() && !t.settled && t.snooze.is_none() && !t.is_worker() && !held.contains(t.id.as_str()) && crate::core::worth_telling(&st, t);
            let pending = pending_approvals(&st) + st.threads.iter().filter(unread).count();
            let going: HashSet<String> = busy.iter().cloned().chain(held.into_iter().map(str::to_owned)).collect();
            let waiting: std::collections::HashSet<String> =
                st.threads.iter().filter(|t| t.status == Status::WaitingApproval).map(|t| t.id.clone()).collect();
            let stopping: HashSet<String> = st.threads.iter().filter(|t| t.status == Status::Stopping).map(|t| t.id.clone()).collect();
            // Busy threads plus the few that just stopped; hashing every thread id each frame cost more than the rest.
            let just_stopped = self.seen_going.iter().filter(|id| !busy.contains(*id)).filter_map(|id| st.thread(id));
            let names: std::collections::HashMap<_, _> = st
                .threads
                .iter()
                .filter(|t| t.busy())
                .chain(just_stopped)
                .map(|t| {
                    let stopped = t.last_own_item().is_some_and(|item| matches!(item.kind, Kind::Notice) && item.text == "Stopped");
                    (t.id.clone(), (face(t).1, t.title.clone(), t.status, stopped, st.muted(t), crate::core::end_worth_telling(&st, t)))
                })
                .collect();
            (busy, going, waiting, stopping, names, st.settings.clone(), pending, sig)
        };
        let (notify_enabled, keep_awake) = (settings.notify, settings.keep_awake);
        for (id, (_, title, status, stopped, _, tell)) in &names {
            if !matches!(status, Status::Idle | Status::Failed) {
                continue;
            }
            if *stopped || self.seen_stopping.contains(id) {
                if self.seen_busy.contains(id) {
                    self.toast(format!("Stopped “{title}”"));
                }
            } else if *tell && !going.contains(id) && !self.showing(id) {
                let (ended, tone) = if *status == Status::Failed { ("stopped with an error", Tone::Bad) } else { ("finished", Tone::Good) };
                self.toast_with_action(format!("“{title}” {ended}"), "Open", ToastAction::OpenThread(id.clone())).tone = tone;
            }
        }
        if focused && !self.first_frame {
            let asks: Vec<_> = waiting
                .difference(&self.seen_waiting)
                .filter(|id| !self.showing(id))
                .filter_map(|id| names.get(id).map(|(_, title, ..)| (id.clone(), title.clone())))
                .collect();
            for (id, title) in asks {
                self.toast_with_action(format!("“{title}” needs you"), "Open", ToastAction::OpenThread(id)).tone = Tone::Ask;
            }
        }
        if notify_enabled && !focused && !self.first_frame {
            let mut sound = false;
            for id in self.seen_going.difference(&going).filter(|id| !self.seen_stopping.contains(*id) && !self.popped(id)) {
                if let Some((name, title, status, _, _, true)) = names.get(id)
                    && alerts_on(&settings, *status)
                {
                    notify(Some(id), title, &format!("{name} {}", if *status == Status::Failed { "stopped with an error" } else { "finished" }));
                    sound = true;
                }
            }
            for id in waiting.difference(&self.seen_waiting).filter(|id| !self.popped(id)) {
                if let Some((name, title, _, _, false, _)) = names.get(id)
                    && alerts_on(&settings, Status::WaitingApproval)
                {
                    notify(Some(id), title, &format!("{name} needs you"));
                    sound = true;
                }
            }
            if sound && settings.notify_sound {
                play_sound(&settings, self.core.store.dir());
            }
        }
        for (text, left) in self.core.take_usage_warnings() {
            if notify_enabled && !focused {
                notify(None, "Plan usage", &text);
            }
            self.toast_usage(text, left);
        }
        self.show_settled_pulls();
        self.show_woken(focused, notify_enabled);
        self.show_cleanup_notes();
        for (thread, text) in self.core.take_steer_notices() {
            if self.thread.as_deref() == Some(thread.as_str()) {
                self.toast_as(Tone::Warn, text);
            }
        }
        let want_awake = keep_awake && !busy.is_empty();
        if want_awake && self.awake.is_none() {
            self.awake = Some(hold_caffeinate("-i"));
        } else if !want_awake {
            self.awake = None;
        }
        let want_reachable = wants_stay_reachable(settings.remote, settings.stay_reachable);
        if want_reachable && self.reachable.is_none() {
            // -s keeps the system awake only on AC power.
            self.reachable = Some(hold_caffeinate("-s"));
        } else if !want_reachable {
            self.reachable = None;
        }
        self.seen_busy = busy;
        self.seen_going = going;
        self.seen_stopping = stopping;
        self.seen_waiting = waiting;
        self.watch_sig = Some(sig);
        self.last_pending = pending;
        pending
    }

    fn poll_sound(&mut self) {
        let Some(done) = self.sound_job.as_ref().and_then(|job| job.lock().unwrap().take()) else { return };
        self.sound_job = None;
        let Some(sound_file) = done else {
            self.toast_as(Tone::Bad, "Leo can’t play this file");
            return;
        };
        let settings = Settings { sound_name: OWN_SOUND.into(), sound_file, ..self.core.lock().settings.clone() };
        play_sound(&settings, self.core.store.dir());
        self.core.save_settings(settings);
    }

    fn watch_remote_alerts(&mut self, focused: bool) {
        if self.first_frame {
            return;
        }
        let Some(remote) = self.core.remote.get() else { return };
        let alerts = remote.take_desktop_alerts();
        if alerts.is_empty() {
            return;
        }
        let settings = self.core.lock().settings.clone();
        let macs = remote.linked_macs();
        let mut sound = false;
        for alert in alerts {
            let Some((mac, _)) = macs.iter().find(|(m, _)| m.id == alert.mac_id) else { continue };
            if !settings.notify || !mac.notify {
                continue;
            }
            let status = match alert.kind {
                crate::remote::RemoteAlertKind::Approval => Status::WaitingApproval,
                crate::remote::RemoteAlertKind::Failed => Status::Failed,
                crate::remote::RemoteAlertKind::Finished => Status::Idle,
            };
            if !alerts_on(&settings, status) {
                continue;
            }
            let on_screen = self.thread_view_visible()
                && self.remote_ui.selected_thread() == Some((alert.mac_id.as_str(), alert.thread_id.as_str()));
            if focused {
                if !on_screen {
                    let (what, tone) = match alert.kind {
                        crate::remote::RemoteAlertKind::Approval => ("needs you", Tone::Ask),
                        crate::remote::RemoteAlertKind::Finished => ("finished", Tone::Good),
                        crate::remote::RemoteAlertKind::Failed => ("stopped with an error", Tone::Bad),
                    };
                    self.toast_with_action(
                        format!("“{}” {what} — on {}", alert.title, alert.mac_name),
                        "Open",
                        ToastAction::OpenRemoteThread { mac_id: alert.mac_id, thread_id: alert.thread_id },
                    )
                    .tone = tone;
                }
                continue;
            }
            let body = match alert.kind {
                crate::remote::RemoteAlertKind::Approval => format!("{} needs you on {}", alert.name, alert.mac_name),
                crate::remote::RemoteAlertKind::Finished => format!("{} finished on {}", alert.name, alert.mac_name),
                crate::remote::RemoteAlertKind::Failed => format!("{} stopped with an error on {}", alert.name, alert.mac_name),
            };
            let target = format!("env:{}:{}", alert.mac_id, alert.thread_id);
            notify(Some(&target), &alert.title, &body);
            sound = true;
        }
        if sound && settings.notify_sound {
            play_sound(&settings, self.core.store.dir());
        }
    }
}

fn wants_stay_reachable(remote: bool, stay_reachable: bool) -> bool {
    remote && stay_reachable
}

fn hold_caffeinate(flag: &'static str) -> std::sync::mpsc::Sender<()> {
    // caffeinate exits by itself if leo dies (-w), so it can never outlive us.
    let (stop, until_stopped) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        if let Ok(mut child) =
            std::process::Command::new("caffeinate").args([flag, "-w", &std::process::id().to_string()]).spawn()
        {
            let _ = until_stopped.recv();
            let _ = child.kill();
            let _ = child.wait();
        }
    });
    stop
}

/// Unanswered approvals, for the Dock badge. Only busy threads can hold one: a finished turn expires them.
fn pending_approvals(st: &crate::state::State) -> usize {
    st.threads.iter().filter(|t| t.busy()).flat_map(|t| &t.items).filter(|i| matches!(i.kind, Kind::Approval { answer: None, .. })).count()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_panel_slides_open_and_closed_instead_of_jumping() {
        let dir = crate::core::tests::TestDir::new();
        let core = Core::new(crate::store::Store::open(dir.0.clone()), || {});
        let ctx = egui::Context::default();
        let mut time = 0.0;
        let mut taken = |open: bool| {
            time += 0.03;
            let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1000.0, 600.0));
            let input = egui::RawInput { screen_rect: Some(screen), time: Some(time), predicted_dt: 0.03, ..Default::default() };
            let mut left = 0.0;
            let mut out = ctx.run_ui(input, |ui| {
                ResizePanel::Sidebar.show(ui, open, core.clone(), Frame::NONE, |_| {});
                left = ui.available_rect_before_wrap().left();
            });
            out.textures_delta.clear();
            left
        };
        assert_eq!(taken(false), 0.0);
        let opening: Vec<f32> = (0..10).map(|_| taken(true)).collect();
        let full = opening[9];
        assert!(full >= 200.0, "{opening:?}");
        assert!(opening.iter().any(|&w| w > 0.0 && w < full), "{opening:?}");
        let closing: Vec<f32> = (0..10).map(|_| taken(false)).collect();
        assert!(closing.iter().any(|&w| w > 0.0 && w < full), "{closing:?}");
        assert_eq!(closing[9], 0.0, "{closing:?}");
    }

    #[test]
    fn control_return_sends_the_next_queued_message() {
        let dir = crate::core::tests::TestDir::new();
        let store = crate::store::Store::open(dir.0.clone());
        let lock = store.lock().unwrap();
        let core = Core::new(store, || {});
        core.update(|st| st.settings.claude.enabled = false);
        let project = core.open_project(&dir.0.to_string_lossy());
        let id = core.new_thread(&project, Provider::Claude, "default", None);
        core.edit(&id, |t| t.queue_insert(0, "next".into(), vec![]));
        let mut app = App::new(core, lock, Default::default());
        app.thread = Some(id.clone());
        let ctx = egui::Context::default();
        let event = egui::Event::Key { key: egui::Key::Enter, physical_key: None, pressed: true, repeat: false, modifiers: egui::Modifiers::CTRL };
        let _ = ctx.run_ui(egui::RawInput { events: vec![event], ..Default::default() }, |ui| {
            app.shortcuts(ui);
        });
        let st = app.core.lock();
        assert_eq!(st.thread(&id).unwrap().items.last().unwrap().text, "Claude is turned off in Settings");
    }

    #[test]
    fn a_shortcut_recorded_in_settings_is_saved_and_takes_over() {
        let dir = crate::core::tests::TestDir::new();
        let store = crate::store::Store::open(dir.0.clone());
        let lock = store.lock().unwrap();
        let mut app = App::new(Core::new(store, || {}), lock, Default::default());
        let ctx = egui::Context::default();
        let press = |app: &mut App, key, modifiers| {
            let event = egui::Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers };
            let _ = ctx.run_ui(egui::RawInput { events: vec![event], ..Default::default() }, |ui| {
                app.shortcuts(ui);
            });
        };
        app.show_settings = true;
        app.recording = Some(Action::Sidebar);
        press(&mut app, Key::H, egui::Modifiers::COMMAND);
        assert_eq!(app.recording, None, "leaving the Shortcuts tab disarms the recorder");
        assert!(app.core.lock().settings.shortcuts.is_empty());
        app.settings_tab = settings::SHORTCUTS_TAB;
        app.recording = Some(Action::Sidebar);
        press(&mut app, Key::K, egui::Modifiers::COMMAND);
        assert!(app.rebind_refused.as_ref().unwrap().contains("Command palette"));
        assert_eq!(app.recording, Some(Action::Sidebar));
        press(&mut app, Key::G, egui::Modifiers::COMMAND);
        assert_eq!(app.recording, None);
        assert_eq!(app.core.lock().settings.shortcuts["Sidebar"], "cmd+G");
        app.show_settings = false;
        press(&mut app, Key::B, egui::Modifiers::COMMAND);
        assert!(!app.sidebar_hidden);
        press(&mut app, Key::G, egui::Modifiers::COMMAND);
        assert!(app.sidebar_hidden);
        app.rebind(Action::Sidebar, Keys::default_chord(Action::Sidebar));
        assert!(app.core.lock().settings.shortcuts.is_empty());
    }

    #[test]
    fn dock_badge_counts_unanswered_approvals_of_busy_threads() {
        let mut st = crate::state::State::default();
        let thread = |status, answer| {
            let mut t: crate::state::Thread = serde_json::from_value(serde_json::json!({"id": "t", "name": "n", "project": "p",
                "parent": null, "title": "", "provider": "claude", "model": "default", "effort": null, "status": "Idle",
                "session": null, "depth": 0, "final_text": null, "usage": {"input": 0, "cached": 0, "output": 0, "turns": 0}})).unwrap();
            t.status = status;
            t.items = vec![Item::new(Kind::Approval { request: "r".into(), answer }, "Run"), Item::new(Kind::Approval { request: "q".into(), answer: None }, "Edit")];
            t
        };
        st.threads = vec![thread(Status::WaitingApproval, None), thread(Status::Running, Some(true)), thread(Status::Idle, None)];
        assert_eq!(pending_approvals(&st), 3);
    }

    #[test]
    #[ignore]
    fn benchmark_frame_bookkeeping() {
        let dir = crate::core::tests::TestDir::new();
        let store = crate::store::Store::open(dir.0.clone());
        let lock = store.lock().unwrap();
        let mut app = App::new(Core::new(store, || {}), lock, Default::default());
        let projects: Vec<_> = (0..20).map(|i| {
            let path = dir.0.join(format!("p{i}"));
            std::fs::create_dir_all(&path).unwrap();
            app.core.open_project(&path.to_string_lossy())
        }).collect();
        for i in 0..500 {
            let id = app.core.new_thread(&projects[i % 20], Provider::Claude, "default", None);
            app.core.edit(&id, |t| {
                t.title = format!("Thread number {i} with a reasonably long title");
                t.touched_paths = (0..50).map(|n| format!("src/module_{n}/file.rs")).collect();
                t.items = (0..200).map(|n| Item::new(if n % 2 == 0 { Kind::User } else { Kind::Assistant }, "Some message text ".repeat(10))).collect();
                if i % 50 == 0 { t.status = Status::Running; }
            });
        }
        let ctx = egui::Context::default();
        crate::theme::install(&ctx);
        let time = |f: &mut dyn FnMut()| {
            let mut samples: Vec<u128> = (0..std::env::var("BENCH_N").ok().and_then(|n| n.parse().ok()).unwrap_or(60)).map(|_| { let s = std::time::Instant::now(); f(); s.elapsed().as_micros() }).collect();
            samples.sort_unstable();
            samples[30]
        };
        let sidebar = time(&mut || {
            let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(260.0, 900.0))), ..Default::default() };
            let _ = ctx.run_ui(input, |ui| app.sidebar(ui));
        });
        let summaries = time(&mut || { std::hint::black_box(app.core.lock().threads.iter().map(|t| t.list_entry()).collect::<Vec<_>>()); });
        eprintln!("BENCH summaries {summaries}");
        let pending = time(&mut || { std::hint::black_box(pending_approvals(&app.core.lock())); });
        let watch = time(&mut || { app.watch_agents(true); });
        eprintln!("BENCH 500 threads x 200 items, median us: sidebar frame {sidebar}, pending scan {pending}, watch_agents {watch}");
    }

    #[test]
    fn stay_reachable_defaults_on_and_requires_phone_access() {
        assert!(Settings::default().stay_reachable);
        let old: Settings = serde_json::from_str("{}").unwrap();
        assert!(old.stay_reachable);
        let off: Settings = serde_json::from_str(r#"{"stay_reachable":false}"#).unwrap();
        assert!(!off.stay_reachable);
        assert!(wants_stay_reachable(true, true));
        assert!(!wants_stay_reachable(false, true));
        assert!(!wants_stay_reachable(true, false));
        assert!(!wants_stay_reachable(false, false));
    }

    #[test]
    fn panel_size_range_respects_limits_and_reserves_transcript_space() {
        assert_eq!(panel_size_range(200.0, 560.0, 1200.0, 360.0), 200.0..=560.0);
        assert_eq!(panel_size_range(200.0, 560.0, 500.0, 360.0), 200.0..=200.0);
        assert_eq!(panel_size_range(140.0, 620.0, 240.0, 300.0), 140.0..=140.0);
    }

    #[test]
    fn completion_toasts_are_only_for_threads_outside_the_current_view() {
        let dir = crate::core::tests::TestDir::new();
        let store = crate::store::Store::open(dir.0.clone());
        let lock = store.lock().unwrap();
        let mut app = App::new(Core::new(store, || {}), lock, Default::default());
        app.first_frame = false;
        app.core.update(|st| st.settings.notify = false);
        let project = app.core.open_project(&dir.0.to_string_lossy());
        let current = app.core.new_thread(&project, Provider::Codex, "default", None);
        let other = app.core.new_thread(&project, Provider::Codex, "default", None);
        app.open_thread(project.clone(), current.clone());
        app.seen_going.extend([current, other.clone()]);

        app.watch_agents(false);
        assert_eq!(app.toasts.len(), 1);

        app.open_thread(project, other);
        let ctx = egui::Context::default();
        crate::theme::install(&ctx);
        let _ = ctx.run_ui(Default::default(), |_| app.draw_toasts(&ctx));
        assert!(app.toasts.is_empty());
    }

    #[test]
    fn an_alert_sound_of_your_own_is_copied_checked_and_falls_back_when_gone() {
        let dir = crate::core::tests::TestDir::new();
        let store = crate::store::Store::open(dir.0.join("data"));
        let bytes = std::fs::read("/System/Library/Sounds/Pop.aiff").unwrap();
        let mut settings = Settings::default();
        let normal = PathBuf::from("/System/Library/Sounds/Tink.aiff");
        assert_eq!(sound_path(&settings, store.dir()), normal);

        let good = dir.0.join("campus bell.AIFF");
        std::fs::write(&good, &bytes).unwrap();
        settings.sound_file = import_sound(&store, &good).unwrap();
        settings.sound_name = OWN_SOUND.into();
        let own = store.dir().join("sounds/alert.aiff");
        assert_eq!((sound_path(&settings, store.dir()), sound_label(&settings)), (own.clone(), "campus bell.AIFF"));

        let (text, large, other) = (dir.0.join("broken.mp3"), dir.0.join("large.aiff"), dir.0.join("notes.txt"));
        std::fs::write(&text, "not a sound").unwrap();
        std::fs::write(&large, [bytes.clone(), vec![0; SOUND_BYTES as usize]].concat()).unwrap();
        std::fs::write(&other, &bytes).unwrap();
        for bad in [text, large, other, dir.0.join("gone.wav")] {
            assert_eq!(import_sound(&store, &bad), None, "{}", bad.display());
        }
        assert_eq!(std::fs::read(&own).unwrap(), bytes, "a refused file leaves the old one");

        std::fs::remove_file(own).unwrap();
        assert_eq!(sound_path(&settings, store.dir()), normal);
        settings.sound_name = "../../secret".into();
        assert_eq!(sound_path(&settings, store.dir()), normal);
    }

    fn watched_app(dir: &crate::core::tests::TestDir) -> (App, String) {
        let store = crate::store::Store::open(dir.0.clone());
        let lock = store.lock().unwrap();
        let mut app = App::new(Core::new(store, || {}), lock, Default::default());
        app.first_frame = false;
        app.core.update(|st| st.settings.notify = false);
        let project = app.core.open_project(&dir.0.to_string_lossy());
        (app, project)
    }

    #[test]
    fn a_task_tells_you_once_when_its_workers_and_measurement_are_done() {
        let dir = crate::core::tests::TestDir::new();
        let (mut app, project) = watched_app(&dir);
        let lead = app.core.new_thread(&project, Provider::Claude, "default", None);
        let workers = [(); 2].map(|_| app.core.new_thread(&project, Provider::Codex, "default", Some(&lead)));
        let side = app.core.open_side_chat(&lead).unwrap();
        for id in [&lead, &workers[0], &workers[1], &side] {
            app.core.edit(id, |t| t.status = Status::Running);
        }
        let told = |app: &mut App| {
            app.watch_agents(false);
            std::mem::take(&mut app.toasts).into_iter().map(|t| t.text).collect::<Vec<_>>()
        };
        assert!(told(&mut app).is_empty());
        app.core.edit(&lead, |t| (t.title, t.status, t.harness.awaiting) = ("Lead".into(), Status::Idle, workers.to_vec()));
        app.core.edit(&workers[0], |t| t.status = Status::Idle);
        app.core.edit(&side, |t| t.status = Status::Idle);
        assert!(told(&mut app).is_empty());
        app.core.edit(&workers[1], |t| t.status = Status::Idle);
        assert_eq!(told(&mut app), ["“Lead” finished"]);

        app.core.edit(&lead, |t| t.status = Status::Running);
        assert!(told(&mut app).is_empty());
        app.core.edit(&lead, |t| (t.status, t.harness.measuring) = (Status::Idle, true));
        assert!(told(&mut app).is_empty());
        app.core.edit(&lead, |t| t.harness.measuring = false);
        assert_eq!(told(&mut app), ["“Lead” finished"]);

        app.core.edit(&lead, |t| t.status = Status::Running);
        told(&mut app);
        app.core.edit(&lead, |t| {
            (t.status, t.last_turn_stopped) = (Status::Idle, true);
            t.items.push(Item::new(Kind::Notice, "Stopped"));
        });
        assert_eq!(told(&mut app), ["Stopped “Lead”"]);

        app.core.edit(&lead, |t| (t.status, t.last_turn_stopped) = (Status::Running, false));
        told(&mut app);
        app.core.edit(&lead, |t| {
            t.status = Status::Failed;
            t.items.push(Item::new(Kind::Notice, "The connection closed"));
        });
        assert_eq!(told(&mut app), ["“Lead” stopped with an error"]);

        app.core.edit(&workers[0], |t| (t.title, t.status) = ("Tests".into(), Status::WaitingApproval));
        app.watch_agents(true);
        assert_eq!(app.toasts.last().unwrap().text, "“Tests” needs you");
    }

    #[test]
    fn the_dock_number_adds_unread_answers_to_open_approvals() {
        let dir = crate::core::tests::TestDir::new();
        let (mut app, project) = watched_app(&dir);
        let [first, second, worker] = [(); 3].map(|_| app.core.new_thread(&project, Provider::Claude, "default", None));
        app.core.edit(&worker, |t| t.parent = Some(first.clone()));
        let finish = |app: &App, id: &str| app.core.edit(id, |t| (t.status, t.turn) = (Status::Idle, t.turn + 1));
        assert_eq!(app.watch_agents(false), 0);
        for id in [&first, &second, &worker] {
            finish(&app, id);
        }
        assert_eq!(app.watch_agents(false), 2);

        app.core.mark_seen(&first);
        assert_eq!(app.watch_agents(false), 1, "read on the phone");
        app.core.set_thread(&second, |t| t.muted = true);
        assert_eq!(app.watch_agents(false), 0);
        app.core.set_thread(&second, |t| t.muted = false);
        app.seen_turn.insert(second.clone(), 1);
        assert_eq!(app.watch_agents(false), 0, "read on the Mac");

        finish(&app, &first);
        app.core.edit(&first, |t| t.harness.measuring = true);
        assert_eq!(app.watch_agents(false), 0);
        app.core.edit(&first, |t| t.harness.measuring = false);
        app.core.edit(&second, |t| {
            t.status = Status::WaitingApproval;
            t.items.push(Item::new(Kind::Approval { request: "r".into(), answer: None }, "Run"));
        });
        assert_eq!(app.watch_agents(false), 2);
        app.core.set_thread(&second, |t| t.unread = true);
        assert_eq!(app.watch_agents(false), 2);
    }

    #[test]
    fn a_clicked_notification_opens_its_thread_and_a_deleted_one_changes_nothing() {
        let dir = crate::core::tests::TestDir::new();
        let store = crate::store::Store::open(dir.0.clone());
        let lock = store.lock().unwrap();
        let mut app = App::new(Core::new(store, || {}), lock, Default::default());
        let project = app.core.open_project(&dir.0.to_string_lossy());
        let waiting = app.core.new_thread(&project, Provider::Codex, "default", None);
        let ctx = egui::Context::default();
        app.show_settings = true;
        for clicked in [waiting.clone(), "deleted".into()] {
            ctx.data_mut(|d| d.insert_temp(clicked_notification(), clicked));
            app.open_clicked_notification(&ctx);
            assert_eq!(app.thread.as_deref(), Some(waiting.as_str()));
            assert_eq!(app.project.as_deref(), Some(project.as_str()));
            assert!(!app.show_settings);
        }
    }

    #[test]
    fn the_side_panel_opens_on_the_launcher_and_closing_a_view_picks_a_neighbour() {
        use changes::RightTab;
        let dir = crate::core::tests::TestDir::new();
        let store = crate::store::Store::open(dir.0.clone());
        let lock = store.lock().unwrap();
        let mut app = App::new(Core::new(store, || {}), lock, Default::default());
        let ctx = egui::Context::default();
        crate::theme::install(&ctx);
        let draw = |app: &mut App| {
            let _ = ctx.run_ui(Default::default(), |ui| app.changes_content(ui));
        };

        app.set_panel(true);
        assert!(app.editor.tab == RightTab::Launcher);
        draw(&mut app);
        assert!(["tab-code", "tab-changes", "tab-terminal", "tab-preview", "tab-overview"].iter().all(|hot| app.hot.contains_key(hot)));

        app.toggle_changes();
        assert!(app.show_changes && app.editor.tab == RightTab::Changes);
        draw(&mut app);
        app.editor.tab = RightTab::Overview;
        draw(&mut app);
        app.close_surface(RightTab::Overview);
        assert!(app.editor.tab == RightTab::Changes);
        app.close_surface(RightTab::Changes);
        assert!(app.editor.tab == RightTab::Launcher);
        app.set_panel(false);
        assert!(!app.show_changes);
    }

    #[test]
    fn a_new_thread_starts_with_the_projects_defaults_and_your_own_choice_comes_back() {
        let dir = crate::core::tests::TestDir::new();
        let store = crate::store::Store::open(dir.0.clone());
        let lock = store.lock().unwrap();
        let core = Core::new(store, || {});
        let [plain, set] = ["plain", "set"].map(|name| core.open_project(&dir.0.join(name).to_string_lossy()));
        let choice = (Provider::Codex, "gpt-w".to_string(), "low".to_string());
        core.set_project_overrides(&set, Overrides { model: Some(choice.clone()), worktree: Some(true), ..Default::default() });
        let mut app = App::new(core, lock, Default::default());
        app.select_project(plain.clone());
        app.sync_draft();
        app.model = "mine".into();
        let own = (app.provider, app.model.clone(), app.effort.clone(), app.worktree);

        app.select_project(set.clone());
        app.sync_draft();
        assert_eq!((app.provider, app.model.clone(), app.effort.clone(), app.worktree), (choice.0, choice.1.clone(), choice.2.clone(), true));

        app.model = "picked".into();
        app.sync_draft();
        assert_eq!(app.model, "picked");
        app.new_thread();
        app.sync_draft();
        assert_eq!(app.model, "gpt-w");

        app.worktree = false;
        let other = (choice.0, "gpt-x".to_string(), "low".to_string());
        app.core.set_project_overrides(&set, Overrides { model: Some(other), worktree: Some(true), ..Default::default() });
        app.sync_draft();
        assert_eq!((app.model.as_str(), app.worktree), ("gpt-x", false), "a new model default leaves your Local choice alone");
        app.model = "picked".into();
        let model = app.core.lock().model_override(&set).cloned();
        app.core.set_project_overrides(&set, Overrides { model, ..Default::default() });
        app.sync_draft();
        assert_eq!(app.model, "picked", "a new worktree default leaves your model alone");

        app.select_project(plain.clone());
        app.sync_draft();
        assert_eq!((app.provider, app.model.clone(), app.effort.clone(), app.worktree), own);

        app.core.update(|st| st.settings.separate_copy = true);
        app.sync_draft();
        assert!(!app.worktree, "a folder without Git cannot start in a copy");
        let folder = app.core.lock().project(&plain).unwrap().path.clone();
        std::fs::create_dir_all(format!("{folder}/.git")).unwrap();
        app.sync_draft();
        assert!(!app.worktree, "nor can a repository with no commit");
        std::fs::write(format!("{folder}/.git/packed-refs"), "").unwrap();
        app.sync_draft();
        assert!(app.worktree, "the global default reaches a project with no choice of its own");
        app.pick_copy(false);
        app.sync_draft();
        assert!(!app.worktree, "your pick for this thread stays");
        app.select_project(set.clone());
        app.sync_draft();
        app.select_project(plain.clone());
        app.sync_draft();
        assert!(!app.worktree, "and it is still there when you come back to the project");
        app.new_thread();
        app.sync_draft();
        assert!(app.worktree, "the next thread starts from the default again");
        app.core.set_project_overrides(&plain, Overrides { worktree: Some(false), ..Default::default() });
        app.sync_draft();
        assert!(!app.worktree, "a project's own choice wins");
    }

    #[test]
    fn panel_shortcuts_reveal_panels_hidden_by_agents_overview() {
        let dir = crate::core::tests::TestDir::new();
        let store = crate::store::Store::open(dir.0.clone());
        let lock = store.lock().unwrap();
        let mut app = App::new(Core::new(store, || {}), lock, Default::default());
        app.show_terminal = true;
        app.show_changes = true;

        app.show_agents = true;
        app.toggle_terminal();
        assert!(!app.show_agents && app.show_terminal);
        app.toggle_terminal();
        assert!(!app.show_terminal);

        app.show_agents = true;
        app.toggle_changes();
        assert!(!app.show_agents && app.show_changes);
        app.toggle_changes();
        assert!(!app.show_changes);
        app.show_settings = true;
        app.toggle_changes();
        assert!(app.show_changes && !app.show_settings);
        app.show_settings = true;
        app.new_thread();
        assert!(app.composing && !app.show_settings);
    }

    #[test]
    fn disabled_provider_keeps_the_draft_and_images() {
        let dir = crate::core::tests::TestDir::new();
        let store = crate::store::Store::open(dir.0.clone());
        let lock = store.lock().unwrap();
        let mut app = App::new(Core::new(store, || {}), lock, Default::default());
        let project = app.core.open_project(&dir.0.to_string_lossy());
        app.select_project(project.clone());
        app.sync_draft();
        app.provider = Provider::Codex;
        app.core.update(|st| st.settings.codex.enabled = false);
        app.draft = "keep me".into();
        composer::add_image(&project, "screen.png".into());
        app.send();
        let images = composer::take_images(Some(&project));
        assert_eq!(app.draft, "keep me");
        assert_eq!(images, [PathBuf::from("screen.png")]);
        assert!(app.thread.is_none());
        let id = app.core.new_thread(&project, Provider::Codex, "default", None);
        app.open_thread(project, id);
        app.sync_draft();
        app.draft = "keep this too".into();
        app.steer();
        assert_eq!(app.draft, "keep this too");
    }

    #[test]
    fn parallel_drafts_keep_pasted_content_private() {
        let dir = crate::core::tests::TestDir::new();
        let store = crate::store::Store::open(dir.0.clone());
        let lock = store.lock().unwrap();
        let mut app = App::new(Core::new(store, || {}), lock, Default::default());
        let project = app.core.open_project(&dir.0.to_string_lossy());
        let first = app.core.new_thread(&project, Provider::Codex, "default", None);
        let second = app.core.new_thread(&project, Provider::Codex, "default", None);
        for id in [&first, &second] {
            app.core.edit(id, |t| t.status = Status::Running);
        }
        let chip = "[Pasted 50 lines]";
        app.open_thread(project.clone(), first.clone());
        app.sync_draft();
        app.draft = chip.into();
        app.pastes.insert(chip.into(), "private".into());
        app.open_thread(project.clone(), second.clone());
        app.sync_draft();
        app.draft = chip.into();
        app.send();
        assert_eq!(app.core.lock().thread(&second).unwrap().queue, [chip]);
        app.open_thread(project, first.clone());
        app.send();
        assert_eq!(app.core.lock().thread(&first).unwrap().queue, ["private"]);
    }

    fn key(modifiers: egui::Modifiers) -> egui::Event {
        egui::Event::Key { key: Key::Enter, physical_key: None, pressed: true, repeat: false, modifiers }
    }

    #[test]
    fn the_send_key_and_mid_turn_settings_decide_what_return_does() {
        let dir = crate::core::tests::TestDir::new();
        let store = crate::store::Store::open(dir.0.clone());
        let lock = store.lock().unwrap();
        let mut app = App::new(Core::new(store, || {}), lock, Default::default());
        let project = app.core.open_project(&dir.0.to_string_lossy());
        let id = app.core.new_thread(&project, Provider::Codex, "default", None);
        app.core.edit(&id, |t| t.status = Status::Running);
        app.open_thread(project, id.clone());
        let ctx = egui::Context::default();
        crate::theme::install(&ctx);
        let press = |app: &mut App, event: Option<egui::Event>| {
            let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(900.0, 600.0));
            let input = egui::RawInput { screen_rect: Some(screen), events: event.into_iter().collect(), ..Default::default() };
            let thread = app.core.lock().thread(&id).cloned();
            let _ = ctx.run_ui(input, |ui| {
                app.shortcuts(ui);
                app.composer(ui, thread.as_ref(), false);
            });
        };
        // With no Codex server a steer fails without spawning anything: it stays in the transcript and then queues.
        let send = |app: &mut App, text: &str, modifiers: egui::Modifiers| {
            let before = app.core.lock().thread(&id).unwrap().items.len();
            app.draft = text.into();
            press(app, Some(key(modifiers)));
            let steered = app.core.lock().thread(&id).unwrap().items.len() > before;
            let waited = Instant::now();
            while !app.core.lock().thread(&id).unwrap().queue.iter().any(|queued| queued == text) {
                assert!(waited.elapsed() < Duration::from_secs(5), "{text} was neither queued nor steered");
                std::thread::sleep(Duration::from_millis(5));
            }
            assert_eq!(app.draft, "");
            steered
        };
        app.sync_draft();
        press(&mut app, None);
        let (plain, command) = (egui::Modifiers::NONE, egui::Modifiers::COMMAND);
        assert!(!send(&mut app, "queue, return", plain));
        assert!(send(&mut app, "queue, command return", command));

        app.core.update(|st| st.settings.steer_mid_turn = true);
        assert!(!send(&mut app, "steer, return", plain));
        assert!(send(&mut app, "steer, command return", command));

        app.core.update(|st| st.settings.send_on_enter = true);
        assert!(send(&mut app, "enter sends and steers, return", plain));
        assert!(!send(&mut app, "enter sends and steers, command return", command));

        app.core.update(|st| st.settings.steer_mid_turn = false);
        assert!(!send(&mut app, "enter sends and queues, return", plain));
        assert!(send(&mut app, "enter sends and queues, command return", command));

        let queued = app.core.lock().thread(&id).unwrap().queue.len();
        app.draft = "new line".into();
        press(&mut app, Some(key(egui::Modifiers::SHIFT)));
        assert!(app.draft.contains('\n') && app.core.lock().thread(&id).unwrap().queue.len() == queued, "{:?}", app.draft);

        app.draft = "composing".into();
        press(&mut app, Some(egui::Event::Ime(egui::ImeEvent::Preedit { text: "ni".into(), active_range_chars: None })));
        press(&mut app, Some(key(plain)));
        assert_eq!(app.core.lock().thread(&id).unwrap().queue.len(), queued);
    }

    #[test]
    fn alerts_follow_their_own_switch_and_mutes_cover_workers() {
        let mut settings = Settings::default();
        assert!([Status::Idle, Status::Failed, Status::WaitingApproval].into_iter().all(|s| alerts_on(&settings, s)));
        settings.notify_failed = false;
        assert!(!alerts_on(&settings, Status::Failed) && alerts_on(&settings, Status::Idle));
        settings.notify = false;
        assert!(!alerts_on(&settings, Status::WaitingApproval));

        let dir = crate::core::tests::TestDir::new();
        let core = Core::new(crate::store::Store::open(dir.0.clone()), || {});
        let project = core.open_project(&dir.0.to_string_lossy());
        let lead = core.new_thread(&project, Provider::Claude, "default", None);
        let worker = core.new_thread(&project, Provider::Codex, "default", None);
        core.edit(&worker, |t| t.parent = Some(lead.clone()));
        let muted = || {
            let st = core.lock();
            st.muted(st.thread(&worker).unwrap())
        };
        assert!(!muted());
        core.set_thread(&lead, |t| t.muted = true);
        assert!(muted());
        core.set_thread(&lead, |t| t.muted = false);
        core.set_project_muted(&project, true);
        assert!(muted());
    }

    #[test]
    fn command_enter_does_not_send_from_another_editor() {
        let dir = crate::core::tests::TestDir::new();
        let store = crate::store::Store::open(dir.0.clone());
        let lock = store.lock().unwrap();
        let mut app = App::new(Core::new(store, || {}), lock, Default::default());
        let project = app.core.open_project(&dir.0.to_string_lossy());
        let id = app.core.new_thread(&project, Provider::Codex, "default", None);
        app.open_thread(project, id.clone());
        app.sync_draft();
        app.draft = "unfinished".into();
        app.core.edit(&id, |t| t.status = Status::Stopping);
        let ctx = egui::Context::default();
        let _ = ctx.run_ui(Default::default(), |ui| {
            ui.text_edit_singleline(&mut app.commit_msg).request_focus();
        });
        let enter = egui::Event::Key {
            key: Key::Enter, physical_key: None, pressed: true, repeat: false, modifiers: egui::Modifiers::COMMAND,
        };
        let _ = ctx.run_ui(egui::RawInput { events: vec![enter], ..Default::default() }, |ui| {
            app.shortcuts(ui);
        });
        assert_eq!(app.draft, "unfinished");
        assert!(app.core.lock().thread(&id).unwrap().queue.is_empty());
    }

    #[test]
    fn quitting_asks_first_only_while_agents_work() {
        let dir = crate::core::tests::TestDir::new();
        let (mut app, project) = watched_app(&dir);
        let leads = [(); 2].map(|_| app.core.new_thread(&project, Provider::Claude, "default", None));
        let worker = app.core.new_thread(&project, Provider::Codex, "default", Some(&leads[0]));
        let ctx = egui::Context::default();
        crate::theme::install(&ctx);
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(900.0, 700.0));
        let key = |key, modifiers| egui::Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers };
        let frame = |app: &mut App, events: Vec<egui::Event>| {
            let input = egui::RawInput { screen_rect: Some(screen), events, ..Default::default() };
            let out = ctx.run_ui(input, |ui| {
                app.check_quit_shortcut(ui.ctx());
                app.leave_dialog(ui.ctx());
            });
            out.shapes.iter().filter_map(|s| if let egui::Shape::Text(t) = &s.shape { Some(t.galley.text().to_string()) } else { None }).collect::<Vec<_>>()
        };
        let set = |app: &App, id: &str, status| app.core.edit(id, |t| t.status = status);
        let open = |app: &mut App, how| {
            app.ask_to_leave(&ctx, how);
            frame(app, vec![]);
            frame(app, vec![])
        };
        let none = egui::Modifiers::NONE;

        set(&app, &leads[0], Status::Running);
        set(&app, &worker, Status::Running);
        let words = open(&mut app, Leaving::Quit);
        assert!(words.iter().any(|w| w == "1 agent is still working") && words.iter().any(|w| w == "It’ll stop if you quit."), "{words:?}");
        set(&app, &leads[1], Status::WaitingApproval);
        assert!(frame(&mut app, vec![]).iter().any(|w| w == "2 agents are still working"));
        app.core.send_later(&leads[0], "and the docs", vec![], crate::core::unix_now() + 600, None).unwrap();
        assert!(frame(&mut app, vec![]).iter().any(|w| w == "1 message is waiting to be sent."));
        for stay in [Key::Enter, Key::Escape] {
            open(&mut app, Leaving::Quit);
            frame(&mut app, vec![key(stay, none)]);
            assert!(app.leaving.is_none() && !app.quitting, "{stay:?}");
        }

        let words = open(&mut app, Leaving::Restart("/tmp/new.app".into()));
        assert!(words.iter().any(|w| w == "Restart") && app.restart.lock().unwrap().is_none(), "{words:?}");
        for id in [&leads[0], &leads[1], &worker] {
            set(&app, id, Status::Idle);
        }
        frame(&mut app, vec![]);
        assert!(app.leaving.is_none() && !app.quitting);

        set(&app, &worker, Status::Running);
        open(&mut app, Leaving::Quit);
        let command = egui::Modifiers { command: true, mac_cmd: cfg!(target_os = "macos"), ctrl: !cfg!(target_os = "macos"), ..none };
        let release = egui::Event::Key { key: Key::Q, physical_key: None, pressed: false, repeat: false, modifiers: command };
        frame(&mut app, vec![key(Key::Q, command), release, key(Key::Q, command)]);
        assert!(app.quitting);

        app.quitting = false;
        set(&app, &worker, Status::Idle);
        app.ask_to_leave(&ctx, Leaving::Restart("/tmp/new.app".into()));
        assert!(app.quitting && app.restart.lock().unwrap().is_some());
    }

    #[test]
    fn quit_shortcut_requires_a_quick_second_press_or_a_continuous_hold() {
        let now = Instant::now();
        let mut quit = QuitShortcut::default();
        assert!(!quit.press(now, 0));
        assert_eq!(quit.hold_remaining(now, true), None);
        assert!(!quit.press(now, 1));
        assert_eq!(quit.hold_remaining(now, true), Some(Duration::from_millis(1_200)));
        assert_eq!(quit.hold_remaining(now + Duration::from_millis(200), false), None);
        assert_eq!(quit.hold_remaining(now + Duration::from_secs(2), true), None);
        assert!(quit.press(now + Duration::from_millis(500), 1));

        let mut quit = QuitShortcut::default();
        assert!(!quit.press(now, 1));
        let later = now + Duration::from_millis(501);
        assert!(!quit.press(later, 1));
        assert_eq!(quit.hold_remaining(later + Duration::from_millis(1_199), true), Some(Duration::from_millis(1)));
        assert_eq!(quit.hold_remaining(later + Duration::from_millis(1_200), true), Some(Duration::ZERO));
        assert!(QuitShortcut::default().press(now, 2));
    }

    #[test]
    fn escape_has_to_check_text_focus_before_egui_processes_input() {
        let ctx = egui::Context::default();
        let id = egui::Id::new("focused-text");
        let mut text = String::new();
        let _ = ctx.run_ui(Default::default(), |ui| {
            ui.add(egui::TextEdit::singleline(&mut text).id(id)).request_focus();
        });
        let escape = |repeat| egui::Event::Key {
            key: Key::Escape,
            physical_key: None,
            pressed: true,
            repeat,
            modifiers: egui::Modifiers::NONE,
        };
        assert!(first_escape(&escape(false)));
        assert!(!first_escape(&escape(true)));
        assert_eq!(focused_text_edit(&ctx), Some(id));
        let _ = ctx.run_ui(egui::RawInput { events: vec![escape(false)], ..Default::default() }, |_| {});
        assert_eq!(focused_text_edit(&ctx), None);
    }

    #[test]
    fn the_last_thread_stays_up_while_the_next_one_loads() {
        let dir = crate::core::tests::TestDir::new();
        let store = crate::store::Store::open(dir.0.clone());
        let lock = store.lock().unwrap();
        let mut app = App::new(Core::new(store, || {}), lock, Default::default());
        let project = app.core.open_project(&dir.0.to_string_lossy());
        let [first, second] = [(); 2].map(|_| app.core.new_thread(&project, Provider::Claude, "default", None));
        let loaded = |app: &App, on: bool| app.core.update(|st| st.thread_mut(&second).unwrap().loaded = on);
        let ctx = egui::Context::default();

        app.open_thread(project.clone(), first.clone());
        app.hold_view(&ctx);
        loaded(&app, false);
        app.transcript_loads.insert(second.clone(), Default::default());
        app.open_thread(project.clone(), second.clone());
        app.hold_view(&ctx);
        assert_eq!((app.thread.as_ref(), app.picked_thread()), (Some(&first), Some(second.as_str())));
        loaded(&app, true);
        app.hold_view(&ctx);
        assert_eq!((app.thread.as_ref(), app.opening.is_none()), (Some(&second), true));

        app.open_thread(project.clone(), first.clone());
        app.hold_view(&ctx);
        loaded(&app, false);
        app.open_thread(project, second.clone());
        app.hold_view(&ctx);
        app.opening.as_mut().unwrap().at -= OPENING_HOLD;
        app.hold_view(&ctx);
        assert_eq!(app.thread.as_ref(), Some(&second), "a slow transcript opens on its loading line");
    }

    /// An app showing `first`, with `second` picked and its transcript still being read.
    fn held_switch(dir: &crate::core::tests::TestDir, ctx: &egui::Context) -> (App, String, [String; 2]) {
        let store = crate::store::Store::open(dir.0.clone());
        let lock = store.lock().unwrap();
        let mut app = App::new(Core::new(store, || {}), lock, Default::default());
        let project = app.core.open_project(&dir.0.to_string_lossy());
        let [first, second] = [(); 2].map(|_| app.core.new_thread(&project, Provider::Claude, "default", None));
        app.open_thread(project.clone(), first.clone());
        app.hold_view(ctx);
        app.core.update(|st| st.thread_mut(&second).unwrap().loaded = false);
        app.transcript_loads.insert(second.clone(), Default::default());
        app.open_thread(project.clone(), second.clone());
        app.hold_view(ctx);
        assert_eq!((app.thread.as_ref(), app.opening.is_some()), (Some(&first), true));
        (app, project, [first, second])
    }

    #[test]
    fn going_back_to_the_shown_thread_cancels_a_held_switch() {
        let ctx = egui::Context::default();
        for cycled in [false, true] {
            let dir = crate::core::tests::TestDir::new();
            let (mut app, project, [first, second]) = held_switch(&dir, &ctx);
            if cycled {
                let _ = ctx.run_ui(Default::default(), |ui| app.cycle_thread(ui, false));
            } else {
                app.open_thread(project, first.clone());
            }
            app.hold_view(&ctx);
            app.core.update(|st| st.thread_mut(&second).unwrap().loaded = true);
            app.hold_view(&ctx);
            assert_eq!(app.thread.as_ref(), Some(&first), "cycled: {cycled}");
        }
    }

    #[test]
    fn a_thread_deleted_while_it_loads_never_opens() {
        let ctx = egui::Context::default();
        let dir = crate::core::tests::TestDir::new();
        let (mut app, _, [first, second]) = held_switch(&dir, &ctx);
        app.core.update(|st| st.threads.retain(|t| t.id != second));
        app.hold_view(&ctx);
        assert_eq!((app.thread.as_ref(), app.opening.is_none()), (Some(&first), true));
    }

    #[test]
    fn a_side_chat_opens_together_with_the_thread_it_belongs_to() {
        let ctx = egui::Context::default();
        let dir = crate::core::tests::TestDir::new();
        let (mut app, project, [first, second]) = held_switch(&dir, &ctx);
        let side = app.core.open_side_chat(&second).unwrap();
        app.core.update(|st| st.thread_mut(&second).unwrap().loaded = false);
        app.open_thread(project, side);
        app.hold_view(&ctx);
        assert_eq!(app.thread.as_ref(), Some(&first));
        assert!(!app.show_changes && !app.side_focus_composer);
        app.core.update(|st| st.thread_mut(&second).unwrap().loaded = true);
        app.hold_view(&ctx);
        assert_eq!(app.thread.as_ref(), Some(&second));
        assert!(app.show_changes && app.side_focus_composer && app.editor.tab == changes::RightTab::SideChat);
    }

    #[test]
    fn overlays_fade_after_a_click_with_no_further_input() {
        let dir = crate::core::tests::TestDir::new();
        let store = crate::store::Store::open(dir.0.clone());
        let lock = store.lock().unwrap();
        let mut app = App::new(Core::new(store, || {}), lock, Default::default());
        let ctx = egui::Context::default();
        crate::theme::install(&ctx);
        let mut time = 0.0;
        let mut frame = |app: &mut App, events: Vec<egui::Event>| {
            time += 0.03;
            let screen = Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1200.0, 900.0)));
            let input = egui::RawInput { screen_rect: screen, time: Some(time), predicted_dt: 0.03, events, ..Default::default() };
            let mut out = ctx.run_ui(input, |ui| {
                app.shortcuts_overlay(ui.ctx());
                app.palette_ui(ui.ctx());
            });
            out.textures_delta.clear();
            out.viewport_output[&egui::ViewportId::ROOT].repaint_delay
        };
        let corner = egui::pos2(5.0, 5.0);
        let press = |pressed| egui::Event::PointerButton { pos: corner, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
        let enter = egui::Event::Key { key: Key::Enter, physical_key: None, pressed: true, repeat: false, modifiers: Default::default() };
        for (case, closing) in [("shortcuts", vec![vec![egui::Event::PointerMoved(corner)], vec![press(true)], vec![press(false)]]), ("palette", vec![vec![enter]])] {
            (app.show_shortcuts, app.palette) = (case == "shortcuts", (case == "palette").then(|| palette::Palette::new(palette::Mode::Commands)));
            for _ in 0..12 {
                frame(&mut app, vec![]);
            }
            let mut delay = Duration::MAX;
            for events in closing {
                delay = frame(&mut app, events);
            }
            (app.palette_leaving, app.palette) = (app.palette_leaving.take(), None);
            let mut frames = 0;
            while delay < Duration::from_millis(50) && frames < 30 {
                delay = frame(&mut app, vec![]);
                frames += 1;
            }
            assert!(!app.show_shortcuts && frames >= 4, "{case}: {frames} frames");
            assert_eq!(presence(&ctx, egui::Id::new(if case == "palette" { "palette" } else { "shortcuts-overlay" }), false), 0.0, "{case}");
        }
    }

    #[test]
    fn leaving_the_palette_for_another_place_still_fades_it() {
        let dir = crate::core::tests::TestDir::new();
        let store = crate::store::Store::open(dir.0.clone());
        let lock = store.lock().unwrap();
        let mut app = App::new(Core::new(store, || {}), lock, Default::default());
        let ctx = egui::Context::default();
        app.palette = Some(palette::Palette::new(palette::Mode::Commands));
        app.open_project();
        assert!(app.palette.is_none() && app.palette_leaving.take().is_some(), "open project");
        app.palette = Some(palette::Palette::new(palette::Mode::Commands));
        let modifiers = egui::Modifiers::COMMAND | egui::Modifiers::SHIFT;
        let key = egui::Event::Key { key: Key::A, physical_key: None, pressed: true, repeat: false, modifiers };
        let _ = ctx.run_ui(egui::RawInput { events: vec![key], modifiers, ..Default::default() }, |ui| { app.shortcuts(ui); });
        assert!(app.show_agents && app.palette_leaving.is_some(), "agents");
    }

    #[test]
    fn shortcuts_overlay_shows_two_columns_and_custom_bindings() {
        let dir = crate::core::tests::TestDir::new();
        let store = crate::store::Store::open(dir.0.clone());
        let lock = store.lock().unwrap();
        let mut app = App::new(Core::new(store, || {}), lock, Default::default());
        app.rebind(Action::NewThread, keys::chord(egui::Modifiers::COMMAND | egui::Modifiers::SHIFT, Key::N));
        app.show_shortcuts = true;
        let ctx = egui::Context::default();
        crate::theme::install(&ctx);
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1200.0, 900.0));
        let mut out = Default::default();
        for step in 0..8 {
            out = ctx.run_ui(egui::RawInput { screen_rect: Some(screen), time: Some(step as f64 * 0.1), ..Default::default() }, |ui| {
                app.shortcuts_overlay(ui.ctx());
            });
            out.textures_delta.clear();
        }
        let texts: Vec<_> = out.shapes.iter().filter_map(|s| match &s.shape {
            egui::Shape::Text(t) => Some((t.galley.text().to_string(), t.pos, s.clip_rect)),
            _ => None,
        }).collect();
        let pos_of = |text: &str| {
            texts
                .iter()
                .find_map(|(t, pos, _)| (t == text).then_some(*pos))
                .unwrap_or_else(|| panic!("missing text {text:?} in {texts:?}"))
        };
        pos_of("Shortcuts");
        pos_of("Change them in Settings");
        pos_of("Hold or press twice to quit");
        pos_of("Close overlay or settings, or stop the running turn");
        let threads = pos_of("Threads");
        let window = pos_of("Window");
        let in_thread = pos_of("In a thread");
        assert!(in_thread.x > threads.x + 200.0);
        assert!(window.y > threads.y);
        assert!((threads.y - in_thread.y).abs() < 4.0);
        let new_thread_y = pos_of("New thread").y;
        assert!(out.shapes.iter().any(|s| match &s.shape {
            egui::Shape::Text(t) => t.galley.text() == "⇧" && (t.pos.y - new_thread_y).abs() < 12.0,
            _ => false,
        }));
    }
}
