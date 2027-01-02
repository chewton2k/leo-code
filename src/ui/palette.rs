use super::keys::Action;
use super::*;
use crate::search::{self, Hit};
use egui::Modifiers as M;
use std::sync::atomic::{AtomicBool, Ordering};

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Mode {
    Commands,
    Threads,
    Files,
    Symbols,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Group {
    NeedsYou,
    Pulls,
    Issues,
    Threads,
    Chats,
    Files,
    Actions,
    Start,
    Results,
}

impl Group {
    fn heading(self) -> Option<&'static str> {
        match self {
            Self::NeedsYou => Some("Needs you"),
            Self::Pulls => Some("Pull requests"),
            Self::Issues => Some("Issues"),
            Self::Threads => Some("Threads"),
            Self::Chats => Some(IN_CHATS),
            Self::Files => Some("Files"),
            Self::Actions => Some("Actions"),
            Self::Start => Some("Start"),
            Self::Results => None,
        }
    }
}

#[derive(Clone)]
enum EntryIcon {
    Glyph(&'static str),
    Mark(&'static str, Color32),
    Thread { face: (String, String), provider: Provider, captain: bool },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum EntryStatus {
    Approval,
    Failed,
    Working,
    Word(&'static str, Color32),
}

impl EntryStatus {
    fn display(self) -> (&'static str, Color32) {
        match self {
            Self::Approval => ("Approval", p().warn),
            Self::Failed => ("Failed", p().bad),
            Self::Working => ("Working", p().running),
            Self::Word(word, color) => (word, color),
        }
    }
}

#[derive(Clone)]
struct Entry {
    cmd: Cmd,
    group: Group,
    icon: EntryIcon,
    status: Option<EntryStatus>,
    label: String,
    detail: String,
    shortcut: Option<Action>,
    acts: Vec<(&'static str, Cmd)>,
}

impl Entry {
    fn offers(&self) -> bool {
        self.acts.len() > 1
    }

    fn meta(&self) -> Vec<(String, Color32)> {
        let word = self.status.map(|status| status.display()).map(|(word, color)| (word.to_string(), color));
        let detail = (!self.detail.is_empty()).then(|| (self.detail.clone(), p().faint));
        let parts = if matches!(self.status, Some(EntryStatus::Word(..))) { [detail, word] } else { [word, detail] };
        parts.into_iter().flatten().collect()
    }
}

enum DisplayRow {
    Heading(&'static str),
    Searching,
    Item(usize),
}

const PALETTE_TOP: f32 = 96.0;
const PALETTE_REST: f32 = 164.0;
const ROW_H: f32 = 36.0;
const HEADER_H: f32 = 24.0;
const ACTS_H: f32 = 42.0;
const FILE_ROWS: usize = 6;
const CHAT_ROWS: usize = 8;
const CHAT_H: f32 = 52.0;
const IN_CHATS: &str = "In chats";
const ASK_CHARS: usize = 60;
const SETTLE: f64 = 0.35;

pub(super) struct Palette {
    pub mode: Mode,
    query: String,
    sel: usize,
    root: Option<String>,
    changed: Instant,
    job: Option<(Instant, Job<Vec<Entry>>)>,
    results: Option<Vec<Entry>>,
    files: Option<Box<Palette>>,
    reads: u64,
    shifted: f64,
    chats: Option<Chats>,
    expanded: bool,
}

struct Chats {
    query: String,
    asked: Instant,
    stop: Arc<AtomicBool>,
    job: Option<Job<Vec<Hit>>>,
    hits: Option<Vec<Hit>>,
    all: bool,
}

impl Drop for Chats {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

#[derive(Clone)]
struct ChatHit {
    project: String,
    thread: String,
    item: String,
    query: String,
    line: [String; 3],
    when: String,
    note: String,
}

impl Palette {
    pub fn new(mode: Mode) -> Self {
        let files = (mode == Mode::Commands).then(|| Box::new(Palette::new(Mode::Files)));
        Self { mode, query: String::new(), sel: 0, root: None, changed: Instant::now(), job: None, results: None, files, reads: 0, shifted: f64::NEG_INFINITY, chats: None, expanded: false }
    }

    fn look_in_chats(&mut self, ctx: &egui::Context, core: &Arc<Core>) -> bool {
        let query = self.query.trim();
        if self.mode != Mode::Commands || query.chars().count() < search::LEAST {
            self.chats = None;
            return false;
        }
        if self.chats.as_ref().is_none_or(|chats| chats.query != query) {
            self.chats = Some(Chats { query: query.to_owned(), asked: Instant::now(), stop: Arc::default(), job: None, hits: None, all: false });
        }
        let Some(chats) = self.chats.as_mut().filter(|chats| chats.hits.is_none()) else { return false };
        if let Some(job) = &chats.job {
            chats.hits = job.lock().unwrap_or_else(|e| e.into_inner()).take();
            return chats.hits.is_some();
        }
        let delay = Duration::from_millis(120).saturating_sub(chats.asked.elapsed());
        if delay.is_zero() {
            let (core, query, stop) = (core.clone(), chats.query.clone(), chats.stop.clone());
            chats.job = Some(spawn_job(ctx, move || {
                let scope = search::Scope {
                    allowed: |st, t| st.place(t).is_some_and(|(_, closed)| !closed),
                    mask: None,
                    stop: &|| stop.load(Ordering::Relaxed),
                };
                search::chats(&core, &query, &scope)
            }));
        } else {
            ctx.request_repaint_after(delay);
        }
        false
    }

    fn search(&mut self, ctx: &egui::Context, root: Option<String>, edited: bool) -> &'static str {
        if edited || self.root != root {
            self.root = root;
            self.changed = Instant::now();
            self.results = None;
            self.sel = 0;
        }
        let Some(root) = &self.root else { return "Open a project or wait for its worktree" };
        if self.query.trim().is_empty() && self.mode == Mode::Symbols {
            return "Type a symbol name to find its definition";
        }
        if self.results.is_some() {
            return "No matches";
        }
        if let Some((started, job)) = &self.job {
            let Some(rows) = job.lock().unwrap().take() else { return "Searching…" };
            let current = *started == self.changed;
            self.job = None;
            if current {
                self.results = Some(rows);
                return "No matches";
            }
        }
        let delay = Duration::from_millis(120).saturating_sub(self.changed.elapsed());
        if delay.is_zero() {
            let (mode, root, query) = (self.mode, root.clone(), self.query.trim().to_owned());
            self.job = Some((self.changed, spawn_job(ctx, move || references(mode, &root, &query))));
        } else {
            ctx.request_repaint_after(delay);
        }
        "Searching…"
    }

    fn file_rows(&self, opens: bool) -> Vec<Entry> {
        let query = self.query.trim();
        let Some(files) = self.files.as_ref().filter(|_| !query.is_empty()) else { return vec![] };
        match &files.results {
            Some(found) => found.iter().take(FILE_ROWS).cloned().map(|found| if opens { file_entry(found) } else { Entry { group: Group::Files, ..found } }).collect(),
            None => self.results.iter().flatten()
                .filter(|e| e.group == Group::Files && subsequence(&format!("{}/{}", e.detail, e.label), query))
                .cloned().collect(),
        }
    }
}

fn file_entry(found: Entry) -> Entry {
    let path = if found.detail.is_empty() { found.label.clone() } else { format!("{}/{}", found.detail, found.label) };
    let open = Cmd::OpenFile(path);
    Entry { group: Group::Files, acts: vec![("Open", open.clone()), ("Add to message", found.cmd)], cmd: open, ..found }
}

fn short_ask(item: &Item) -> Option<String> {
    if !item.diff.is_empty() {
        return None;
    }
    let ask = match (item.text.as_str(), item.detail.as_str()) {
        ("Run a command", command) if !command.is_empty() => format!("Run {command}"),
        (text, "") => text.to_string(),
        (text, detail) => format!("{text}: {detail}"),
    };
    (ask.len() <= ASK_CHARS && ask.chars().all(|c| c == ' ' || c.is_ascii_graphic())).then_some(ask)
}

fn references(mode: Mode, root: &str, query: &str) -> Vec<Entry> {
    if mode == Mode::Files {
        let files = crate::graph::every_file(root);
        return composer::matching_files(&files, &query.to_lowercase(), 32)
            .map(|path| {
                let (dir, file) = path.rsplit_once('/').unwrap_or(("", path));
                Entry {
                    cmd: Cmd::Insert(composer::file_reference(path)),
                    group: Group::Results,
                    icon: EntryIcon::Glyph(icon::FILE),
                    status: None,
                    label: file.into(),
                    detail: dir.into(),
                    shortcut: None,
                    acts: vec![],
                }
            })
            .collect();
    }
    crate::graph::symbols(root, query, 32).into_iter().map(|s| {
        let text = format!("{}({} at line {}) ", composer::file_reference(&s.path), s.name, s.line);
        Entry {
            cmd: Cmd::Insert(text),
            group: Group::Results,
            icon: EntryIcon::Glyph(icon::CODE),
            status: None,
            label: s.name,
            detail: format!("{}:{}", s.path, s.line),
            shortcut: None,
            acts: vec![],
        }
    }).collect()
}

#[derive(Clone)]
enum Cmd {
    Search(Mode),
    Insert(String),
    Thread(String, String),
    RemoteThread(String, String),
    NewThread,
    AskWithout,
    SendLater,
    OpenProject,
    Settings,
    Changes,
    CodeEditor,
    CodeWorkspace,
    FindInFiles,
    Terminal,
    Details,
    Waiting,
    Agents,
    Page(Overview),
    Schedules,
    Prompt(bool),
    Pull(String, pr_helper::PullAct),
    Issue(String),
    StartIssue(crate::github::Entry),
    OpenFile(String),
    Answer { thread: String, item: String, allow: bool },
    Draft(String),
    Chat(Box<ChatHit>),
    MoreChats,
}

fn entry_icon(ui: &mut Ui, icon: &EntryIcon) {
    match icon {
        EntryIcon::Thread { face, provider, captain } => {
            if *captain && sprites::has(&face.0) {
                let (slot, resp) = ui.allocate_exact_size(egui::vec2(28.0, 20.0), Sense::hover());
                let rect = egui::Rect::from_min_size(slot.left_top() + egui::vec2(0.0, 1.0), egui::Vec2::splat(18.0));
                sprites::paint(ui, rect, &face.0, sprites::Pose::Still);
                resp.on_hover_text(format!("{} · Captain", face.1));
            } else {
                agent_mark(ui, face, *provider, None);
            }
        }
        EntryIcon::Glyph(glyph) => {
            ui.add_sized([28.0, 20.0], egui::Label::new(ico(glyph).size(15.0).color(p().muted)));
        }
        EntryIcon::Mark(glyph, color) => {
            ui.add_sized([28.0, 20.0], egui::Label::new(ico(glyph).size(15.0).color(*color)));
        }
    }
}

fn chat_row(ui: &mut Ui, entry: &Entry, hit: &ChatHit, selected: bool) -> egui::Response {
    let said = hit.line.concat();
    let name = [entry.label.as_str(), &said, &hit.when, &hit.note].into_iter().filter(|part| !part.is_empty()).collect::<Vec<_>>().join(", ");
    let response = row_of(ui, CHAT_H, &name, selected, 0.0, |ui| entry_icon(ui, &entry.icon));
    let area = response.rect.shrink2(egui::vec2(8.0, 0.0));
    let (upper, lower) = (area.center().y - 10.0, area.center().y + 10.0);
    let small = egui::FontId::proportional(12.0);
    let left = area.left() + 36.0;
    let mut right = area.right();
    for (words, y) in [(&hit.when, upper), (&hit.note, lower)] {
        let side = ui.painter().text(egui::pos2(area.right(), y), egui::Align2::RIGHT_CENTER, words, small.clone(), p().faint);
        right = right.min(side.left());
    }
    let room = (right - 12.0 - left).max(0.0);
    let place = |mut job: egui::text::LayoutJob, y: f32| {
        job.wrap = egui::text::TextWrapping::truncate_at_width(room);
        let galley = ui.painter().layout_job(job);
        ui.painter().galley(egui::pos2(left, y - galley.size().y / 2.0), galley, p().text);
    };
    place(egui::text::LayoutJob::simple_singleline(entry.label.clone(), egui::TextStyle::Body.resolve(ui.style()), p().text), upper);
    let mut line = egui::text::LayoutJob::default();
    for (part, font, color) in [(0, egui::FontId::proportional(13.0), p().faint), (1, strong(13.0), p().text), (2, egui::FontId::proportional(13.0), p().faint)] {
        line.append(&hit.line[part], 0.0, egui::TextFormat::simple(font, color));
    }
    place(line, lower);
    response.on_hover_text(format!("{}  {said}", entry.label))
}

fn subsequence(hay: &str, needle: &str) -> bool {
    if needle.is_empty() {
        return true;
    }
    if hay.is_ascii() && needle.is_ascii() {
        let mut bytes = hay.bytes();
        return needle.bytes().all(|c| bytes.any(|h| h.eq_ignore_ascii_case(&c)));
    }
    let mut hay = hay.chars().flat_map(char::to_lowercase);
    needle.chars().flat_map(char::to_lowercase).all(|c| hay.any(|h| h == c))
}

impl App {
    fn palette_items(&self, mode: Mode, query: &str) -> Vec<Entry> {
        let remote_open = self.remote_open();
        let actions = [
            (Cmd::Search(Mode::Threads), icon::SWAP, "Switch thread", Some(Action::Threads)),
            (Cmd::NewThread, icon::PLUS, "New thread", Some(Action::NewThread)),
            (Cmd::AskWithout, icon::CHAT_CIRCLE, "Ask without a project", None),
            (Cmd::Search(Mode::Files), icon::FILE, "Add file to draft", Some(Action::Files)),
            (Cmd::Search(Mode::Symbols), icon::BRACKETS_CURLY, "Add symbol to draft", Some(Action::Symbols)),
            (Cmd::FindInFiles, icon::FILE_MAGNIFYING_GLASS, "Find in files…", None),
            (Cmd::Agents, icon::USERS_THREE, "Agents overview", Some(Action::Agents)),
            (Cmd::Page(Overview::History), icon::CLOCK_COUNTER_CLOCKWISE, "Thread history", None),
            (Cmd::Page(Overview::Pulls), icon::GIT_PULL_REQUEST, "Pull requests", Some(Action::Pulls)),
            (Cmd::Page(Overview::Issues), icon::RADIO_BUTTON, "Issues", Some(Action::Issues)),
            (Cmd::Schedules, icon::CALENDAR, "Scheduled tasks", None),
            (Cmd::Waiting, icon::WARNING, "Jump to thread that needs you", Some(Action::Waiting)),
            (Cmd::Changes, icon::GIT_DIFF, "Toggle Changes and checkpoints", Some(Action::Changes)),
            (Cmd::CodeEditor, icon::FILE_CODE, "Open Code editor", None),
            (Cmd::CodeWorkspace, icon::ARROWS_OUT, "Open Code workspace (expanded)", None),
            (Cmd::Details, icon::EYE, "Toggle tool details and thinking", Some(Action::Details)),
            (Cmd::Prompt(true), icon::ARROW_UP, "Previous message of yours", Some(Action::PrevPrompt)),
            (Cmd::Prompt(false), icon::ARROW_DOWN, "Next message of yours", Some(Action::NextPrompt)),
            (Cmd::Terminal, icon::TERMINAL, "Toggle Terminal", Some(Action::Terminal)),
            (Cmd::OpenProject, icon::FOLDER_SIMPLE, "Open project", Some(Action::OpenProject)),
            (Cmd::Settings, icon::GEAR_SIX, "Settings", Some(Action::Settings)),
        ];
        let local_only = |cmd: &Cmd| {
            matches!(
                cmd,
                Cmd::Search(Mode::Files | Mode::Symbols) | Cmd::Changes | Cmd::CodeEditor | Cmd::CodeWorkspace | Cmd::FindInFiles | Cmd::Terminal
            )
        };
        let st = self.core.lock();
        let matches_draft = mode == Mode::Threads && subsequence("draft", query);
        let mut needs_you = Vec::new();
        let mut recent = Vec::new();
        for t in st.threads.iter().rev().filter(|t| !t.archived && !t.is_side_chat()) {
            let Some((place, false)) = st.place(t) else { continue };
            let matches = subsequence(&t.title, query) || subsequence(place, query);
            let draft = mode == Mode::Threads && (composer::has_images(Some(&t.id)) || self.links.contains_key(&t.id) || if self.draft_owner.as_ref() == Some(&t.id) {
                !self.draft.trim().is_empty()
            } else {
                !self.drafts.is_empty() && self.drafts.get(&Some(t.id.clone())).is_some_and(|(text, _)| !text.trim().is_empty())
            });
            if !matches && !(matches_draft && draft) {
                continue;
            }
            let detail = if draft { format!("Draft · {place}") } else { place.to_string() };
            let (group, status) = match t.status {
                Status::WaitingApproval => (Group::NeedsYou, Some(EntryStatus::Approval)),
                Status::Failed => (Group::Threads, Some(EntryStatus::Failed)),
                Status::Running => (Group::Threads, Some(EntryStatus::Working)),
                _ => (Group::Threads, None),
            };
            let cmd = Cmd::Thread(t.project.clone(), t.id.clone());
            let ask = composer::pending_approval(t).filter(|_| mode == Mode::Commands).and_then(|item| Some((item.id.clone(), short_ask(item)?)));
            let (detail, acts) = match ask {
                Some((item, ask)) => {
                    let answer = |allow| Cmd::Answer { thread: t.id.clone(), item: item.clone(), allow };
                    (ask, vec![("Open", cmd.clone()), ("Deny", answer(false)), ("Allow", answer(true))])
                }
                None => (detail, vec![]),
            };
            let entry = Entry {
                cmd,
                group,
                icon: EntryIcon::Thread { face: face(t), provider: t.provider, captain: State::persona(t).is_some() },
                status,
                label: t.title.clone(),
                detail,
                shortcut: None,
                acts,
            };
            if group == Group::NeedsYou {
                needs_you.push(entry);
            } else {
                recent.push(entry);
            }
        }
        drop(st);
        let remote_threads = self
            .remote_palette_threads(query)
            .into_iter()
            .map(|(mac_id, tid, title, detail)| Entry {
                cmd: Cmd::RemoteThread(mac_id, tid),
                group: Group::Threads,
                icon: EntryIcon::Glyph(icon::DESKTOP),
                status: None,
                label: title,
                detail,
                shortcut: None,
                acts: vec![],
            });
        recent.extend(remote_threads);
        let action_entries = actions
            .into_iter()
            .chain((!remote_open && !self.draft_in_use().trim().is_empty()).then_some((Cmd::SendLater, icon::CLOCK, "Send later…", None)))
            .filter(|(cmd, _, label, _)| mode == Mode::Commands && !(remote_open && local_only(cmd)) && subsequence(label, query))
            .map(|(cmd, glyph, label, shortcut)| Entry {
                cmd,
                group: Group::Actions,
                icon: EntryIcon::Glyph(glyph),
                status: None,
                label: label.to_string(),
                detail: String::new(),
                shortcut,
                acts: vec![],
            });
        let asked = query.trim();
        let start = (mode == Mode::Commands && !asked.is_empty()).then(|| Entry {
            cmd: Cmd::Draft(asked.to_string()),
            group: Group::Start,
            icon: EntryIcon::Glyph(icon::PLUS),
            status: None,
            label: format!("New thread: “{asked}”"),
            detail: String::new(),
            shortcut: None,
            acts: vec![],
        });
        let listed = [true, false].into_iter().filter(|_| mode == Mode::Commands).flat_map(|pull| self.listed_entries(pull, query));
        needs_you.into_iter().chain(listed).chain(recent).chain(action_entries).chain(start).collect()
    }

    fn listed_entries(&self, pull: bool, query: &str) -> Vec<Entry> {
        use pr_helper::PullAct;
        self.find_open(pull, query).into_iter().map(|row| {
            let (pr, url) = (&row.pr, row.pr.url.clone());
            let (glyph, color, _) = lists::state_icon(row);
            let acts = if pull {
                let act = |name, act| (name, Cmd::Pull(url.clone(), act));
                let mut acts = vec![act("Open", PullAct::Open), act("Explain", PullAct::Explain)];
                if pr.can_merge() {
                    acts.push(act("Merge", PullAct::Merge));
                } else {
                    acts.extend([act("Review", PullAct::Review), act("Fix", PullAct::Fix)]);
                    acts.extend(pr.mergeable().then(|| act("Merge", PullAct::Merge)));
                }
                acts
            } else {
                let entry = crate::github::Entry { pull, number: pr.number, title: pr.title.clone(), tag: String::new(), url: url.clone() };
                vec![("Open", Cmd::Issue(url.clone())), ("Start a thread", Cmd::StartIssue(entry))]
            };
            Entry {
                cmd: acts[0].1.clone(),
                group: if pull { Group::Pulls } else { Group::Issues },
                icon: EntryIcon::Mark(glyph, color),
                status: lists::standing(row).map(|(_, color, word)| EntryStatus::Word(word, color)),
                label: pr.title.clone(),
                detail: format!("#{}", pr.number),
                shortcut: None,
                acts,
            }
        }).collect()
    }

    fn find_everything(&mut self, ctx: &egui::Context, palette: &mut Palette, edited: bool) {
        let reads = if palette.mode == Mode::Commands { self.refresh_open(ctx) } else { 0 };
        let root = (!self.remote_open()).then(|| self.dir_in_use()).flatten();
        let mut arrived = false;
        if let Some(files) = palette.files.as_mut().filter(|_| !palette.query.trim().is_empty()) {
            let waiting = files.results.is_none();
            files.query.clone_from(&palette.query);
            files.search(ctx, root, edited);
            arrived = waiting && files.results.is_some();
        }
        arrived |= palette.look_in_chats(ctx, &self.core);
        let expanded = std::mem::take(&mut palette.expanded);
        if !edited && !arrived && !expanded && palette.reads == reads && palette.results.is_some() {
            return;
        }
        let key = |e: &Entry| (e.group, e.label.clone(), e.detail.clone());
        let kept = palette.results.iter().flatten().nth(palette.sel).filter(|e| !edited && !(arrived && e.group == Group::Start)).map(key);
        let mut rows = self.palette_items(palette.mode, &palette.query);
        let at = rows.partition_point(|e| e.group < Group::Chats);
        rows.splice(at..at, self.found_in_chats(palette));
        let at = rows.partition_point(|e| e.group < Group::Files);
        rows.splice(at..at, palette.file_rows(self.code_dir() == self.dir_in_use()));
        let same = if expanded { palette.sel } else { 0 };
        palette.sel = kept.and_then(|kept| rows.iter().position(|e| key(e) == kept)).unwrap_or(same);
        if !edited && palette.results.is_some() {
            palette.shifted = ctx.input(|i| i.time);
        }
        (palette.results, palette.reads) = (Some(rows), reads);
    }

    fn found_in_chats(&self, palette: &Palette) -> Vec<Entry> {
        let Some(chats) = &palette.chats else { return vec![] };
        let hits = chats.hits.as_deref().unwrap_or_default();
        let now = crate::core::unix_now();
        let st = self.core.lock();
        let mut rows: Vec<Entry> = hits.iter().take(if chats.all { search::MOST } else { CHAT_ROWS }).filter_map(|hit| {
            let t = st.thread(&hit.thread)?;
            let matches = (hit.count > 1).then(|| format!("{} matches", hit.count));
            Some(Entry {
                cmd: Cmd::Chat(Box::new(ChatHit {
                    project: t.project.clone(),
                    thread: hit.thread.clone(),
                    item: hit.item.clone(),
                    query: chats.query.clone(),
                    line: hit.line.clone(),
                    when: history::age(now, t.last_active),
                    note: t.archived.then(|| "Archived".to_string()).into_iter().chain(matches).collect::<Vec<_>>().join(" · "),
                })),
                group: Group::Chats,
                icon: EntryIcon::Thread { face: face(t), provider: t.provider, captain: State::persona(t).is_some() },
                status: None,
                label: t.title.clone(),
                detail: hit.thread.clone(),
                shortcut: None,
                acts: vec![],
            })
        }).collect();
        if !chats.all && hits.len() > CHAT_ROWS {
            rows.push(Entry {
                cmd: Cmd::MoreChats,
                group: Group::Chats,
                icon: EntryIcon::Glyph(icon::CARET_DOWN),
                status: None,
                label: "Show more".into(),
                detail: String::new(),
                shortcut: None,
                acts: vec![],
            });
        }
        rows
    }

    fn go_to_repo_of(&mut self, url: &str) {
        self.clear_remote();
        if let Some(home) = self.list_home(url).filter(|home| self.project.as_ref() != Some(home) && self.git_project_id().as_ref() != Some(home) && self.repo_of(url).is_none()) {
            self.select_project(home);
        }
    }

    fn add_to_draft(&mut self, text: &str) {
        if self.remote_open() {
            return;
        }
        (self.compare, self.captain_form) = (None, None);
        self.show_agents = false;
        self.show_settings = false;
        self.sync_draft();
        if !self.draft.is_empty() && !self.draft.ends_with(char::is_whitespace) {
            self.draft.push(' ');
        }
        self.draft.push_str(text);
        self.focus_composer = true;
    }

    fn run_palette(&mut self, ctx: &egui::Context, cmd: Cmd) {
        match cmd {
            Cmd::Pull(url, act) => {
                self.go_to_repo_of(&url);
                self.act_on_pull(url, act);
            }
            Cmd::Issue(url) => {
                self.go_to_repo_of(&url);
                self.open_issue(url);
            }
            Cmd::StartIssue(entry) => {
                if let Some(home) = self.list_home(&entry.url) {
                    self.select_project(home);
                    self.start_from(ctx, entry);
                }
            }
            Cmd::OpenFile(path) => {
                if self.remote_open() {
                    return;
                }
                self.set_panel(true);
                self.open_in_editor(ctx, path);
            }
            Cmd::Answer { thread, item, allow } => self.core.answer(&thread, &item, allow),
            Cmd::Draft(text) => {
                self.new_thread_on_show();
                self.add_to_draft(&text);
            }
            Cmd::Search(mode) => {
                if self.remote_open() && matches!(mode, Mode::Files | Mode::Symbols) {
                    return;
                }
                self.palette = Some(Palette::new(mode));
            }
            Cmd::Insert(text) => {
                self.with_chat_in_use(|app| app.add_to_draft(&text));
            }
            Cmd::Thread(project, id) => {
                self.open_thread(project, id);
            }
            Cmd::Chat(hit) => {
                let side = self.core.lock().thread(&hit.thread).is_some_and(Thread::is_side_chat);
                self.open_thread(hit.project, hit.thread.clone());
                if !side {
                    self.focus_composer = false;
                    self.find_next = Some((hit.thread, hit.query, hit.item));
                }
            }
            Cmd::MoreChats => {}
            Cmd::RemoteThread(mac_id, id) => {
                self.open_remote_thread(mac_id, id);
            }
            Cmd::NewThread => self.new_thread_on_show(),
            Cmd::AskWithout => self.ask_without_project(),
            Cmd::SendLater => self.snoozing.open_send = true,
            Cmd::Prompt(back) => {
                if self.remote_open() {
                    self.remote_ui.prompt_step = (!self.show_settings && !self.page_open()).then_some(back);
                } else {
                    let step = (!self.show_settings && !self.page_open()).then_some(back);
                    self.with_chat_in_use(|app| app.prompt_step = step);
                }
            }
            Cmd::OpenProject => self.open_project(),
            Cmd::Settings => self.toggle_settings(),
            Cmd::Changes => self.toggle_changes(),
            Cmd::CodeEditor => {
                if self.remote_open() {
                    return;
                }
                (self.compare, self.captain_form) = (None, None);
                self.show_agents = false;
                self.show_settings = false;
                self.show_changes = true;
                self.editor.tab = changes::RightTab::Code;
            }
            Cmd::CodeWorkspace => {
                if self.remote_open() {
                    return;
                }
                (self.compare, self.captain_form) = (None, None);
                self.show_agents = false;
                self.show_settings = false;
                self.show_changes = true;
                self.editor.tab = changes::RightTab::Code;
                self.editor.expanded = true;
            }
            Cmd::FindInFiles => {
                if self.remote_open() {
                    return;
                }
                self.set_panel(true);
                self.editor.find_in_files(ctx);
            }
            Cmd::Details => {
                self.toggle_details();
            }
            Cmd::Terminal => self.toggle_terminal(),
            Cmd::Waiting => self.jump_waiting(),
            Cmd::Agents => self.toggle_agents(),
            Cmd::Page(page) => self.toggle_overview(page),
            Cmd::Schedules => self.open_schedules(),
        }
    }

    pub(super) fn close_palette(&mut self) {
        if let Some(palette) = self.palette.take() {
            self.palette_leaving = Some(palette);
        }
    }

    pub(super) fn palette_ui(&mut self, ctx: &egui::Context) {
        let layer = egui::Id::new("palette");
        let open = self.palette.is_some();
        let progress = presence(ctx, layer, open);
        if open || progress == 0.0 {
            self.palette_leaving = None;
        }
        let Some(mut palette) = self.palette.take().or_else(|| self.palette_leaving.take()) else { return };
        let hint = match palette.mode {
            Mode::Threads => "Find a thread, project or draft",
            Mode::Commands => "Search threads, chats and actions",
            Mode::Files => "Find a file to add to your draft",
            Mode::Symbols => "Find a symbol to add to your draft",
        };
        let input_id = egui::Id::new(("palette-query", hint));
        let heading = match palette.mode {
            Mode::Threads => "Switch thread",
            Mode::Commands => "Command palette",
            Mode::Files => "Project files",
            Mode::Symbols => "Project symbols",
        };
        let mut run = None;
        let backdrop = scrim(ctx, "palette-scrim", progress, open);
        let window = ctx.content_rect().height();
        let top = PALETTE_TOP.min(window * 0.12);
        let y_offset = top - (1.0 - progress) * 10.0;
        let area = egui::Area::new(layer)
            .interactable(open)
            .order(egui::Order::Foreground)
            .anchor(egui::Align2::CENTER_TOP, egui::vec2(0.0, y_offset))
            .fade_in(false)
            .show(ctx, |ui| {
                ui.set_opacity(progress);
                Frame::new().fill(p().raised).stroke(Stroke::new(1.0, p().line)).shadow(pop()).corner_radius(16).inner_margin(12).show(ui, |ui| {
                    ui.set_width((ctx.content_rect().width() - 56.0).clamp(180.0, 545.0));
                    let (down, up, enter) = ui.ctx().input_mut(|i| {
                        open.then(|| (i.consume_key(M::NONE, Key::ArrowDown), i.consume_key(M::NONE, Key::ArrowUp), i.consume_key(M::NONE, Key::Enter)))
                    }).unwrap_or_default();
                    let edit = Frame::new()
                        .stroke(Stroke::new(1.0, p().edge()))
                        .corner_radius(8)
                        .inner_margin(Margin::symmetric(9, 5))
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 8.0;
                                ui.label(ico(icon::MAGNIFYING_GLASS).size(14.0).color(p().faint));
                                ui.add(
                                    egui::TextEdit::singleline(&mut palette.query)
                                        .id(input_id)
                                        .frame(Frame::NONE)
                                        .hint_text(hint)
                                        .desired_width(f32::INFINITY),
                                )
                            })
                            .inner
                        })
                        .inner;
                    if open {
                        ui.memory_mut(|m| m.request_focus(input_id));
                    }
                    let reset_scroll = palette.results.is_none() || edit.changed();
                    let none_yet = "No threads yet.";
                    let empty = if matches!(palette.mode, Mode::Commands | Mode::Threads) {
                        self.find_everything(ctx, &mut palette, edit.changed());
                        match (palette.mode, palette.query.trim().is_empty()) {
                            (Mode::Threads, true) => none_yet,
                            (Mode::Threads, false) => "No matching threads. Try a project name or “draft”.",
                            _ => "No matching commands or threads.",
                        }
                    } else {
                        palette.search(ctx, self.dir_in_use(), edit.changed())
                    };
                    let items = palette.results.as_deref().unwrap_or_default();
                    let mut sel = palette.sel;
                    if !items.is_empty() {
                        if down { sel = (sel + 1) % items.len(); }
                        if up { sel = (sel + items.len() - 1) % items.len(); }
                    }
                    palette.sel = sel;
                    let mut display_rows = Vec::with_capacity(items.len() + 3);
                    let mut last_group = None;
                    let mut searching = palette.chats.as_ref().is_some_and(|chats| chats.hits.is_none());
                    for (i, item) in items.iter().enumerate() {
                        if item.group > Group::Chats && std::mem::take(&mut searching) {
                            display_rows.extend([DisplayRow::Heading(IN_CHATS), DisplayRow::Searching]);
                        }
                        if last_group != Some(item.group) {
                            last_group = Some(item.group);
                            if let Some(title) = item.group.heading() {
                                display_rows.push(DisplayRow::Heading(title));
                            }
                        }
                        display_rows.push(DisplayRow::Item(i));
                    }
                    ui.add_space(6.0);
                    if items.is_empty() {
                        ui.add_space(10.0);
                        ui.horizontal(|ui| {
                            if palette.job.is_some() {
                                blot(ui, 14.0, p().agent);
                            }
                            ui.add(egui::Label::new(RichText::new(empty).color(p().muted)).wrap());
                        });
                        ui.add_space(10.0);
                    }
                    let mut pick = enter.then_some(sel);
                    let mut pressed = None;
                    let now = ctx.input(|i| i.time);
                    let settled = now - palette.shifted > SETTLE;
                    let offering = items.get(sel).is_some_and(Entry::offers);
                    let row_h = |i: usize| if matches!(items[i].cmd, Cmd::Chat(_)) { CHAT_H } else { ROW_H };
                    let total_h = display_rows.iter().fold(0.0_f32, |acc, r| match r {
                        DisplayRow::Heading(_) | DisplayRow::Searching => acc + HEADER_H,
                        DisplayRow::Item(i) => acc + row_h(*i) + if *i == sel && offering { ACTS_H + 1.0 } else { 0.0 },
                    });
                    let height = (total_h + display_rows.len().saturating_sub(1) as f32 * 1.0).min((window - top - PALETTE_REST).clamp(80.0, 380.0));
                    slim_bar(ui);
                    let scroll = egui::ScrollArea::vertical().id_salt(heading).min_scrolled_height(height).max_height(height).auto_shrink([false, true]);
                    let scroll = if reset_scroll { scroll.vertical_scroll_offset(0.0) } else { scroll };
                    let moved = !up && !down && !enter && !edit.changed() && ctx.input(|i| i.pointer.delta() != egui::Vec2::ZERO);
                    let mut hovered = None;
                    let uniform = display_rows.iter().all(|r| matches!(r, DisplayRow::Item(_)));
                    let draw_entry = |ui: &mut Ui, i: usize, sel: usize, hovered: &mut Option<usize>, pick: &mut Option<usize>, hot: &mut HashMap<&'static str, egui::Rect>| {
                        let entry = &items[i];
                        if let Cmd::Chat(hit) = &entry.cmd {
                            let r = chat_row(ui, entry, hit, i == sel);
                            if i == 0 {
                                hot.insert("palette-first", r.rect);
                            }
                            if moved && r.hovered() {
                                *hovered = Some(i);
                            }
                            if r.clicked() {
                                *pick = Some(i);
                            }
                            return true;
                        }
                        let key_label = entry.shortcut.map(|a| self.keys.label(a));
                        let meta = entry.meta();
                        let asks = entry.group == Group::NeedsYou && entry.offers();
                        let mut whole = true;
                        let r = row_of(ui, ROW_H, &entry.label, i == sel, 0.0, |ui| {
                            entry_icon(ui, &entry.icon);
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                ui.spacing_mut().item_spacing.x = 8.0;
                                if let Some(ref k) = key_label {
                                    kbd(ui, k);
                                }
                                if !meta.is_empty() {
                                    let max_w = (ui.available_width() * if asks { 0.6 } else { 0.42 }).max(40.0);
                                    ui.allocate_ui_with_layout(egui::vec2(max_w, 18.0), Layout::right_to_left(Align::Center), |ui| {
                                        let mut job = egui::text::LayoutJob::default();
                                        let font = egui::FontId::proportional(12.0);
                                        for (n, (words, color)) in meta.iter().enumerate() {
                                            if n > 0 {
                                                job.append(" · ", 0.0, egui::TextFormat::simple(font.clone(), p().faint));
                                            }
                                            job.append(words, 0.0, egui::TextFormat::simple(font.clone(), *color));
                                        }
                                        whole = !asks || ui.painter().layout_job(job.clone()).size().x <= ui.available_width();
                                        ui.add(egui::Label::new(job).truncate());
                                    });
                                }
                                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                                    ui.add(egui::Label::new(RichText::new(&entry.label).color(p().text)).truncate());
                                });
                            });
                        });
                        if i == 0 {
                            hot.insert("palette-first", r.rect);
                        }
                        if moved && r.hovered() {
                            *hovered = Some(i);
                        }
                        let meta = meta.into_iter().map(|(words, _)| words).collect::<Vec<_>>().join(" · ");
                        let tip = match (meta.is_empty(), &key_label) {
                            (true, None) => entry.label.clone(),
                            (false, None) => format!("{}  {meta}", entry.label),
                            (true, Some(k)) => format!("{}  {k}", entry.label),
                            (false, Some(k)) => format!("{}  {meta}  {k}", entry.label),
                        };
                        if r.on_hover_text(tip).clicked() {
                            *pick = Some(i);
                        }
                        whole
                    };
                    if uniform {
                        ui.scope(|ui| {
                            ui.spacing_mut().item_spacing.y = 1.0;
                            scroll.show_rows(ui, ROW_H, items.len(), |ui, rows| {
                                if !items.is_empty() && (down || up || edit.changed()) {
                                    let offset = (sel as f32 - rows.start as f32) * (ROW_H + 1.0);
                                    let pos = ui.max_rect().min + egui::vec2(0.0, offset);
                                    ui.scroll_to_rect(egui::Rect::from_min_size(pos, egui::vec2(ui.available_width(), ROW_H)), None);
                                }
                                for i in rows {
                                    draw_entry(ui, i, sel, &mut hovered, &mut pick, &mut self.hot);
                                }
                            });
                        });
                    } else {
                        scroll.show(ui, |ui| {
                            ui.spacing_mut().item_spacing.y = 1.0;
                            let mut heading_idx = 0usize;
                            for dr in &display_rows {
                                match *dr {
                                    DisplayRow::Heading(title) => {
                                        if heading_idx > 0 {
                                            ui.add_space(5.0);
                                        }
                                        heading_idx += 1;
                                        let (hr, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 20.0), Sense::hover());
                                        let pos = egui::pos2(hr.left() + 10.0, hr.center().y);
                                        let color = if title == "Needs you" { p().warn } else { p().faint };
                                        ui.painter().text(pos, egui::Align2::LEFT_CENTER, title, medium(11.0), color);
                                    }
                                    DisplayRow::Searching => {
                                        let (row, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), HEADER_H), Sense::hover());
                                        resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Label, true, "Searching chats…"));
                                        ui.painter().text(row.left_center() + egui::vec2(10.0, 0.0), egui::Align2::LEFT_CENTER, "Searching chats…", egui::FontId::proportional(13.0), p().muted);
                                    }
                                    DisplayRow::Item(i) => {
                                        let slot = egui::Rect::from_min_size(ui.cursor().min, egui::vec2(ui.available_width(), row_h(i)));
                                        if i != sel && !ui.is_rect_visible(slot) {
                                            ui.allocate_space(slot.size());
                                            ui.skip_ahead_auto_ids(1);
                                            continue;
                                        }
                                        let before = slot.top();
                                        let whole = draw_entry(ui, i, sel, &mut hovered, &mut pick, &mut self.hot);
                                        if i == sel && offering && whole {
                                            let size = egui::vec2(ui.available_width(), ACTS_H);
                                            ui.allocate_ui_with_layout(size, Layout::left_to_right(Align::Center), |ui| {
                                                ui.set_min_size(size);
                                                ui.spacing_mut().item_spacing.x = 7.0;
                                                ui.add_space(37.0);
                                                for (name, cmd) in &items[i].acts {
                                                    let button = ui.add(secondary_button(name));
                                                    if button.clicked() && settled {
                                                        pressed = Some(cmd.clone());
                                                    }
                                                }
                                            });
                                        }
                                        if i == sel && (down || up || edit.changed()) {
                                            let r = egui::Rect::from_min_max(egui::pos2(ui.max_rect().left(), before), egui::pos2(ui.max_rect().right(), ui.cursor().top()));
                                            ui.scroll_to_rect(r, None);
                                        }
                                    }
                                }
                            }
                        });
                    }
                    if let Some(i) = hovered {
                        if i != sel {
                            palette.shifted = now;
                        }
                        sel = i;
                        palette.sel = i;
                    }
                    ui.add_space(6.0);
                    let (sep, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 1.0), Sense::hover());
                    ui.painter().hline(sep.x_range(), sep.center().y, Stroke::new(1.0, p().line));
                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 6.0;
                        kbd(ui, "↑↓");
                        ui.label(RichText::new("move").size(12.0).color(p().faint));
                        ui.add_space(4.0);
                        kbd(ui, "↵");
                        ui.label(RichText::new("open").size(12.0).color(p().faint));
                        ui.add_space(4.0);
                        kbd(ui, "esc");
                        ui.label(RichText::new("close").size(12.0).color(p().faint));
                        if items.len() > 1 {
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                ui.label(RichText::new(format!("{} of {}", sel + 1, items.len())).size(12.0).color(p().faint));
                            });
                        }
                    });
                    if let Some(i) = pick.filter(|i| *i < items.len()) {
                        run = palette.results.as_ref().map(|rows| rows[i].cmd.clone());
                    }
                    run = pressed.or(run.take());
                    if matches!(run, Some(Cmd::MoreChats)) {
                        run = None;
                        palette.expanded = true;
                        if let Some(chats) = &mut palette.chats {
                            chats.all = true;
                        }
                        ctx.request_repaint();
                    }
                });
            });
        if !open {
            self.palette_leaving = Some(palette);
            return;
        }
        let outside = backdrop
            || ctx.input(|i| i.pointer.any_pressed() && i.pointer.interact_pos().is_some_and(|pos| !area.response.rect.contains(pos)));
        if let Some(cmd) = run {
            self.palette_leaving = Some(palette);
            self.run_palette(ctx, cmd);
        } else if !outside {
            self.palette = Some(palette);
        } else {
            self.palette_leaving = Some(palette);
            ctx.request_repaint();
        }
    }
}

#[cfg(test)]
impl App {
    pub(super) fn palette_labels_for_test(&self) -> Vec<String> {
        self.palette_items(Mode::Commands, "").into_iter().map(|entry| entry.label).collect()
    }

    pub(super) fn palette_insert_for_test(&mut self, text: &str) {
        self.run_palette(&egui::Context::default(), Cmd::Insert(text.into()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn search_preserves_order_case_and_unicode() {
        assert!(subsequence("Keyboard", "KbD"));
        assert!(!subsequence("Keyboard", "dbk"));
        assert!(subsequence("Éditeur 東京", "é東"));
        assert!(subsequence("Review", ""));
    }

    #[test]
    fn inserting_after_a_thread_switch_preserves_the_other_drafts_paste() {
        let dir = crate::core::tests::TestDir::new();
        let store = crate::store::Store::open(dir.0.clone());
        let lock = store.lock().unwrap();
        let mut app = App::new(Core::new(store, || {}), lock, Default::default());
        let project = app.core.open_project(&dir.0.to_string_lossy());
        let first = app.core.new_thread(&project, Provider::Codex, "default", None);
        let second = app.core.new_thread(&project, Provider::Codex, "default", None);
        app.open_thread(project.clone(), first.clone());
        app.sync_draft();
        let chip = "[Pasted 50 lines]";
        app.draft = chip.into();
        app.pastes.insert(chip.into(), "private".into());
        let rows = app.palette_items(Mode::Threads, "draft");
        assert_eq!(rows.len(), 1);
        assert!(matches!(&rows[0].cmd, Cmd::Thread(_, id) if id == &first));
        app.run_palette(&egui::Context::default(), Cmd::Thread(project.clone(), second));
        app.run_palette(&egui::Context::default(), Cmd::Insert("@src/main.rs".into()));
        assert_eq!(app.draft, "@src/main.rs");
        assert_eq!(app.palette_items(Mode::Threads, "draft").len(), 2);
        assert!(app.pastes.is_empty());
        app.run_palette(&egui::Context::default(), Cmd::Thread(project, first));
        app.run_palette(&egui::Context::default(), Cmd::Insert("@src/lib.rs".into()));
        assert_eq!(app.draft, format!("{chip} @src/lib.rs"));
        assert_eq!(app.pastes[chip], "private");
    }

    #[test]
    fn palette_puts_needs_you_first_and_shows_only_real_shortcuts() {
        let dir = crate::core::tests::TestDir::new();
        let store = crate::store::Store::open(dir.0.clone());
        let lock = store.lock().unwrap();
        let app = App::new(Core::new(store, || {}), lock, Default::default());
        let project = app.core.open_project(&dir.0.to_string_lossy());
        let normal = app.core.new_thread(&project, Provider::Claude, "default", None);
        let waiting = app.core.new_thread(&project, Provider::Claude, "default", None);
        app.core.edit(&normal, |t| t.title = "Normal thread".into());
        app.core.edit(&waiting, |t| {
            t.title = "Waiting thread".into();
            t.status = Status::WaitingApproval;
        });
        let rows = app.palette_items(Mode::Commands, "");
        assert_eq!(rows[0].label, "Waiting thread");
        assert_eq!(rows[0].group, Group::NeedsYou);
        assert!(rows[0].shortcut.is_none());
        assert_eq!(rows[1].label, "Normal thread");
        assert_eq!(rows[1].group, Group::Threads);
        assert!(rows[1].shortcut.is_none());
        let settings = rows.iter().find(|r| r.label == "Settings").unwrap();
        assert_eq!(settings.shortcut, Some(Action::Settings));
        let history = rows.iter().find(|r| r.label == "Thread history").unwrap();
        assert!(history.shortcut.is_none());
    }

    #[test]
    fn switcher_wraps_to_the_last_thread_and_scrolls_it_into_view() {
        wraps_to_the_last(Group::Results);
        wraps_to_the_last(Group::Threads);
    }

    fn wraps_to_the_last(group: Group) {
        let dir = crate::core::tests::TestDir::new();
        let store = crate::store::Store::open(dir.0.clone());
        let lock = store.lock().unwrap();
        let mut app = App::new(Core::new(store, || {}), lock, Default::default());
        let mut palette = Palette::new(Mode::Threads);
        palette.results = Some((0..500).map(|i| Entry {
            cmd: Cmd::Thread("p".into(), i.to_string()),
            group,
            icon: EntryIcon::Glyph(icon::CHAT_CIRCLE),
            status: None,
            label: format!("Item {i}"),
            detail: "repo".into(),
            shortcut: None,
            acts: vec![],
        }).collect());
        app.palette = Some(palette);
        let ctx = egui::Context::default();
        crate::theme::install(&ctx);
        let mut frame = |time, key| {
            let mut input = egui::RawInput { time: Some(time), ..Default::default() };
            if let Some(key) = key {
                input.events.push(egui::Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers: M::NONE });
            }
            ctx.run_ui(input, |_| app.palette_ui(&ctx))
        };
        frame(0.0, None);
        frame(0.1, Some(Key::ArrowUp));
        frame(0.2, None);
        for i in 3..10 { frame(i as f64 * 0.1, None); }
        let output = frame(1.0, None);
        let rows = output.shapes.iter().filter(|s| matches!(&s.shape, egui::Shape::Text(t) if t.galley.text().starts_with("Item "))).count();
        assert!((5..40).contains(&rows), "{rows}");
        assert!(output.shapes.iter().any(|s| matches!(&s.shape, egui::Shape::Text(t) if t.galley.text() == "Item 499" && s.clip_rect.contains(t.pos))));
        assert!(output.shapes.iter().any(|s| matches!(&s.shape, egui::Shape::Text(t) if t.galley.text() == "500 of 500" && s.clip_rect.contains(t.pos))));
        frame(1.1, Some(Key::Enter));
        assert_eq!(app.thread.as_deref(), Some("499"));
    }

    #[test]
    fn a_chat_result_opens_the_thread_with_find_on_its_message() {
        let dir = crate::core::tests::TestDir::new();
        let store = crate::store::Store::open(dir.0.clone());
        let lock = store.lock().unwrap();
        let mut app = App::new(Core::new(store, || {}), lock, Default::default());
        let project = app.core.open_project(&dir.0.to_string_lossy());
        let ids: Vec<String> = (0..10).map(|n| {
            let id = app.core.new_thread(&project, Provider::Claude, "default", None);
            app.core.edit(&id, |t| {
                t.title = format!("Chat {n}");
                t.last_active = n;
                t.loaded = true;
                t.items = vec![Item::new(Kind::User, "zebra first"), Item::new(Kind::Assistant, "the zebra again"), Item::new(Kind::Assistant, "done")];
            });
            id
        }).collect();
        app.open_thread(project, ids[0].clone());
        let mut palette = Palette::new(Mode::Commands);
        palette.query = "zebra".into();
        let ctx = egui::Context::default();
        let wait = Instant::now();
        while palette.chats.as_ref().is_none_or(|chats| chats.hits.is_none()) {
            assert!(wait.elapsed() < Duration::from_secs(10));
            app.find_everything(&ctx, &mut palette, false);
            std::thread::sleep(Duration::from_millis(5));
        }
        let chats = |palette: &Palette| palette.results.iter().flatten().filter(|e| e.group == Group::Chats).map(|e| e.label.clone()).collect::<Vec<_>>();
        assert_eq!(chats(&palette).len(), CHAT_ROWS + 1);
        assert_eq!(chats(&palette).last().unwrap(), "Show more");
        palette.chats.as_mut().unwrap().all = true;
        palette.expanded = true;
        app.find_everything(&ctx, &mut palette, false);
        assert_eq!(chats(&palette), (0..10).rev().map(|n| format!("Chat {n}")).collect::<Vec<_>>());
        let Some(Cmd::Chat(hit)) = palette.results.iter().flatten().find(|e| e.group == Group::Chats).map(|e| e.cmd.clone()) else { panic!("no chat") };
        assert_eq!((hit.thread.as_str(), hit.note.as_str()), (ids[9].as_str(), "2 matches"));
        let wanted = app.core.lock().thread(&ids[9]).unwrap().items[1].id.clone();
        app.run_palette(&ctx, Cmd::Chat(hit));
        assert_eq!(app.thread.as_deref(), Some(ids[9].as_str()));
        assert_eq!(app.find_next, Some((ids[9].clone(), "zebra".into(), wanted)));
        let stop = palette.chats.as_ref().unwrap().stop.clone();
        palette.query = "ze".into();
        app.find_everything(&ctx, &mut palette, true);
        assert!(palette.chats.is_none() && stop.load(Ordering::Relaxed));
    }

    #[test]
    fn file_results_rank_names_before_directories_and_preserve_spaces() {
        let files = ["probe/a.rs", "src/PROBE.rs", "src/probe test.rs"].map(String::from);
        assert_eq!(composer::matching_files(&files, "probe", 2).collect::<Vec<_>>(), ["src/PROBE.rs", "src/probe test.rs"]);
        assert_eq!(composer::file_reference(&files[2]), "\"src/probe test.rs\" ");
    }

    #[test]
    fn typing_after_results_arrive_can_start_the_next_lookup() {
        let mut palette = Palette::new(Mode::Files);
        palette.root = Some("repo".into());
        palette.job = Some((palette.changed, Arc::new(Mutex::new(Some(vec![])))));
        let ctx = egui::Context::default();
        palette.search(&ctx, Some("repo".into()), false);
        assert!(palette.results.is_some() && palette.job.is_none());
        palette.query = "main".into();
        palette.search(&ctx, Some("repo".into()), true);
        assert!(palette.results.is_none() && palette.job.is_none());
    }

    #[test]
    fn switching_roots_discards_old_search_results() {
        let mut search = Palette::new(Mode::Files);
        search.root = Some("old".into());
        let rows = vec![Entry {
            cmd: Cmd::Insert("@old".into()),
            group: Group::Results,
            icon: EntryIcon::Glyph(icon::FILE),
            status: None,
            label: "old".into(),
            detail: String::new(),
            shortcut: None,
            acts: vec![],
        }];
        search.job = Some((search.changed - Duration::from_secs(1), Arc::new(Mutex::new(Some(rows)))));
        let ctx = egui::Context::default();
        search.search(&ctx, Some("new".into()), false);
        assert!(search.results.is_none() && search.job.is_none());
    }

    #[test]
    fn palette_shows_thread_statuses_and_captain_sprites() {
        let dir = crate::core::tests::TestDir::new();
        let store = crate::store::Store::open(dir.0.clone());
        let lock = store.lock().unwrap();
        let mut app = App::new(Core::new(store, || {}), lock, Default::default());
        let project = app.core.open_project(&dir.0.to_string_lossy());
        let working = app.core.new_thread(&project, Provider::Codex, "default", None);
        let failed = app.core.new_thread(&project, Provider::Claude, "default", None);
        let _ = app.core.new_captain("", Provider::Claude, "default", None, Captain {
            name: "Iris".into(),
            sprite: "iris".into(),
            role: "Reviewer".into(),
            ..Default::default()
        });
        app.core.edit(&working, |t| {
            t.title = "Working thread".into();
            t.status = Status::Running;
        });
        app.core.edit(&failed, |t| {
            t.title = "Failed thread".into();
            t.status = Status::Failed;
        });
        let rows = app.palette_items(Mode::Commands, "");
        let find = |label: &str| rows.iter().find(|r| r.label == label).unwrap();
        assert_eq!(find("Working thread").status, Some(EntryStatus::Working));
        assert_eq!(find("Failed thread").status, Some(EntryStatus::Failed));
        let cap = find("Iris");
        assert_eq!(cap.detail, "Captain");
        assert!(matches!(&cap.icon, EntryIcon::Thread { captain: true, face, .. } if face.0 == "iris"));
        app.palette = Some(Palette::new(Mode::Commands));
        let ctx = egui::Context::default();
        crate::theme::install(&ctx);
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800.0, 700.0));
        let mut out = Default::default();
        for step in 0..8 {
            out = ctx.run_ui(egui::RawInput { screen_rect: Some(screen), time: Some(step as f64 * 0.1), ..Default::default() }, |ui| app.palette_ui(ui.ctx()));
            out.textures_delta.clear();
        }
        let has_word = |word: &str, color: Color32| {
            out.shapes.iter().any(|s| match &s.shape {
                egui::Shape::Text(t) => t.galley.job.sections.iter().any(|sec| {
                    let slice = &t.galley.text()[sec.byte_range.start.into()..sec.byte_range.end.into()];
                    slice == word && sec.format.color == color
                }),
                _ => false,
            })
        };
        assert!(has_word("Working", p().running));
        assert!(has_word("Failed", p().bad));
    }
    fn drawn(app: &mut App, ctx: &egui::Context, time: f64, events: Vec<egui::Event>) -> Vec<(String, egui::Rect)> {
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(900.0, 800.0));
        let mut out = ctx.run_ui(egui::RawInput { screen_rect: Some(screen), time: Some(time), events, ..Default::default() }, |ui| app.palette_ui(ui.ctx()));
        out.textures_delta.clear();
        out.shapes.iter().filter_map(|s| match &s.shape {
            egui::Shape::Text(t) => Some((t.galley.text().to_string(), t.galley.rect.translate(t.pos.to_vec2()))),
            _ => None,
        }).collect()
    }

    #[test]
    fn a_search_groups_pull_requests_issues_threads_files_and_a_new_thread() {
        let dir = crate::core::tests::TestDir::new();
        let (mut app, project) = lists::tests::seeded(&dir);
        let id = app.core.new_thread(&project, Provider::Claude, "default", None);
        app.core.edit(&id, |t| t.title = "Change the colors".into());
        let found = Entry {
            cmd: Cmd::Insert("@src/change.rs ".into()),
            group: Group::Results,
            icon: EntryIcon::Glyph(icon::FILE),
            status: None,
            label: "change.rs".into(),
            detail: "src".into(),
            shortcut: None,
            acts: vec![],
        };
        let mut palette = Palette::new(Mode::Commands);
        palette.query = "change".into();
        palette.files.as_mut().unwrap().results = Some(vec![found]);
        palette.files.as_mut().unwrap().root = app.work_dir();
        let ctx = egui::Context::default();
        app.find_everything(&ctx, &mut palette, false);
        let rows = palette.results.as_deref().unwrap();
        let mut groups: Vec<_> = rows.iter().map(|r| r.group).collect();
        groups.dedup();
        assert_eq!(groups, [Group::Pulls, Group::Issues, Group::Threads, Group::Files, Group::Actions, Group::Start]);
        let acts = |group| rows.iter().find(|r| r.group == group).unwrap().acts.iter().map(|(name, _)| *name).collect::<Vec<_>>();
        assert_eq!(acts(Group::Pulls), ["Open", "Explain", "Merge"]);
        assert_eq!(acts(Group::Issues), ["Open", "Start a thread"]);
        assert_eq!(acts(Group::Files), ["Open", "Add to message"]);
        assert_eq!(rows[0].meta(), [("#7".to_string(), p().faint), ("Ready to merge".to_string(), p().good)]);
        assert!(matches!(&rows.iter().find(|r| r.group == Group::Files).unwrap().cmd, Cmd::OpenFile(path) if path == "src/change.rs"));
        assert_eq!(rows.last().unwrap().label, "New thread: “change”");

        palette.sel = rows.len() - 1;
        palette.reads = u64::MAX;
        app.find_everything(&ctx, &mut palette, false);
        assert_eq!(palette.results.as_ref().unwrap()[palette.sel].group, Group::Start);

        let found = palette.files.as_mut().unwrap().results.take();
        app.project = Some(project);
        palette.query = "zzz".into();
        app.find_everything(&ctx, &mut palette, true);
        assert_eq!(palette.results.as_ref().unwrap()[palette.sel].group, Group::Start);
        let files = palette.files.as_mut().unwrap();
        files.job = Some((files.changed, Arc::new(Mutex::new(found))));
        app.find_everything(&ctx, &mut palette, false);
        assert_eq!(palette.results.as_ref().unwrap()[palette.sel].group, Group::Files);

        assert!(matches!(palette.file_rows(false)[..], [Entry { cmd: Cmd::Insert(_), group: Group::Files, .. }]));
        palette.files.as_mut().unwrap().results = None;
        palette.query = "chang".into();
        assert_eq!(palette.file_rows(true).len(), 1);
        palette.query = "zebra".into();
        assert!(palette.file_rows(true).is_empty());
    }

    #[test]
    fn a_search_starts_a_new_thread_with_its_words() {
        let dir = crate::core::tests::TestDir::new();
        let (mut app, project) = lists::tests::seeded(&dir);
        let id = app.core.new_thread(&project, Provider::Claude, "default", None);
        app.open_thread(project, id.clone());
        app.sync_draft();
        app.draft = "kept".into();
        app.run_palette(&egui::Context::default(), Cmd::Draft("fix the login".into()));
        assert_eq!((app.thread.as_ref(), app.draft.as_str()), (None, "fix the login"));
        assert_eq!(app.drafts[&Some(id)].0, "kept");
    }

    #[test]
    fn only_a_short_plain_request_can_be_answered_from_the_search() {
        let item = |text: &str, detail: &str| Item { detail: detail.into(), ..Item::new(Kind::Approval { request: "r".into(), answer: None }, text) };
        assert_eq!(short_ask(&item("Run a command", "rm -r build/2025")).as_deref(), Some("Run rm -r build/2025"));
        assert_eq!(short_ask(&item("Edit notes.md", "")).as_deref(), Some("Edit notes.md"));
        for detail in ["ls\nrm -rf /", "echo \u{202e}safe", &"x".repeat(80)] {
            assert_eq!(short_ask(&item("Run a command", detail)), None, "{detail}");
        }
    }

    #[test]
    fn an_approval_is_answered_from_the_row_under_it() {
        let dir = crate::core::tests::TestDir::new();
        let store = crate::store::Store::open(dir.0.clone());
        let lock = store.lock().unwrap();
        let mut app = App::new(Core::new(store, || {}), lock, Default::default());
        let project = app.core.open_project(&dir.0.to_string_lossy());
        let [short, long] = ["rm -r build/2025".to_string(), "echo step; ".repeat(20)].map(|command| {
            let id = app.core.new_thread(&project, Provider::Claude, "default", None);
            let item = Item { detail: command, ..Item::new(Kind::Approval { request: "r".into(), answer: None }, "Run a command") };
            app.core.edit(&id, |t| (t.status, t.items) = (Status::WaitingApproval, vec![item]));
            id
        });
        let rows = app.palette_items(Mode::Commands, "");
        let row = |id: &str| rows.iter().find(|r| matches!(&r.cmd, Cmd::Thread(_, thread) if thread == id)).unwrap();
        assert!(!row(&long).offers() && row(&short).offers());
        assert!(app.palette_items(Mode::Threads, "").iter().all(|r| !r.offers()));
        app.core.edit(&long, |t| t.status = Status::Idle);
        app.palette = Some(Palette::new(Mode::Commands));
        let ctx = egui::Context::default();
        crate::theme::install(&ctx);
        let mut words = vec![];
        for step in 0..8 {
            words = drawn(&mut app, &ctx, step as f64 * 0.1, vec![]);
        }
        let at = |word: &str| words.iter().find(|(text, _)| text == word).unwrap_or_else(|| panic!("{word}: {words:?}")).1.center();
        at("Open");
        at("Allow");
        let pos = at("Deny");
        let button = |pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
        drawn(&mut app, &ctx, 1.0, vec![egui::Event::PointerMoved(pos)]);
        drawn(&mut app, &ctx, 1.1, vec![button(true)]);
        drawn(&mut app, &ctx, 1.2, vec![button(false)]);
        assert!(app.palette.is_none() && app.thread.as_ref() != Some(&short));
        let deadline = Instant::now() + Duration::from_secs(5);
        let denied = || matches!(app.core.lock().thread(&short).unwrap().items[0].kind, Kind::Approval { answer: Some(false), .. });
        while !denied() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(denied());
    }
}
