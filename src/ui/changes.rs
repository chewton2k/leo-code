use super::diff::{DiffDraft, DiffNote};
use super::*;
use crate::core::auto_reviewer;
use crate::store::{EditorDraft, Store};
use std::collections::{BTreeSet, VecDeque};
use std::io::Read;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::SystemTime;

const MAX_EDIT_BYTES: u64 = 1 << 20;
const TREE_INDENT: f32 = 12.0;
const SEARCH_PAUSE: Duration = Duration::from_millis(150);
const EDITOR_GUTTER_GAP: f32 = 12.0;
const EDITOR_CONTENT_MARGIN: Margin = Margin::symmetric(12, 10);

fn without_git(changes: &Option<Result<crate::git::ChangeView, String>>) -> bool {
    matches!(changes, Some(Err(why)) if why.contains("not a git repository"))
}

fn editor_footer() -> egui::Panel {
    egui::Panel::bottom("code-editor-footer")
        .show_separator_line(true)
        .frame(Frame::new().fill(p().ground).inner_margin(Margin::symmetric(12, 4)))
}

fn editor_frame() -> Frame {
    Frame::new().fill(p().code_bg).inner_margin(EDITOR_CONTENT_MARGIN)
}

const LARGE_EDIT_BYTES: usize = 200 * 1024;
const MASTER_DETAIL: f32 = 720.0;
const COUNTS_MIN: f32 = 220.0;
pub(super) const OVERLAY_BELOW: f32 = 900.0;
const AUTOSAVE_DELAY: Duration = Duration::from_millis(450);
const AUTOSAVE_FOLLOWUP: Duration = Duration::from_millis(250);
const WATCH_INTERVAL: Duration = Duration::from_secs(2);
const IDLE_AFTER: Duration = Duration::from_secs(30);
const IDLE_GIT_EVERY: Duration = Duration::from_secs(10);
const SAVED_BADGE_SECS: u64 = 2;

struct Reviewer {
    own: Provider,
    last: Option<(Item, bool)>,
}

type Picked = ((Option<String>, String, usize), usize, usize, String, egui::Pos2);

fn picked_id() -> egui::Id {
    egui::Id::new("editor-selection")
}

fn quote(path: &str, from: usize, to: usize, code: &str) -> String {
    let longest = code.split(|c| c != '`').map(str::len).max().unwrap_or(0);
    let fence = "`".repeat((longest + 1).max(3));
    let lines = if from == to { format!("line {from}") } else { format!("lines {from}-{to}") };
    format!("`{path}` {lines}:\n{fence}\n{}\n{fence}\n", code.trim_end())
}

fn file_mark(name: &str) -> (&'static str, Color32) {
    let lower = name.to_ascii_lowercase();
    let extension = lower.rsplit_once('.').map_or("", |(_, extension)| extension);
    match (lower.as_str(), extension) {
        ("claude.md", _) => (icon::ASTERISK, p().orange),
        (".gitignore" | ".gitattributes" | ".gitmodules", _) => (icon::GIT_BRANCH, p().bad),
        (_, "rs") => (icon::FILE_RS, p().orange),
        (_, "md" | "mdx") => (icon::FILE_MD, p().good),
        (_, "sh" | "bash" | "zsh" | "fish") => (icon::TERMINAL, p().good),
        (_, "py") => (icon::FILE_PY, p().link),
        (_, "ts") => (icon::FILE_TS, p().link),
        (_, "tsx") => (icon::FILE_TSX, p().link),
        (_, "jsx") => (icon::FILE_JSX, p().link),
        (_, "go" | "c" | "h" | "cpp" | "hpp") => (icon::FILE_CODE, p().link),
        (_, "js" | "mjs" | "cjs") => (icon::FILE_JS, p().warn),
        (_, "json" | "jsonl") => (icon::BRACKETS_CURLY, p().warn),
        (_, "html") => (icon::FILE_HTML, p().orange),
        (_, "swift" | "kt" | "java" | "rb") => (icon::FILE_CODE, p().orange),
        (_, "css" | "scss") => (icon::FILE_CSS, p().merged),
        (_, "yml" | "yaml") => (icon::GEAR_SIX, p().merged),
        (_, "svg" | "png" | "jpg" | "jpeg" | "gif" | "webp" | "ico") => (icon::IMAGE, p().merged),
        (_, "toml" | "ini" | "conf") => (icon::GEAR, p().muted),
        (_, "lock") => (icon::LOCK, p().faint),
        (_, "txt") => (icon::FILE_TEXT, p().muted),
        _ if lower.starts_with("license") => (icon::FILE_TEXT, p().muted),
        _ => (icon::FILE, p().faint),
    }
}

const TAB_WIDTH: f32 = 44.0;
const TAB_SNUG: f32 = 30.0;
const TAB_MIN: f32 = 24.0;
const BESIDE_TITLE: f32 = 176.0;

#[derive(Clone, Debug, PartialEq, Eq)]
struct FileSig {
    len: u64,
    modified: Option<SystemTime>,
}

struct LoadedFile {
    text: String,
    sig: Option<FileSig>,
}

#[derive(Debug)]
enum SaveErr {
    Conflict,
    Msg(String),
}

struct Draft {
    saved: String,
    buffer: String,
    sig: Option<FileSig>,
    conflict: bool,
}

struct PendingWrite {
    root: String,
    path: String,
    expected: String,
    text: String,
    force: bool,
}

struct SaveJob {
    root: String,
    path: String,
    written: String,
    result: Job<Result<Option<FileSig>, SaveErr>>,
    handle: Option<std::thread::JoinHandle<()>>,
}

/// Active tab in the resizable right-hand panel.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum RightTab {
    #[default]
    Launcher,
    Overview,
    Changes,
    Code,
    Terminal,
    Preview,
    GitHistory,
    Agents,
    Pulls,
    SideChat,
    Beside,
}

impl RightTab {
    #[cfg(test)]
    const SURFACES: [Self; 9] =
        [Self::SideChat, Self::Agents, Self::Overview, Self::Code, Self::Changes, Self::GitHistory, Self::Pulls, Self::Terminal, Self::Preview];

    fn of_project(self) -> bool {
        matches!(self, Self::Changes | Self::GitHistory | Self::Pulls | Self::SideChat)
    }

    fn describe(self) -> (&'static str, &'static str, &'static str) {
        match self {
            Self::Launcher => ("New", icon::PLUS, "tab-new"),
            Self::Overview => ("Overview", icon::INFO, "tab-overview"),
            Self::Changes => ("Changes", icon::GIT_DIFF, "tab-changes"),
            Self::GitHistory => ("Git history", icon::GIT_BRANCH, "tab-git-history"),
            Self::Code => ("Files", icon::FILE_CODE, "tab-code"),
            Self::Terminal => ("Terminal", icon::TERMINAL, "tab-terminal"),
            Self::Preview => ("Preview", icon::GLOBE, "tab-preview"),
            Self::Agents => ("Agents", icon::ROBOT, "tab-agents"),
            Self::Pulls => ("Pull requests", icon::GIT_PULL_REQUEST, "tab-pulls"),
            Self::SideChat => ("Side chat", icon::CHAT_CIRCLE, "tab-side-chat"),
            Self::Beside => ("Chat beside", icon::CHATS, "tab-beside"),
        }
    }
}

type ReloadJob = (String, String, Job<Result<LoadedFile, String>>);

type TreeRow = (usize, bool, String, String);
const TREE_ROWS: usize = 5_000;

struct Tree {
    drafts: Vec<String>,
    query: String,
    collapsed: HashSet<String>,
    rows: Arc<Vec<TreeRow>>,
}

#[derive(Clone, Debug, PartialEq)]
struct Hit {
    path: String,
    line: usize,
    text: String,
    mark: Option<std::ops::Range<usize>>,
    large: bool,
}

type Hits = (Vec<Hit>, bool);

struct Search {
    root: String,
    words: String,
    due: Instant,
    stop: Arc<AtomicBool>,
    job: Option<Job<Hits>>,
    found: Option<Arc<Hits>>,
}

impl Drop for Search {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

fn find_hits(root: &str, words: &str, stop: &AtomicBool) -> Hits {
    let found = crate::git::grep(root, words, crate::git::READ_TIMEOUT, stop);
    let large = |path: &str| std::fs::symlink_metadata(std::path::Path::new(root).join(path)).is_ok_and(|meta| meta.len() > MAX_EDIT_BYTES);
    let hits = found.hits.into_iter().map(|hit| {
        let (text, mark) = crate::git::around(&hit.text, words);
        Hit { large: large(&hit.path), path: hit.path, line: hit.line, text, mark }
    });
    (hits.collect(), found.more)
}

fn word_near(text: &str, line: usize, words: &str) -> std::ops::Range<usize> {
    let (mut seen, mut at) = (0_usize, 1_usize);
    let found = super::syntax::find_matches(text, words).into_iter().map(|(start, end)| {
        at += text[seen..start].matches('\n').count();
        seen = start;
        (at.abs_diff(line), start, end)
    }).min_by_key(|found| found.0);
    let (start, end) = found.map_or_else(|| {
        let start: usize = text.split_inclusive('\n').take(line.saturating_sub(1)).map(str::len).sum();
        (start, start)
    }, |(_, start, end)| (start, end));
    let chars = |at: usize| text[..at].chars().count();
    chars(start)..chars(end)
}

fn marked(text: &str, mark: Option<std::ops::Range<usize>>, font: egui::FontId, color: Color32) -> egui::text::LayoutJob {
    let plain = egui::text::TextFormat::simple(font, color);
    let mark = mark.filter(|mark| text.get(mark.clone()).is_some()).unwrap_or(0..0);
    let lit = egui::text::TextFormat { color: p().text, background: p().find_highlight(false).0, ..plain.clone() };
    let mut job = egui::text::LayoutJob::default();
    job.append(&text[..mark.start], 0.0, plain.clone());
    job.append(&text[mark.clone()], 0.0, lit);
    job.append(&text[mark.end..], 0.0, plain);
    job
}

fn faint_folder(ui: &mut Ui, path: &str) {
    if let Some((folder, _)) = path.rsplit_once('/') {
        ui.add(egui::Label::new(RichText::new(folder).size(13.0).color(p().faint)).truncate());
    }
}

/// State for the right-hand panel (Overview metadata, git Changes, and visual Code editor).
#[derive(Default)]
pub(super) struct CodeEditor {
    pub(super) tab: RightTab,
    pub(super) opened: Vec<RightTab>,
    pub(super) expanded: bool,
    tree_hidden: bool,
    files_hidden: bool,
    root: Option<String>,
    pub(super) branch: Option<String>,
    pub(super) branch_root: Option<String>,
    pub(super) branch_at: Option<Instant>,
    branch_job: Option<(String, Job<Option<String>>)>,
    files: Vec<String>,
    files_loaded: bool,
    files_job: Option<(String, Job<Vec<String>>)>,
    filter: String,
    filter_focus: bool,
    search: Option<Search>,
    picked: usize,
    jump: Option<(String, usize, String)>,
    collapsed_dirs: HashSet<String>,
    /// Dropped whenever `files` changes; the rest of its key is compared each frame.
    tree: Option<Tree>,
    pub(super) open_tabs: Vec<String>,
    pub(super) open_path: Option<String>,
    saved: String,
    pub(super) buffer: String,
    buffer_rev: usize,
    disk_sig: Option<FileSig>,
    conflict: bool,
    /// Unsaved drafts kept per `(root, path)` so switching tabs/files/threads never loses edits.
    drafts: HashMap<(String, String), Draft>,
    recovery_pending: bool,
    pending_writes: VecDeque<PendingWrite>,
    /// Files whose latest background save failed or hit an external conflict.
    failed_saves: HashSet<(String, String)>,
    load_error: bool,
    load_job: Option<(String, Job<Result<LoadedFile, String>>)>,
    save_job: Option<SaveJob>,
    watch_at: Option<Instant>,
    watch_job: Option<(String, String, Job<Option<FileSig>>)>,
    reload_job: Option<ReloadJob>,
    reloaded_at: Option<Instant>,
    save_at: Option<Instant>,
    saved_at: Option<Instant>,
    note: Option<(bool, String)>,
    line_count: usize,
    lines_dirty: bool,
    find_open: bool,
    find_focus: bool,
    find_scroll: bool,
    find_query: String,
    find_idx: usize,
    cached_find_key: (String, usize, bool),
    cached_matches: Vec<(usize, usize)>,
    cursor_pos: (usize, usize),
}

impl CodeEditor {
    fn tree_rows(&mut self) -> Arc<Vec<TreeRow>> {
        let query = self.filter.trim().to_lowercase();
        let drafts: BTreeSet<&str> = self.drafts.keys()
            .filter(|(root, _)| self.root.as_ref() == Some(root))
            .map(|(_, path)| path.as_str())
            .collect();
        if let Some(tree) = &self.tree
            && tree.query == query
            && tree.collapsed == self.collapsed_dirs
            && tree.drafts.iter().map(String::as_str).eq(drafts.iter().copied())
        {
            return tree.rows.clone();
        }
        let files = drafts.iter().copied()
            .chain(self.files.iter().map(String::as_str).filter(|path| !drafts.contains(path)));
        let name = |path: &str| path.rsplit('/').next().unwrap_or(path).to_string();
        let mut rows: Vec<TreeRow> = Vec::new();
        if !query.is_empty() {
            for f in files.filter(|f| f.to_lowercase().contains(&query)).take(250) {
                rows.push((0, false, f.to_string(), name(f)));
            }
        } else {
            // Hierarchical collapsible directory tree sorted folders-first.
            let mut children: HashMap<&str, (BTreeSet<&str>, Vec<&str>)> = HashMap::new();
            for path in files {
                let mut parent = "";
                for (end, _) in path.match_indices('/') {
                    children.entry(parent).or_default().0.insert(&path[..end]);
                    parent = &path[..end];
                }
                children.entry(parent).or_default().1.push(path);
            }
            fn walk(
                dir: &str,
                depth: usize,
                children: &mut HashMap<&str, (BTreeSet<&str>, Vec<&str>)>,
                collapsed: &HashSet<String>,
                out: &mut Vec<TreeRow>,
            ) {
                if out.len() >= TREE_ROWS {
                    return;
                }
                let Some((dirs, mut files)) = children.remove(dir) else { return };
                for d in dirs {
                    out.push((depth, true, d.to_string(), d.rsplit('/').next().unwrap_or(d).to_string()));
                    if !collapsed.contains(d) {
                        walk(d, depth + 1, children, collapsed, out);
                    }
                }
                files.sort_unstable();
                for f in files {
                    out.push((depth, false, f.to_string(), f.rsplit('/').next().unwrap_or(f).to_string()));
                }
            }
            walk("", 0, &mut children, &self.collapsed_dirs, &mut rows);
            rows.truncate(TREE_ROWS);
        }
        let rows = Arc::new(rows);
        let drafts = drafts.into_iter().map(str::to_string).collect();
        self.tree = Some(Tree { drafts, query, collapsed: self.collapsed_dirs.clone(), rows: rows.clone() });
        rows
    }

    fn look(&mut self, ctx: &egui::Context) -> Option<Arc<Hits>> {
        let words = self.filter.trim();
        let Some(root) = self.root.as_ref().filter(|_| words.chars().count() >= 3) else {
            self.search = None;
            return None;
        };
        if self.search.as_ref().is_none_or(|search| search.words != words || search.root != *root) {
            let due = Instant::now() + SEARCH_PAUSE;
            self.search = Some(Search { root: root.clone(), words: words.to_owned(), due, stop: Arc::default(), job: None, found: None });
        }
        let search = self.search.as_mut()?;
        if let Some(hits) = search.job.as_ref().and_then(details::take) {
            (search.job, search.found) = (None, Some(Arc::new(hits)));
        } else if search.job.is_none() && search.found.is_none() {
            let left = search.due.saturating_duration_since(Instant::now());
            if left.is_zero() {
                let (root, words, stop) = (search.root.clone(), search.words.clone(), search.stop.clone());
                search.job = Some(spawn_job(ctx, move || find_hits(&root, &words, &stop)));
            } else {
                ctx.request_repaint_after(left);
            }
        }
        search.found.clone()
    }

    pub(super) fn find_in_files(&mut self, ctx: &egui::Context) {
        self.tab = RightTab::Code;
        if !self.expanded && self.open_path.is_some() {
            self.stash_draft();
            self.flush_current(ctx, false);
            (self.open_path, self.load_job, self.note) = (None, None, None);
            (self.load_error, self.find_open) = (false, false);
        }
        (self.tree_hidden, self.filter_focus) = (false, true);
        self.filter.clear();
    }

    pub(super) fn open_find(&mut self) {
        self.find_open = true;
        self.find_focus = true;
    }

    fn ensure_matches(&mut self) {
        if self.cached_find_key.0 == self.find_query && (self.cached_find_key.1, self.cached_find_key.2) == (self.buffer_rev, self.find_open) {
            return;
        }
        self.find_scroll |= self.cached_find_key.0 != self.find_query;
        self.cached_matches = if self.find_open && !self.find_query.trim().is_empty() {
            super::syntax::find_matches(&self.buffer, &self.find_query)
        } else {
            Vec::new()
        };
        self.cached_find_key = (self.find_query.clone(), self.buffer_rev, self.find_open);
        if self.cached_matches.is_empty() || self.find_idx >= self.cached_matches.len() {
            self.find_idx = 0;
        }
    }

    fn step_find(&mut self, forward: bool) {
        self.ensure_matches();
        let n = self.cached_matches.len();
        if n == 0 {
            return;
        }
        self.find_idx = if forward { (self.find_idx + 1) % n } else { (self.find_idx + n - 1) % n };
        self.find_scroll = true;
    }

    pub(super) fn is_dirty(&self) -> bool {
        self.open_path.is_some() && self.load_job.is_none() && !self.load_error && self.buffer != self.saved
    }

    pub(super) fn unsaved_roots(&self) -> Vec<PathBuf> {
        let open = self.root.as_ref().filter(|_| self.is_dirty());
        let waiting = self.pending_writes.iter().map(|write| &write.root).chain(self.save_job.iter().map(|job| &job.root));
        self.drafts.keys().map(|(root, _)| root).chain(open).chain(waiting).map(PathBuf::from).collect()
    }

    pub(super) fn has_attention(&self) -> bool {
        self.conflict || !self.failed_saves.is_empty() || self.drafts.values().any(|draft| draft.conflict)
    }

    fn count_lines(&mut self) {
        if std::mem::take(&mut self.lines_dirty) || self.line_count == 0 {
            self.line_count = self.buffer.split('\n').count();
        }
    }

    fn stash_draft(&mut self) {
        if let (Some(root), Some(path)) = (self.root.clone(), self.open_path.clone()) {
            if self.is_dirty() {
                self.drafts.insert(
                    (root, path),
                    Draft {
                        saved: self.saved.clone(),
                        buffer: self.buffer.clone(),
                        sig: self.disk_sig.clone(),
                        conflict: self.conflict,
                    },
                );
            } else {
                self.drafts.remove(&(root, path));
            }
        }
    }

    pub(super) fn restore_recovery(&mut self, store: &Store) -> Result<Vec<String>, String> {
        let recovered = store.load_editor_drafts()?;
        let count = recovered.len();
        self.recovery_pending = count > 0;
        let mut files = Vec::new();
        for EditorDraft { root, path, saved, buffer } in recovered {
            let disk = read_draft_disk(&root, &path, saved.len().max(buffer.len()));
            if disk.as_ref().is_some_and(|(bytes, _)| bytes.as_slice() == buffer.as_bytes()) {
                continue;
            }
            let conflict = disk.as_ref().is_none_or(|(bytes, _)| bytes.as_slice() != saved.as_bytes());
            let sig = disk.map(|(_, sig)| sig);
            // A removed worktree may come back, so its draft is kept but not announced on every launch.
            if std::path::Path::new(&root).is_dir() {
                files.push(path.clone());
            }
            self.drafts.insert((root, path), Draft { saved, buffer, sig, conflict });
        }
        if files.len() != count
            && let Err(error) = self.persist_recovery(store)
        {
            eprintln!("leo: could not update editor draft recovery: {error}");
        }
        files.sort();
        Ok(files)
    }

    fn persist_recovery(&mut self, store: &Store) -> Result<(), String> {
        self.stash_draft();
        let drafts: Vec<_> = self.drafts.iter()
            .filter(|((root, path), draft)| read_draft_disk(root, path, draft.buffer.len())
                .is_none_or(|(bytes, _)| bytes.as_slice() != draft.buffer.as_bytes()))
            .map(|((root, path), draft)| EditorDraft {
                root: root.clone(),
                path: path.clone(),
                saved: draft.saved.clone(),
                buffer: draft.buffer.clone(),
            })
            .collect();
        store.save_editor_drafts(&drafts)?;
        self.recovery_pending = !drafts.is_empty();
        Ok(())
    }

    fn enqueue_write(&mut self, root: String, path: String, expected: String, text: String, force: bool) {
        if let Some(existing) = self.pending_writes.iter_mut().find(|w| w.root == root && w.path == path) {
            existing.text = text;
            existing.force |= force;
            return;
        }
        self.pending_writes.push_back(PendingWrite { root, path, expected, text, force });
    }

    fn pump_writes(&mut self, ctx: &egui::Context) {
        if self.save_job.is_some() {
            return;
        }
        let Some(req) = self.pending_writes.pop_front() else { return };
        let result = Job::default();
        let worker_slot = result.clone();
        let ctx_bg = ctx.clone();
        let root_job = req.root.clone();
        let path_job = req.path.clone();
        let expected_job = req.expected;
        let text_job = req.text.clone();
        let force_job = req.force;
        let handle = std::thread::spawn(move || {
            let expected = (!force_job).then_some(expected_job.as_str());
            let res = write_editable_file(&root_job, &path_job, expected, &text_job);
            *worker_slot.lock().unwrap_or_else(|e| e.into_inner()) = Some(res);
            ctx_bg.request_repaint();
        });
        self.save_job = Some(SaveJob {
            root: req.root,
            path: req.path,
            written: req.text,
            result,
            handle: Some(handle),
        });
    }

    pub(super) fn flush_sync(&mut self) {
        // Wait for any in-flight background write first so it can never land after a newer flush_sync write.
        if let Some(mut job) = self.save_job.take() {
            if let Some(handle) = job.handle.take() {
                let _ = handle.join();
            }
            if let Some(res) = job.result.lock().unwrap_or_else(|e| e.into_inner()).take() {
                self.apply_save_result(job.root, job.path, job.written, res);
            }
        }
        self.stash_draft();
        let drafts = std::mem::take(&mut self.drafts);
        for ((root, path), draft) in &drafts {
            if !draft.conflict {
                self.enqueue_write(root.clone(), path.clone(), draft.saved.clone(), draft.buffer.clone(), false);
            }
        }
        self.drafts = drafts;
        while let Some(w) = self.pending_writes.pop_front() {
            let expected = (!w.force).then_some(w.expected.as_str());
            let res = write_editable_file(&w.root, &w.path, expected, &w.text);
            self.apply_save_result(w.root, w.path, w.text, res);
        }
    }

    fn flush_current(&mut self, ctx: &egui::Context, force: bool) -> bool {
        if !self.is_dirty() || (self.conflict && !force) {
            return false;
        }
        let (Some(root), Some(rel)) = (self.root.clone(), self.open_path.clone()) else { return false };
        self.save_at = None;
        self.enqueue_write(root, rel, self.saved.clone(), self.buffer.clone(), force);
        self.pump_writes(ctx);
        true
    }

    fn apply_save_result(&mut self, root: String, path: String, written: String, res: Result<Option<FileSig>, SaveErr>) -> bool {
        let key = (root.clone(), path.clone());
        let is_current = self.root.as_deref() == Some(root.as_str()) && self.open_path.as_deref() == Some(path.as_str());
        match res {
            Ok(new_sig) => {
                self.failed_saves.remove(&key);
                if is_current {
                    self.saved = written;
                    self.disk_sig = new_sig;
                    self.conflict = false;
                    self.saved_at = Some(Instant::now());
                    self.reloaded_at = None;
                    if self.buffer == self.saved {
                        self.note = None;
                        self.save_at = None;
                        self.drafts.remove(&key);
                    } else {
                        self.save_at = Some(Instant::now() + AUTOSAVE_FOLLOWUP);
                    }
                } else if self.drafts.get(&key).is_some_and(|d| d.buffer == written) {
                    self.drafts.remove(&key);
                } else if let Some(d) = self.drafts.get_mut(&key) {
                    d.saved = written;
                    d.sig = new_sig;
                    d.conflict = false;
                }
                true
            }
            Err(SaveErr::Conflict) => {
                self.failed_saves.insert(key.clone());
                if is_current {
                    self.conflict = true;
                    self.save_at = None;
                    self.note = Some((true, "File changed on disk — choose Reload or Overwrite".into()));
                } else if let Some(d) = self.drafts.get_mut(&key) {
                    d.conflict = true;
                }
                false
            }
            Err(SaveErr::Msg(e)) => {
                self.failed_saves.insert(key);
                if is_current {
                    self.save_at = None;
                    self.note = Some((true, e));
                }
                false
            }
        }
    }

    fn reset_root(&mut self, ctx: &egui::Context, root: Option<String>) {
        if self.root != root {
            self.stash_draft();
            self.flush_current(ctx, false);
            self.root = root;
            self.files.clear();
            self.tree = None;
            self.files_loaded = false;
            self.files_job = None;
            self.open_path = None;
            self.open_tabs.clear();
            self.collapsed_dirs.clear();
            self.find_open = false;
            self.find_focus = false;
            self.find_query.clear();
            self.find_idx = 0;
            self.cached_matches.clear();
            self.buffer_rev = self.buffer_rev.wrapping_add(1);
            self.saved.clear();
            self.buffer.clear();
            self.disk_sig = None;
            self.conflict = false;
            self.load_error = false;
            self.load_job = None;
            self.watch_at = None;
            self.watch_job = None;
            self.reload_job = None;
            self.reloaded_at = None;
            self.save_at = None;
            self.saved_at = None;
            self.note = None;
            self.line_count = 0;
            self.lines_dirty = true;
        }
    }

    fn poll(&mut self, ctx: &egui::Context) -> bool {
        if let Some((root, files)) = self
            .files_job
            .as_ref()
            .and_then(|(r, slot)| slot.lock().unwrap_or_else(|e| e.into_inner()).take().map(|f| (r, f)))
        {
            if self.root.as_ref() == Some(root) {
                self.files = files;
                self.tree = None;
                self.files_loaded = true;
            }
            self.files_job = None;
        }
        if let Some((path, res)) = self
            .load_job
            .as_ref()
            .and_then(|(p, slot)| slot.lock().unwrap_or_else(|e| e.into_inner()).take().map(|res| (p.clone(), res)))
        {
            if self.open_path.as_deref() == Some(path.as_str()) {
                match res {
                    Ok(loaded) => {
                        self.saved = loaded.text.clone();
                        self.buffer = loaded.text;
                        self.buffer_rev = self.buffer_rev.wrapping_add(1);
                        self.disk_sig = loaded.sig;
                        self.conflict = false;
                        self.load_error = false;
                        self.save_at = None;
                        self.watch_at = Some(Instant::now());
                        self.note = None;
                        self.lines_dirty = true;
                    }
                    Err(e) => {
                        self.saved.clear();
                        self.buffer.clear();
                        self.disk_sig = None;
                        self.conflict = false;
                        self.load_error = true;
                        self.save_at = None;
                        self.note = Some((true, e));
                        self.lines_dirty = true;
                    }
                }
            }
            self.load_job = None;
        }
        let finished = self.save_job.as_ref().and_then(|job| {
            job.result
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .take()
                .map(|res| (job.root.clone(), job.path.clone(), job.written.clone(), res))
        });
        let mut saved_ok = false;
        if let Some((root, path, written, res)) = finished {
            if let Some(mut job) = self.save_job.take()
                && let Some(handle) = job.handle.take()
            {
                let _ = handle.join();
            }
            saved_ok = self.apply_save_result(root, path, written, res);
            self.pump_writes(ctx);
        }
        if let Some((root, path, sig)) = self
            .watch_job
            .as_ref()
            .and_then(|(r, p, slot)| slot.lock().unwrap_or_else(|e| e.into_inner()).take().map(|s| (r.clone(), p.clone(), s)))
        {
            self.watch_job = None;
            if self.root.as_deref() == Some(root.as_str())
                && self.open_path.as_deref() == Some(path.as_str())
                && sig.is_some()
                && sig != self.disk_sig
            {
                if self.is_dirty() {
                    self.conflict = true;
                    self.save_at = None;
                    self.failed_saves.insert((root, path));
                    self.note = Some((true, "File changed on disk — choose Reload or Overwrite".into()));
                } else if self.reload_job.is_none() && self.save_job.is_none() {
                    let (r_job, p_job) = (root.clone(), path.clone());
                    self.reload_job = Some((root, path, spawn_job(ctx, move || read_editable_file(&r_job, &p_job))));
                }
            }
        }
        if let Some((root, path, res)) = self
            .reload_job
            .as_ref()
            .and_then(|(r, p, slot)| slot.lock().unwrap_or_else(|e| e.into_inner()).take().map(|res| (r.clone(), p.clone(), res)))
        {
            self.reload_job = None;
            if self.root.as_deref() == Some(root.as_str())
                && self.open_path.as_deref() == Some(path.as_str())
                && let Ok(loaded) = res
            {
                if !self.is_dirty() {
                    if loaded.text != self.saved {
                        self.saved = loaded.text.clone();
                        self.buffer = loaded.text;
                        self.buffer_rev = self.buffer_rev.wrapping_add(1);
                        self.lines_dirty = true;
                        self.reloaded_at = Some(Instant::now());
                        self.saved_at = None;
                    }
                    self.disk_sig = loaded.sig;
                    self.conflict = false;
                    self.failed_saves.remove(&(root, path));
                    self.note = None;
                } else if loaded.text != self.saved {
                    self.conflict = true;
                    self.save_at = None;
                    self.failed_saves.insert((root, path));
                    self.note = Some((true, "File changed on disk — choose Reload or Overwrite".into()));
                }
            }
        }
        saved_ok
    }
}

fn reveal_in_finder(path: String) {
    std::thread::spawn(move || {
        let _ = std::process::Command::new("open").arg("-R").arg(path).status();
    });
}

fn file_sig(meta: &std::fs::Metadata) -> FileSig {
    FileSig { len: meta.len(), modified: meta.modified().ok() }
}

fn resolve_inside(root: &str, rel: &str) -> Result<std::path::PathBuf, String> {
    let base = std::fs::canonicalize(root).map_err(|e| format!("Cannot open project root: {e}"))?;
    let target = std::fs::canonicalize(base.join(rel)).map_err(|e| format!("Cannot open {rel}: {e}"))?;
    if !target.starts_with(&base) {
        return Err("Refused to open a path outside the project".into());
    }
    Ok(target)
}

fn stat_sig(root: &str, rel: &str) -> Option<FileSig> {
    let path = resolve_inside(root, rel).ok()?;
    let meta = std::fs::metadata(&path).ok()?;
    meta.is_file().then(|| file_sig(&meta))
}

fn read_draft_disk(root: &str, rel: &str, limit: usize) -> Option<(Vec<u8>, FileSig)> {
    let path = resolve_inside(root, rel).ok()?;
    let meta = std::fs::metadata(&path).ok()?;
    if !meta.is_file() || meta.len() > limit as u64 {
        return None;
    }
    let mut bytes = Vec::new();
    std::fs::File::open(path).ok()?.take(limit as u64 + 1).read_to_end(&mut bytes).ok()?;
    Some((bytes, file_sig(&meta)))
}

fn read_editable_file(root: &str, rel: &str) -> Result<LoadedFile, String> {
    let path = resolve_inside(root, rel)?;
    let meta = std::fs::metadata(&path).map_err(|e| e.to_string())?;
    if !meta.is_file() {
        return Err("Not a regular file".into());
    }
    if meta.len() > MAX_EDIT_BYTES {
        return Err(format!("File is too large to edit inline ({} KB; limit 1024 KB)", meta.len() / 1024));
    }
    let sig = Some(file_sig(&meta));
    let bytes = std::fs::read(&path).map_err(|e| e.to_string())?;
    if bytes.contains(&0) {
        return Err("Binary file cannot be edited as text".into());
    }
    let text = String::from_utf8(bytes).map_err(|_| "File is not valid UTF-8".to_string())?;
    Ok(LoadedFile { text, sig })
}

fn write_editable_file(root: &str, rel: &str, expected: Option<&str>, text: &str) -> Result<Option<FileSig>, SaveErr> {
    use std::io::Write;
    let base = std::fs::canonicalize(root).map_err(|e| SaveErr::Msg(format!("Cannot open project root: {e}")))?;
    let path = resolve_inside(root, rel).map_err(SaveErr::Msg)?;
    let meta = std::fs::metadata(&path).map_err(|e| SaveErr::Msg(format!("Cannot stat {rel}: {e}")))?;
    if !meta.is_file() {
        return Err(SaveErr::Msg("Refused to overwrite a non-regular file".into()));
    }
    if let Some(expected_text) = expected {
        let on_disk = std::fs::read(&path).map_err(|e| SaveErr::Msg(format!("Save failed: {e}")))?;
        if on_disk != expected_text.as_bytes() {
            return Err(SaveErr::Conflict);
        }
    }
    let perms = meta.permissions();
    let dir = path.parent().ok_or_else(|| SaveErr::Msg("Invalid file path".into()))?;
    let tmp = dir.join(format!(".leo-save-{}.tmp", uuid::Uuid::new_v4()));
    let write_res = (|| -> std::io::Result<()> {
        let mut f = std::fs::OpenOptions::new().write(true).create_new(true).open(&tmp)?;
        f.write_all(text.as_bytes())?;
        let _ = f.set_permissions(perms);
        f.sync_all()?;
        // Re-check canonical parent immediately before rename to narrow symlink-swap windows.
        if !std::fs::canonicalize(dir)?.starts_with(&base) {
            return Err(std::io::Error::new(std::io::ErrorKind::PermissionDenied, "directory escaped project root"));
        }
        std::fs::rename(&tmp, &path)
    })();
    if let Err(e) = write_res {
        let _ = std::fs::remove_file(&tmp);
        return Err(SaveErr::Msg(format!("Save failed: {e}")));
    }
    Ok(std::fs::metadata(&path).ok().map(|m| file_sig(&m)))
}

pub(super) type Drafted = Result<(String, String), String>;

#[derive(Clone, Default)]
pub(super) struct PrForm {
    title: String,
    body: String,
    base: Option<String>,
    base_job: Option<Job<Option<String>>>,
}

impl PrForm {
    pub(super) fn reading(base: Job<Option<String>>) -> Self {
        Self { base_job: Some(base), ..Default::default() }
    }
}

impl App {
    pub(super) fn save_editor_recovery(&mut self) {
        if let Err(error) = self.editor.persist_recovery(&self.core.store) {
            eprintln!("leo: could not save editor draft recovery: {error}");
            self.core.log_event("editor_draft_recovery_error", "", serde_json::json!({ "error": error }));
        }
    }

    /// Open a project-relative file in the right panel's Code editor.
    pub(super) fn open_in_editor(&mut self, ctx: &egui::Context, rel: String) {
        self.show_changes = true;
        self.editor.tab = RightTab::Code;
        let root = self.code_dir();
        self.editor.reset_root(ctx, root.clone());
        self.editor.jump = None;
        let Some(root) = root else { return };
        if self.editor.root.as_deref() == Some(root.as_str()) && self.editor.open_path.as_deref() == Some(rel.as_str()) {
            return;
        }
        self.editor.stash_draft();
        self.editor.flush_current(ctx, false);
        self.editor.open_path = Some(rel.clone());
        if !self.editor.open_tabs.contains(&rel) {
            self.editor.open_tabs.push(rel.clone());
        }
        self.editor.buffer_rev = self.editor.buffer_rev.wrapping_add(1);
        self.editor.load_error = false;
        self.editor.save_at = None;
        self.editor.saved_at = None;
        self.editor.reloaded_at = None;
        self.editor.watch_at = None;
        self.editor.watch_job = None;
        self.editor.reload_job = None;
        self.editor.lines_dirty = true;
        if let Some(draft) = self.editor.drafts.remove(&(root.clone(), rel.clone())) {
            self.editor.saved = draft.saved;
            self.editor.buffer = draft.buffer;
            self.editor.disk_sig = draft.sig;
            self.editor.conflict = draft.conflict;
            self.editor.load_job = None;
            if draft.conflict {
                self.editor.note = Some((true, "File changed on disk — choose Reload or Overwrite".into()));
            } else {
                self.editor.save_at = Some(Instant::now() + AUTOSAVE_FOLLOWUP);
                self.editor.note = Some((false, "Restored draft — auto-saving…".into()));
            }
            return;
        }
        self.editor.saved.clear();
        self.editor.buffer.clear();
        self.editor.disk_sig = None;
        self.editor.conflict = false;
        self.editor.note = None;
        self.editor.load_job = Some((rel.clone(), spawn_job(ctx, move || read_editable_file(&root, &rel))));
    }

    fn open_hit(&mut self, ctx: &egui::Context, hit: Hit) {
        if !hit.large {
            let words = self.editor.filter.trim().to_owned();
            self.open_in_editor(ctx, hit.path.clone());
            self.editor.jump = Some((hit.path, hit.line, words));
            return;
        }
        let Some(root) = self.editor.root.clone() else { return };
        let app = self.editors().first().copied();
        self.toast(app.map_or("Large file. Shown in Finder".to_owned(), |app| format!("Large file. Opens in {}", details::editor_name(app))));
        std::thread::spawn(move || {
            let Ok(path) = resolve_inside(&root, &hit.path) else { return };
            let path = path.to_string_lossy().into_owned();
            match app {
                Some(app) => details::open_in(Some(app), path),
                None => reveal_in_finder(path),
            }
        });
    }

    /// Cached current git branch for the focused thread/project; never blocks the UI thread.
    pub(super) fn poll_branch(&mut self, ctx: &egui::Context) -> Option<&str> {
        let dir = self.git_dir();
        if self.editor.branch_root != dir {
            self.editor.branch_root = dir.clone();
            self.editor.branch = None;
            self.editor.branch_at = None;
            self.editor.branch_job = None;
        }
        if let Some((path, branch)) = self
            .editor
            .branch_job
            .as_ref()
            .and_then(|(p, slot)| slot.lock().unwrap_or_else(|e| e.into_inner()).take().map(|b| (p.clone(), b)))
        {
            if self.editor.branch_root.as_deref() == Some(path.as_str()) {
                self.editor.branch = branch;
            }
            self.editor.branch_job = None;
        }
        let focused = ctx.input(|i| i.viewport().focused != Some(false));
        if (focused || self.editor.branch_at.is_none())
            && self.editor.branch_job.is_none()
            && let Some(path) = dir
            && self.editor.branch_at.is_none_or(|at| at.elapsed() >= Duration::from_secs(10))
        {
            self.editor.branch_at = Some(Instant::now());
            let cwd = path.clone();
            self.editor.branch_job = Some((path, spawn_job(ctx, move || crate::git::current_branch(&cwd))));
        }
        self.editor.branch.as_deref()
    }

    fn refresh_editor_files(&mut self, ctx: &egui::Context) {
        let Some(root) = self.editor.root.clone() else { return };
        if self.editor.files_job.is_none() {
            self.editor.files_job = Some((root.clone(), spawn_job(ctx, move || crate::graph::every_file(&root))));
        }
    }

    pub(super) fn tick_editor(&mut self, ctx: &egui::Context) {
        if self.editor.poll(ctx) {
            self.changes_at = None;
            if self.editor.recovery_pending {
                self.save_editor_recovery();
            }
        }
        if self.editor.is_dirty() && !self.editor.conflict && self.editor.save_job.is_none()
            && let Some(at) = self.editor.save_at
        {
            let now = Instant::now();
            if now >= at {
                if self.editor.flush_current(ctx, false) {
                    self.changes_at = None;
                }
            } else {
                ctx.request_repaint_after(at - now);
            }
        }
        if let (Some(root), Some(path)) = (self.editor.root.clone(), self.editor.open_path.clone())
            && self.editor.load_job.is_none()
            && !self.editor.load_error
            && self.editor.save_job.is_none()
            && self.editor.watch_job.is_none()
            && self.editor.reload_job.is_none()
            && self.editor.disk_sig.is_some()
            && !self.editor.conflict
            && ctx.input(|i| i.viewport().focused != Some(false))
            && self.editor.watch_at.is_none_or(|at| at.elapsed() >= WATCH_INTERVAL)
        {
            self.editor.watch_at = Some(Instant::now());
            let (r_job, p_job) = (root.clone(), path.clone());
            self.editor.watch_job = Some((root, path, spawn_job(ctx, move || stat_sig(&r_job, &p_job))));
        }
        if let Some(saved_at) = self.editor.saved_at {
            let left = Duration::from_secs(SAVED_BADGE_SECS).saturating_sub(saved_at.elapsed());
            if left.is_zero() {
                self.editor.saved_at = None;
            } else {
                ctx.request_repaint_after(left);
            }
        }
        if let Some(reloaded_at) = self.editor.reloaded_at {
            let left = Duration::from_secs(SAVED_BADGE_SECS).saturating_sub(reloaded_at.elapsed());
            if left.is_zero() {
                self.editor.reloaded_at = None;
            } else {
                ctx.request_repaint_after(left);
            }
        }
    }

    fn file_tools(&mut self, ui: &mut Ui, rel: &str, can_revert: bool) -> bool {
        let more = toggle_button(ui, icon::DOTS_THREE, "File tools", "", false);
        self.hot.insert("editor-tools", more.rect);
        let mut revert = false;
        egui::Popup::menu(&more).show(|ui| {
            menu_list(ui);
            let mut wrap = self.core.lock().settings.diff_wrap;
            let (toggled, at) = menu_switch(ui, "Wrap long lines", &mut wrap).inner;
            self.hot.insert("editor-wrap", at);
            if toggled {
                self.core.update(|st| st.settings.diff_wrap = wrap);
                ui.close();
            }
            if menu_item(ui, icon::COPY, "Copy path", "", p().text).clicked() {
                ui.ctx().copy_text(rel.to_owned());
                self.toast_as(Tone::Good, "Copied path");
                ui.close();
            }
            for app in self.editors().into_iter().map(Some).chain([None]) {
                let label = app.map_or("Show in Finder".to_owned(), |app| format!("Open in {}", details::editor_name(app)));
                let glyph = if app.is_some() { icon::ARROW_SQUARE_OUT } else { icon::FOLDER_OPEN };
                if menu_item(ui, glyph, &label, "", p().text).clicked() {
                    if let Some(root) = self.editor.root.clone() {
                        let rel = rel.to_owned();
                        std::thread::spawn(move || {
                            let Ok(path) = resolve_inside(&root, &rel) else { return };
                            let path = path.to_string_lossy().into_owned();
                            match app {
                                Some(app) => details::open_in(Some(app), path),
                                None => reveal_in_finder(path),
                            }
                        });
                    }
                    ui.close();
                }
            }
            if can_revert && menu_item(ui, icon::ARROW_COUNTER_CLOCKWISE, "Revert to the saved file", "", p().text).clicked() {
                revert = true;
                ui.close();
            }
        });
        revert
    }

    fn save_editor_file(&mut self, ctx: &egui::Context, force: bool) {
        if self.editor.flush_current(ctx, force) {
            self.changes_at = None;
        }
    }

    fn close_editor_tab(&mut self, ctx: &egui::Context, rel: &str) {
        let is_active = self.editor.open_path.as_deref() == Some(rel);
        if is_active {
            self.editor.stash_draft();
            if self.editor.flush_current(ctx, false) {
                self.changes_at = None;
            }
        }
        let pos = self.editor.open_tabs.iter().position(|t| t == rel);
        self.editor.open_tabs.retain(|t| t != rel);
        if !is_active {
            return;
        }
        let next = pos.and_then(|i| {
            self.editor.open_tabs.get(i).or_else(|| i.checked_sub(1).and_then(|j| self.editor.open_tabs.get(j)))
        }).cloned();
        if let Some(next_path) = next {
            self.editor.open_path = None;
            self.open_in_editor(ctx, next_path);
        } else {
            self.editor.open_path = None;
            self.editor.note = None;
            self.editor.load_error = false;
            self.editor.load_job = None;
            self.editor.watch_job = None;
            self.editor.reload_job = None;
            self.editor.reloaded_at = None;
            self.editor.disk_sig = None;
            self.editor.conflict = false;
            self.editor.save_at = None;
            self.editor.saved_at = None;
            self.editor.saved.clear();
            self.editor.buffer.clear();
            self.editor.buffer_rev = self.editor.buffer_rev.wrapping_add(1);
            self.editor.line_count = 0;
            self.editor.lines_dirty = true;
            self.editor.cursor_pos = (1, 1);
        self.editor.find_open = false;
        }
    }

    fn editor_tabs_bar(&mut self, ui: &mut Ui, ctx: &egui::Context) {
        if self.editor.open_tabs.is_empty() {
            return;
        }
        let mut switch_to = None;
        let mut close_tab = None;
        let root = self.editor.root.clone();
        Frame::new().fill(p().ground).inner_margin(Margin::symmetric(8, 0)).show(ui, |ui| {
            ui.set_height(34.0);
            egui::ScrollArea::horizontal().id_salt("code-open-tabs").scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden).show(ui, |ui| {
                ui.horizontal_centered(|ui| {
                    ui.spacing_mut().item_spacing.x = 2.0;
                    for path in self.editor.open_tabs.clone() {
                        let active = self.editor.open_path.as_deref() == Some(path.as_str());
                        let key = root.clone().map(|r| (r, path.clone()));
                        let dirty = if active {
                            self.editor.is_dirty()
                        } else {
                            key.as_ref().is_some_and(|k| self.editor.drafts.contains_key(k))
                        };
                        let conflict = if active {
                            self.editor.conflict
                        } else {
                            key.as_ref().is_some_and(|k| self.editor.failed_saves.contains(k))
                        };
                        let name = path.rsplit('/').next().unwrap_or(&path);
                        let label = if conflict {
                            format!("! {name}")
                        } else if dirty {
                            format!("• {name}")
                        } else {
                            name.to_string()
                        };
                        let fill = if active { p().code_bg } else { Color32::TRANSPARENT };
                        let fg = if conflict { p().danger } else if active { p().text } else { p().muted };
                        let tab_frame = Frame::new().fill(fill).corner_radius(CornerRadius { nw: 6, ne: 6, sw: 0, se: 0 }).inner_margin(Margin::symmetric(10, 5));
                        let tab_resp = tab_frame.show(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 6.0;
                                let r_name = ui.add(egui::Label::new(RichText::new(label).font(mono(12.0)).color(fg)).sense(Sense::click()))
                                    .on_hover_text(&path);
                                if r_name.clicked() {
                                    switch_to = Some(path.clone());
                                }
                                if close_button(ui, "Close tab", false, 18.0).clicked() {
                                    close_tab = Some(path.clone());
                                }
                            });
                        }).response;
                        if active {
                            ui.painter().hline(tab_resp.rect.x_range(), tab_resp.rect.bottom() - 1.0, Stroke::new(2.0, p().accent));
                        }
                        if tab_resp.middle_clicked() {
                            close_tab = Some(path);
                        }
                    }
                });
            });
        });
        if let Some(path) = close_tab {
            self.close_editor_tab(ctx, &path);
        } else if let Some(path) = switch_to {
            self.open_in_editor(ctx, path);
        }
    }

    fn editor_tree(&mut self, ui: &mut Ui, ctx: &egui::Context) {
        let mut pick = None;
        let mut git_status = self.code_dir().map(|root| self.repo_marks(&root)).unwrap_or_default();
        if let Some(Ok(v)) = &self.changes {
            git_status.extend(v.staged.iter().chain(&v.files).map(|f| (self.in_code_dir(&f.path), f.status)));
        }
        let field = egui::Id::new("code-files-filter");
        if self.escape_text_edit == Some(field) && !self.editor.filter.is_empty() {
            self.editor.filter.clear();
            self.editor.filter_focus = true;
        }
        let typing = !self.editor.filter.trim().is_empty() && ctx.memory(|m| m.has_focus(field));
        let [up, down, enter] = [Key::ArrowUp, Key::ArrowDown, Key::Enter].map(|key| typing && ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, key)));
        Frame::new().inner_margin(Margin::symmetric(10, 6)).show(ui, |ui| {
            ui.horizontal(|ui| {
                let pad = ((28.0 - ui.text_style_height(&egui::TextStyle::Body)) / 2.0).round() as i8;
                let edit = ui.add(
                    egui::TextEdit::singleline(&mut self.editor.filter)
                        .id(field)
                        .hint_text("Find files or words…")
                        .background_color(p().tint)
                        .margin(Margin { left: 12, right: 32, top: pad, bottom: pad })
                        .desired_width((ui.available_width() - 28.0).max(80.0)),
                );
                self.hot.insert("files-filter", edit.rect);
                if std::mem::take(&mut self.editor.filter_focus) {
                    edit.request_focus();
                }
                if edit.changed() {
                    self.editor.picked = 0;
                }
                if !self.editor.filter.is_empty() {
                    let at = egui::Rect::from_center_size(edit.rect.right_center() - egui::vec2(16.0, 0.0), egui::Vec2::splat(20.0));
                    if close_button(&mut ui.new_child(egui::UiBuilder::new().id_salt("files-filter-clear").max_rect(at)), "Clear", false, 20.0).on_hover_text("Clear").clicked() {
                        self.editor.filter.clear();
                        edit.request_focus();
                    }
                }
                let busy = self.editor.files_job.is_some();
                let refresh = reloading(ui, icon::ARROW_CLOCKWISE, busy, |ui| ui.add_enabled(!busy, egui::Button::new(ico(icon::ARROW_CLOCKWISE).color(p().muted)).frame(false)));
                if refresh.on_hover_text("Refresh file list").clicked() {
                    self.editor.search = None;
                    self.refresh_editor_files(ctx);
                }
            });
        });
        let rows = self.editor.tree_rows();
        let words = self.editor.filter.trim().to_lowercase();
        let found = self.editor.look(ctx);
        let looking = self.editor.search.is_some() && found.is_none();
        let (hits, more) = found.as_ref().map_or((&[][..], false), |found| (&found.0[..], found.1));
        let last = (rows.len() + hits.len()).saturating_sub(1);
        self.editor.picked = (self.editor.picked.min(last) + usize::from(down)).saturating_sub(usize::from(up)).min(last);
        let picked = (!words.is_empty()).then_some(self.editor.picked);
        let mut open = picked.filter(|_| enter && self.editor.root.is_some()).and_then(|at| at.checked_sub(rows.len())).and_then(|at| hits.get(at)).cloned();
        if enter && let Some((_, false, path, _)) = picked.and_then(|at| rows.get(at)) {
            pick = Some(path.clone());
        }
        let mut toggle_dir = None;
        let note = |ui: &mut Ui, words: &str| {
            Frame::new().inner_margin(Margin { left: 8, right: 8, top: 12, bottom: 12 }).show(ui, |ui| {
                ui.add(egui::Label::new(RichText::new(words).size(13.0).color(p().muted)).wrap());
            });
        };
        egui::ScrollArea::vertical().id_salt(if words.is_empty() { "code-explorer-tree" } else { "code-explorer-found" }).min_scrolled_height(0.0).auto_shrink(false).content_margin(Margin::symmetric(10, 0)).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            if rows.is_empty() && (words.is_empty() || self.editor.files_job.is_some() && hits.is_empty()) {
                if self.editor.files_job.is_some() {
                    let skeleton = Skeleton::new(ui, ui.id().with("editor-files-loading"));
                    for (depth, directory, fraction) in [(0, true, 0.46), (1, true, 0.52), (2, false, 0.64), (1, false, 0.52), (0, false, 0.45)] {
                        skeleton.row(ui, ROW_HEIGHT, 8.0 + depth as f32 * TREE_INDENT, |ui| {
                            if directory {
                                skeleton.block(ui, 12.0, 9.0, 3.0);
                            }
                            skeleton.block(ui, 14.0, 14.0, 4.0);
                            skeleton.label(ui, ui.available_width() * fraction, egui::TextStyle::Body.resolve(ui.style()));
                        });
                    }
                } else {
                    let msg = if self.editor.root.is_none() {
                        "Open a project to browse files"
                    } else {
                        "No files found"
                    };
                    Frame::new().inner_margin(12).show(ui, |ui| {
                        empty_state(ui, icon::FOLDER_OPEN, msg, "", None);
                    });
                }
            }
            let mut recorded_first_file = false;
            for (at, &(depth, is_dir, ref full, ref name)) in rows.iter().enumerate() {
                let active = picked.map_or_else(|| !is_dir && self.editor.open_path.as_deref() == Some(full.as_str()), |picked| picked == at);
                let size = egui::vec2(ui.available_width(), ROW_HEIGHT);
                if !active && !ui.is_rect_visible(egui::Rect::from_min_size(ui.cursor().min, size).expand(ROW_HEIGHT)) {
                    ui.allocate_space(size);
                    continue;
                }
                let indent = (depth as f32) * TREE_INDENT;
                let resp = row(ui, full, active, 8.0 + indent, |ui| {
                    if is_dir {
                        let closed = self.editor.collapsed_dirs.contains(full);
                        ui.label(ico(if closed { icon::CARET_RIGHT } else { icon::CARET_DOWN }).size(12.0).color(p().faint));
                        ui.label(ico(icon::FOLDER).size(14.0).color(p().muted));
                        if self.editor.expanded && git_status.keys().any(|path| path.strip_prefix(full.as_str()).is_some_and(|rest| rest.starts_with('/'))) {
                            ui.label(RichText::new("●").size(10.0).color(p().orange));
                        }
                        ui.add(egui::Label::new(RichText::new(name).color(p().text)).truncate());
                    } else {
                        let (glyph, color) = file_mark(name);
                        ui.label(ico(glyph).size(14.0).color(color));
                        let ink = if active { p().text } else { p().muted };
                        if words.is_empty() {
                            ui.add(egui::Label::new(RichText::new(name).color(ink)).truncate());
                        } else {
                            let lower = name.to_lowercase();
                            let mark = lower.find(&words).filter(|_| lower.len() == name.len()).map(|at| at..at + words.len());
                            ui.add(egui::Label::new(marked(name, mark, egui::TextStyle::Body.resolve(ui.style()), ink)).truncate());
                        }
                        if let Some(&st) = git_status.get(full) {
                            let color = match st {
                                'A' | '?' => p().good,
                                'D' => p().bad,
                                _ => if self.editor.expanded { p().orange } else { p().text },
                            };
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                ui.label(RichText::new(st.to_string()).font(mono(11.0)).color(color));
                                if !words.is_empty() {
                                    faint_folder(ui, full);
                                }
                            });
                        } else if !words.is_empty() {
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| faint_folder(ui, full));
                        }
                    }
                });
                if active && (up || down) {
                    resp.scroll_to_me(None);
                }
                if !is_dir && !recorded_first_file {
                    recorded_first_file = true;
                    self.hot.insert("code-first-file", resp.rect);
                }
                if resp.on_hover_text(full).clicked() {
                    if is_dir {
                        toggle_dir = Some(full.clone());
                    } else {
                        pick = Some(full.clone());
                    }
                }
            }
            if words.is_empty() {
                if rows.len() >= TREE_ROWS {
                    note(ui, "More files aren't shown. Search to find them.");
                }
                return;
            }
            let digits = hits.iter().map(|hit| hit.line).max().unwrap_or(0).to_string().len();
            let gutter = ui.fonts_mut(|f| f.glyph_width(&code_mono(12.0), '0')) * digits as f32;
            let mut shown = "";
            for (at, hit) in hits.iter().enumerate() {
                if at == 0 {
                    Frame::new().inner_margin(Margin { left: 8, right: 8, top: 12, bottom: 4 }).show(ui, |ui| ui.label(tag("In files")));
                }
                if shown != hit.path {
                    shown = &hit.path;
                    let name = shown.rsplit('/').next().unwrap_or(shown);
                    let size = egui::vec2(ui.available_width(), ROW_HEIGHT);
                    ui.allocate_ui_with_layout(size, Layout::left_to_right(Align::Center), |ui| {
                        ui.set_min_size(size);
                        ui.spacing_mut().item_spacing.x = 8.0;
                        ui.add_space(8.0);
                        let (glyph, color) = file_mark(name);
                        ui.label(ico(glyph).size(14.0).color(color));
                        ui.add(egui::Label::new(RichText::new(name).color(p().text)).truncate());
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            ui.add_space(8.0);
                            faint_folder(ui, shown);
                        });
                    });
                }
                let active = picked == Some(rows.len() + at);
                let label = format!("{}, line {}: {}", hit.path, hit.line, hit.text);
                let resp = row_of(ui, 28.0, &label, active, 0.0, |ui| {
                    let (number, _) = ui.allocate_exact_size(egui::vec2(gutter, 28.0), Sense::hover());
                    ui.painter().text(number.right_center(), egui::Align2::RIGHT_CENTER, hit.line, code_mono(12.0), p().faint);
                    ui.add(egui::Label::new(marked(&hit.text, hit.mark.clone(), code_mono(12.0), p().muted)).truncate());
                });
                if at == 0 {
                    self.hot.insert("files-hit", resp.rect);
                }
                if active && (up || down) {
                    resp.scroll_to_me(None);
                }
                if resp.clicked() {
                    open = Some(hit.clone());
                }
            }
            let words = if looking {
                "Searching…"
            } else if more && hits.is_empty() {
                "Search took too long. Type more to narrow."
            } else if more {
                "More matches. Type more to narrow."
            } else if hits.is_empty() && rows.is_empty() && self.editor.files_job.is_none() {
                "No matches"
            } else {
                return;
            };
            note(ui, words);
        });
        if let Some(hit) = open {
            self.open_hit(ctx, hit);
            return;
        }
        if let Some(dir) = toggle_dir {
            if !self.editor.collapsed_dirs.remove(&dir) {
                self.editor.collapsed_dirs.insert(dir);
            }
        } else if let Some(path) = pick {
            self.open_in_editor(ctx, path);
        }
    }

    fn editor_surface(&mut self, ui: &mut Ui, ctx: &egui::Context, expanded: bool) {
        let Some(open_path) = self.editor.open_path.clone() else {
            ui.vertical_centered(|ui| {
                ui.add_space((ui.available_height() * 0.3).max(24.0));
                ui.label(ico(icon::FILE_CODE).size(28.0).color(p().faint));
                ui.add_space(8.0);
                ui.label(RichText::new("Select a file from the explorer to edit").color(p().muted));
                ui.add_space(4.0);
                ui.label(RichText::new("Changes save automatically").size(12.0).color(p().faint));
            });
            return;
        };
        if self.editor.is_dirty()
            && !self.editor.conflict
            && ctx.input_mut(|i| i.consume_shortcut(&egui::KeyboardShortcut::new(egui::Modifiers::COMMAND, Key::S)))
        {
            self.save_editor_file(ctx, false);
        }
        let dirty = self.editor.is_dirty();
        let loading = self.editor.load_job.is_some();
        let saving = self.editor.save_job.is_some();
        let conflict = self.editor.conflict;
        let mut close_file = false;
        let mut revert_file = false;
        let mut reload_disk = false;
        let mut overwrite_disk = false;
        let mut changed = false;
        // Breadcrumbs + actions bar
        Frame::new().fill(p().ground).inner_margin(Margin::symmetric(12, 4)).show(ui, |ui| {
            ui.horizontal(|ui| {
                if !expanded {
                    if ui.add(egui::Button::new(ico(icon::ARROW_LEFT).color(p().muted)).frame(false)).on_hover_text("Back to files").clicked() {
                        close_file = true;
                    }
                } else if ui.add(egui::Button::new(ico(icon::SIDEBAR_SIMPLE).color(p().muted)).frame(false)).on_hover_text("Toggle file explorer").clicked() {
                    self.editor.tree_hidden = !self.editor.tree_hidden;
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 2.0;
                    revert_file = self.file_tools(ui, &open_path, dirty && !conflict && !saving && !loading);
                    if toggle_button(ui, icon::MAGNIFYING_GLASS, "Find in file", "", self.editor.find_open).clicked() {
                        self.editor.find_open = !self.editor.find_open;
                        self.editor.find_focus = self.editor.find_open;
                    }
                    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                        let crumbs = open_path.replace('/', " / ");
                        let label = if dirty { format!("• {crumbs}") } else { crumbs };
                        ui.add(egui::Label::new(RichText::new(label).font(mono(12.0)).color(p().text)).truncate()).on_hover_text(&open_path);
                    });
                });
            });
        });
        if self.editor.find_open {
            let find_id = egui::Id::new("code-editor-find-input");
            self.editor.ensure_matches();
            let count = self.editor.cached_matches.len();
            let idx = self.editor.find_idx;
            let mut close_find = false;
            let mut step = None;
            Frame::new().fill(p().ground).inner_margin(Margin::symmetric(12, 4)).show(ui, |ui| {
                ui.horizontal(|ui| {
                    let resp = ui.add(
                        egui::TextEdit::singleline(&mut self.editor.find_query)
                            .id(find_id)
                            .hint_text("Find in file…")
                            .background_color(p().tint)
                            .margin(Margin::symmetric(12, 6))
                            .desired_width((ui.available_width() - 120.0).clamp(80.0, 260.0)),
                    );
                    if self.editor.find_focus {
                        resp.request_focus();
                        self.editor.find_focus = false;
                    }
                    if resp.lost_focus() && ui.input(|i| i.key_pressed(Key::Escape)) {
                        close_find = true;
                    }
                    if resp.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                        step = Some(!ui.input(|i| i.modifiers.shift));
                        resp.request_focus();
                    }
                    let count_txt = if self.editor.find_query.trim().is_empty() {
                        String::new()
                    } else if count == 0 {
                        "0 / 0".into()
                    } else {
                        format!("{} / {count}", idx + 1)
                    };
                    ui.label(RichText::new(count_txt).font(mono(11.0)).color(p().faint));
                    if ui.add_enabled(count > 0, egui::Button::new(ico(icon::CARET_UP).size(12.0)).frame(false)).clicked() {
                        step = Some(false);
                    }
                    if ui.add_enabled(count > 0, egui::Button::new(ico(icon::CARET_DOWN).size(12.0)).frame(false)).clicked() {
                        step = Some(true);
                    }
                    if ui.add(egui::Button::new(ico(icon::X).size(12.0)).frame(false)).clicked() {
                        close_find = true;
                    }
                });
            });
            if let Some(forward) = step {
                self.editor.step_find(forward);
            }
            if close_find {
                self.editor.find_open = false;
            }
        }
        if conflict {
            Frame::new().fill(p().tint).inner_margin(Margin::symmetric(12, 6)).show(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new("Changed on disk").size(12.0).color(p().danger));
                    if ui.small_button("Reload").clicked() {
                        reload_disk = true;
                    }
                    if ui.small_button("Overwrite").clicked() {
                        overwrite_disk = true;
                    }
                });
            });
        } else if let Some((is_err, note)) = &self.editor.note {
            Frame::new().inner_margin(Margin::symmetric(16, 2)).show(ui, |ui| {
                ui.add(egui::Label::new(RichText::new(note).size(12.0).color(if *is_err { p().danger } else { p().faint })).wrap());
            });
        }
        if loading {
            let skeleton = Skeleton::new(ui, ui.id().with(("editor-file-loading", &open_path)));
            editor_footer().show(ui, |ui| {
                ui.horizontal(|ui| skeleton.label(ui, 136.0, mono(11.0)));
            });
            let wrap = self.core.lock().settings.diff_wrap;
            editor_frame().show(ui, |ui| {
                let scroll = if wrap { egui::ScrollArea::vertical() } else { egui::ScrollArea::both() };
                scroll.id_salt(("code-editor", &open_path)).auto_shrink(false).show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 0.0;
                    let font = code_mono(12.5);
                    let (glyph, height) = ui.fonts_mut(|f| (f.glyph_width(&font, '0'), f.row_height(&font)));
                    let gutter = glyph * 2.0;
                    let width = ui.available_width();
                    let start = ui.cursor().min;
                    let x = start.x + gutter + EDITOR_GUTTER_GAP;
                    let available = (width - gutter - EDITOR_GUTTER_GAP).max(0.0);
                    let count = if expanded { 24 } else { 12 };
                    for (indent, fraction) in [(0, 0.62), (0, 0.42), (0, 0.24), (1, 0.73), (2, 0.47), (1, 0.34), (0, 0.1)].into_iter().cycle().take(count) {
                        let (line, _) = ui.allocate_exact_size(egui::vec2(width, height), Sense::hover());
                        let y = line.center().y;
                        skeleton.paint(ui, egui::Rect::from_center_size(egui::pos2(start.x + gutter / 2.0, y), egui::vec2(gutter, 7.0)), 3.0);
                        let offset = (indent as f32 * 4.0 * glyph).min(available);
                        let code = egui::Rect::from_min_size(egui::pos2(x + offset, y - 4.0), egui::vec2((available - offset) * fraction, 8.0));
                        skeleton.paint(ui, code, 4.0);
                    }
                    let line = x - EDITOR_GUTTER_GAP / 2.0;
                    ui.painter().vline(line, ui.clip_rect().y_range(), Stroke::new(1.0, p().line));
                });
            });
        } else if !self.editor.load_error {
            self.editor.count_lines();
            self.editor.ensure_matches();
            let line_count = self.editor.line_count;
            let byte_count = self.editor.buffer.len();
            let lang = super::syntax::detect(&open_path);
            let large_note = if byte_count >= LARGE_EDIT_BYTES {
                format!(" · Large ({} KB)", byte_count / 1024)
            } else {
                String::new()
            };
            let status = if conflict {
                " · Conflict"
            } else if saving {
                " · Saving…"
            } else if dirty && self.editor.save_at.is_some() {
                " · Auto-saving…"
            } else if dirty {
                " · Not saved"
            } else if self.editor.reloaded_at.is_some() {
                " · Reloaded"
            } else {
                " · Saved"
            };
            let (ln, col) = (self.editor.cursor_pos.0.max(1), self.editor.cursor_pos.1.max(1));
            let footer_text = format!(
                "Ln {ln}, Col {col} · {}{status}{large_note}",
                super::syntax::lang_label(lang)
            );
            let branch = self.poll_branch(ctx).map(str::to_owned);
            let files: Vec<_> = self.changes.as_ref().and_then(|r| r.as_ref().ok()).into_iter()
                .flat_map(|view| view.staged.iter().chain(&view.files)).filter(|file| file.path == open_path).collect();
            let added: usize = files.iter().map(|file| file.added).sum();
            let removed: usize = files.iter().map(|file| file.removed).sum();
            let changed_lines: std::collections::HashSet<usize> = files.last().into_iter().flat_map(|file| file.lines.iter().zip(&file.nums))
                .filter_map(|(line, &(_, new))| (line.starts_with('+') && new > 0).then_some(new)).collect();
            editor_footer().show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if expanded && !files.is_empty() {
                                ui.label(RichText::new(format!("−{removed}")).font(mono(11.0)).color(p().removed()));
                                ui.label(RichText::new(format!("+{added}")).font(mono(11.0)).color(p().added()));
                            }
                            if expanded && let Some(branch) = &branch {
                                ui.label(RichText::new(branch).font(mono(11.0)).color(p().faint));
                                ui.label(ico(icon::GIT_BRANCH).size(12.0).color(p().faint));
                            }
                            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                                ui.add(egui::Label::new(RichText::new(footer_text).font(mono(11.0)).color(if conflict { p().danger } else { p().faint }))
                                    .truncate()).on_hover_text(format!("{line_count} lines · {byte_count} bytes"));
                            });
                        });
                    });
                });
            let matches_snapshot = self.editor.cached_matches.clone();
            let active_match = self.editor.find_idx;
            let wrap = self.core.lock().settings.diff_wrap;
            let mut layouter = |ui: &Ui, text: &dyn egui::TextBuffer, width: f32| {
                let width = if wrap { width } else { f32::INFINITY };
                let mut job = (*super::syntax::cached_job(ui.ctx(), text.as_str(), lang, code_mono(12.5), &matches_snapshot, active_match)).clone();
                job.wrap.max_width = width;
                ui.fonts_mut(|f| f.layout_job(job))
            };
            editor_frame().show(ui, |ui| {
                let scroll = if wrap { egui::ScrollArea::vertical() } else { egui::ScrollArea::both() };
                scroll.id_salt(("code-editor", &open_path)).auto_shrink(false).show(ui, |ui| {
                    ui.horizontal_top(|ui| {
                        let digits = line_count.max(1).to_string().len();
                        let gutter = ui.fonts_mut(|f| f.glyph_width(&code_mono(12.5), '0')) * digits as f32;
                        let (column, _) = ui.allocate_exact_size(egui::vec2(gutter, 0.0), Sense::hover());
                        ui.add_space(EDITOR_GUTTER_GAP);
                        let line_x = column.right() + EDITOR_GUTTER_GAP / 2.0;
                        let width = if wrap { ui.available_width() } else { f32::INFINITY };
                        let mut output = egui::TextEdit::multiline(&mut self.editor.buffer)
                            .code_editor()
                            .font(code_mono(12.5))
                            .layouter(&mut layouter)
                            .frame(Frame::NONE)
                            .margin(Margin::ZERO)
                            .desired_width(width)
                            .desired_rows(line_count.max(if expanded { 24 } else { 12 }))
                            .show(ui);
                        let clip = ui.clip_rect();
                        ui.painter().vline(line_x, clip.y_range(), Stroke::new(1.0, p().line));
                        let (mut number, mut starts_line) = (1, true);
                        for placed in &output.galley.rows {
                            let top = output.galley_pos.y + placed.pos.y;
                            if top > clip.bottom() {
                                break;
                            }
                            if starts_line && top + placed.row.size.y >= clip.top() {
                                let at = egui::pos2(column.right(), top);
                                ui.painter().text(at, egui::Align2::RIGHT_TOP, number, code_mono(12.5), p().faint);
                                if expanded && changed_lines.contains(&number) {
                                    ui.painter().vline(line_x, top..=top + placed.row.size.y, Stroke::new(3.0, p().added()));
                                }
                            }
                            starts_line = placed.ends_with_newline;
                            number += usize::from(starts_line);
                        }
                        changed = output.response.changed();
                        if let Some(range) = output.cursor_range.filter(|r| !r.is_empty())
                            && (output.response.drag_stopped() || output.response.clicked())
                            && let Some(at) = ui.input(|i| i.pointer.interact_pos())
                        {
                            let [a, b] = range.sorted_cursors().map(|c| usize::from(c.index));
                            let code: String = self.editor.buffer.chars().skip(a).take(b - a).collect();
                            let line = |index| super::syntax::cursor_line_col(&self.editor.buffer, index).0;
                            let source = (self.editor.root.clone(), open_path.clone(), self.editor.buffer_rev);
                            let picked: Picked = (source, line(a), line(b.saturating_sub(1).max(a)), code, at);
                            ui.data_mut(|d| d.insert_temp(picked_id(), picked));
                        }
                        if let Some(cr) = output.cursor_range {
                            self.editor.cursor_pos = super::syntax::cursor_line_col(&self.editor.buffer, cr.primary.index.into());
                        }
                        if std::mem::take(&mut self.editor.find_scroll)
                            && let Some(before) = self.editor.cached_matches.get(self.editor.find_idx).and_then(|&(start, _)| self.editor.buffer.get(..start))
                        {
                            let start = egui::text::CCursor::new(before.chars().count());
                            ui.scroll_to_rect(output.galley.pos_from_cursor(start).translate(output.galley_pos.to_vec2()), Some(Align::Center));
                        }
                        if !ui.input(|i| i.key_down(Key::Enter))
                            && let Some((_, line, words)) = self.editor.jump.take_if(|jump| jump.0 == open_path)
                        {
                            let word = word_near(&self.editor.buffer, line, &words);
                            let [start, end] = [word.start, word.end].map(egui::text::CCursor::new);
                            let at = output.galley.pos_from_cursor(start).translate(output.galley_pos.to_vec2());
                            output.state.cursor.set_char_range(Some(egui::text::CCursorRange::two(start, end)));
                            output.state.store(ui.ctx(), output.response.id);
                            output.response.request_focus();
                            ui.scroll_to_rect(at, Some(Align::Center));
                            ui.ctx().request_repaint();
                        }
                    });
                });
            });
        }
        self.selection_menu(ctx, &open_path, changed);
        if changed {
            self.editor.buffer_rev = self.editor.buffer_rev.wrapping_add(1);
            self.editor.lines_dirty = true;
            if !self.editor.conflict {
                self.editor.note = None;
                self.editor.saved_at = None;
                self.editor.reloaded_at = None;
                if self.editor.is_dirty() {
                    self.editor.save_at = Some(Instant::now() + AUTOSAVE_DELAY);
                    ctx.request_repaint_after(AUTOSAVE_DELAY);
                } else {
                    self.editor.save_at = None;
                }
                if !self.editor.is_dirty() && self.editor.recovery_pending {
                    self.save_editor_recovery();
                }
            }
        }
        if reload_disk {
            if let Some(root) = self.editor.root.clone() {
                self.editor.conflict = false;
                self.editor.failed_saves.remove(&(root.clone(), open_path.clone()));
                self.editor.drafts.remove(&(root.clone(), open_path.clone()));
                self.editor.save_at = None;
                self.editor.note = None;
                let rel = open_path.clone();
                self.editor.load_job = Some((open_path, spawn_job(ctx, move || read_editable_file(&root, &rel))));
                if self.editor.recovery_pending {
                    self.save_editor_recovery();
                }
            }
        } else if overwrite_disk {
            self.save_editor_file(ctx, true);
        } else if close_file {
            self.close_editor_tab(ctx, &open_path);
        } else if revert_file {
            self.editor.buffer = self.editor.saved.clone();
            self.editor.buffer_rev = self.editor.buffer_rev.wrapping_add(1);
            self.editor.lines_dirty = true;
            self.editor.save_at = None;
            self.editor.saved_at = None;
            self.editor.conflict = false;
            if let Some(root) = &self.editor.root {
                let key = (root.clone(), open_path);
                self.editor.drafts.remove(&key);
                self.editor.failed_saves.remove(&key);
            }
            self.editor.note = None;
            if self.editor.recovery_pending {
                self.save_editor_recovery();
            }
        }
    }

    fn selection_menu(&mut self, ctx: &egui::Context, open_path: &str, edited: bool) {
        let Some((source, from, to, code, at)) = ctx.data(|d| d.get_temp::<Picked>(picked_id())) else { return };
        let (mut ask, mut copy) = (false, false);
        let area = egui::Area::new(picked_id())
            .order(egui::Order::Foreground)
            .fixed_pos(at + egui::vec2(-24.0, -48.0))
            .constrain_to(ctx.content_rect().shrink(8.0))
            .show(ctx, |ui| {
                card(p().raised).stroke(Stroke::new(1.0, p().line)).shadow(pop()).inner_margin(4).show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ask = ui.add(egui::Button::new((ico(icon::CHAT_CIRCLE).color(p().link), RichText::new("Ask in chat").color(p().text))).frame_when_inactive(false)).clicked();
                        copy = ui.add(egui::Button::new((ico(icon::COPY).color(p().muted), RichText::new("Copy").color(p().text))).frame_when_inactive(false)).clicked();
                    });
                });
            });
        let elsewhere = ctx.input(|i| i.pointer.any_pressed() && i.pointer.interact_pos().is_some_and(|at| !area.response.rect.contains(at)));
        if ask {
            let quoted = quote(&source.1, from, to, &code);
            if !self.draft.is_empty() {
                self.draft.push_str("\n\n");
            }
            self.draft.push_str(&quoted);
            if let Some(owner) = self.draft_key() {
                composer::cursor_to_end(ctx, composer::draft_id().with(owner), &self.draft);
            }
            self.editor.expanded = false;
            if ctx.viewport_rect().width() < OVERLAY_BELOW {
                self.show_changes = false;
            }
            self.focus_composer = true;
        }
        if copy {
            ctx.copy_text(code);
            self.toast_as(Tone::Good, "Copied");
        }
        let stale = source != (self.editor.root.clone(), open_path.to_string(), self.editor.buffer_rev);
        let typed = ctx.input(|i| i.events.iter().any(|e| matches!(e, egui::Event::Key { pressed: true, .. })));
        if ask || copy || elsewhere || edited || stale || typed {
            ctx.data_mut(|d| d.remove::<Picked>(picked_id()));
        }
    }

    fn code_content(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        let root = self.code_dir();
        self.editor.reset_root(&ctx, root);
        self.tick_editor(&ctx);
        if self.editor.root.is_some() && !self.editor.files_loaded && self.editor.files_job.is_none() {
            self.refresh_editor_files(&ctx);
        }
        if self.editor.expanded {
            if !self.editor.tree_hidden {
                egui::Panel::right("code-explorer-panel")
                    .resizable(true)
                    .default_size(260.0)
                    .size_range(160.0..=380.0)
                    .show_separator_line(true)
                    .frame(Frame::new().fill(p().ground))
                    .show(ui, |ui| self.editor_tree(ui, &ctx));
            }
            self.editor_tabs_bar(ui, &ctx);
            self.editor_surface(ui, &ctx, true);
            return;
        }
        if self.editor.open_path.is_none() {
            self.editor_tree(ui, &ctx);
            return;
        }
        if self.editor.open_tabs.len() > 1 {
            self.editor_tabs_bar(ui, &ctx);
        }
        self.editor_surface(ui, &ctx, false);
    }
    /// The focused thread's own directory (an isolated worker's worktree), else the project path.
    pub(super) fn work_dir(&self) -> Option<String> {
        if let Some(id) = &self.thread {
            return self.dir_of_thread(id);
        }
        let st = self.core.lock();
        self.project.as_ref().and_then(|id| st.project(id)).map(|p| p.path.clone())
    }

    pub(super) fn dir_of_thread(&self, id: &str) -> Option<String> {
        let st = self.core.lock();
        let t = st.thread(id)?;
        (!t.worktree_pending).then(|| thread_dir(&st, t)).filter(|dir| !dir.is_empty())
    }

    pub(super) fn folder_on(&self, branch: &str) -> Option<String> {
        self.editor.branch_root.clone().filter(|_| self.editor.branch.as_deref() == Some(branch))
    }

    /// The repository the Git views show: the picked one in a project that holds several, else the working folder.
    pub(super) fn git_dir(&self) -> Option<String> {
        let own = self.work_dir()?;
        Some(self.picked_repo(&self.core.lock()).map_or(own, |repo| repo.path.clone()))
    }

    pub(super) fn code_dir(&self) -> Option<String> {
        let (own, shown) = (self.work_dir()?, self.git_dir()?);
        Some(if std::path::Path::new(&shown).starts_with(&own) { own } else { shown })
    }

    fn in_code_dir(&self, path: &str) -> String {
        let inner = self.code_dir().zip(self.git_dir()).and_then(|(root, shown)| Some(std::path::Path::new(&shown).strip_prefix(root).ok()?.join(path)));
        inner.map_or_else(|| path.to_owned(), |path| path.to_string_lossy().into_owned())
    }

    fn git_owner(&self) -> Option<String> {
        self.thread.clone().filter(|_| self.picked_repo(&self.core.lock()).is_none())
    }

    pub(super) fn git_every(&self, fast: Duration) -> Duration {
        if self.active_at.elapsed() < IDLE_AFTER { fast } else { IDLE_GIT_EVERY }
    }

    fn note_activity(&mut self, ctx: &egui::Context) {
        let (input, returned) = ctx.input(|i| {
            (!i.raw.events.is_empty(), i.raw.events.iter().any(|e| matches!(e, egui::Event::WindowFocused(true))))
        });
        let shown = self.git_dir();
        let busy = shown.is_some_and(|dir| {
            let st = self.core.lock();
            let whole = st.projects.iter().find(|p| p.path == dir).map(|p| st.main_project(&p.id)).filter(|main| st.holds_repos(main));
            st.threads.iter().any(|t| {
                t.busy() && !t.worktree_pending && (thread_dir(&st, t) == dir || whole.is_some_and(|main| st.main_project(&t.project) == main))
            })
        });
        if input || busy {
            self.active_at = Instant::now();
        }
        if busy != self.agents_busy || returned {
            self.agents_busy = busy;
            self.changes_at = None;
        }
    }

    pub(super) fn update_git(&mut self, ctx: &egui::Context) {
        if self.remote_open() {
            return;
        }
        self.poll_switch();
        self.note_activity(ctx);
        if self.side.card || self.show_changes {
            self.poll_repos(ctx);
        }
        let path = self.git_dir().filter(|_| !self.no_project());
        let owner = self.git_owner();
        if path != self.git_project || owner != self.git_thread {
            let previous = notes_id(&self.git_project, &self.git_thread).with("commit");
            let next = notes_id(&path, &owner).with("commit");
            ctx.data_mut(|data| {
                if !self.commit_msg.is_empty() {
                    data.insert_temp(previous, std::mem::take(&mut self.commit_msg));
                }
                self.commit_msg = data.remove_temp::<String>(next).unwrap_or_default();
            });
            self.git_project = path;
            self.git_thread = owner;
            self.changes = None;
            self.changes_at = None;
            (self.changes_job, self.ship_asked) = (None, None);
            (self.review.confirm, self.review.error, self.review.outdated, self.review.shipped) = (None, None, false, false);
        }
        self.finish_review();
        self.finish_draft(ctx);
        if let Some((path, result)) = self
            .changes_job
            .as_ref()
            .and_then(|(path, slot)| slot.lock().unwrap_or_else(|e| e.into_inner()).take().map(|result| (path, result)))
        {
            if self.git_project.as_ref() == Some(path) && self.changes_at.is_some() {
                self.changes = Some(result);
                (self.review.outdated, self.review.shipped) = (false, false);
            }
            self.changes_job = None;
            if self.changes_at.is_some() {
                self.ship_read(ctx);
            }
        }
        if let Some((path, owner, message, mut result)) = self.git_job.as_ref().and_then(|(path, owner, msg, slot)| {
            slot.lock().unwrap_or_else(|e| e.into_inner()).take().map(|result| (path.clone(), *owner, msg.clone(), result))
        }) {
            let committed = self.shipping.as_ref().is_some_and(super::ship::Run::committed);
            if let (Err(error), Some(message)) = (&mut result, message.as_ref().filter(|text| !committed && !text.is_empty())) {
                let mut restore = |draft: &mut String| {
                    if draft.is_empty() {
                        draft.clone_from(message);
                    } else {
                        error.push_str(&format!("\nUncommitted message: {message}"));
                    }
                };
                if owner == notes_id(&self.git_project, &self.git_thread) {
                    restore(&mut self.commit_msg);
                } else {
                    ctx.data_mut(|d| restore(d.get_temp_mut_or_default::<String>(owner.with("commit"))));
                }
            }
            if self.git_project.as_ref() == Some(&path) {
                self.changes_at = None;
            }
            if message.is_none() && self.shipping.is_none() && !self.bringing && !self.pulling && result.is_ok() {
                self.pr_forms.remove(&owner);
                self.refresh_side();
            }
            let rejected = !self.pulling && result.as_ref().is_err_and(|error| ["[rejected]", "fetch first", "non-fast-forward"].iter().any(|sign| error.contains(sign)));
            if rejected {
                let text = "Push failed — The remote has newer commits. Pull, then try again.";
                self.toast_with_action(text, "Pull", toast::ToastAction::Pull(path.clone())).tone = toast::Tone::Bad;
            }
            match result {
                Ok(done) if self.pulling => self.toast_as(toast::Tone::Good, &done),
                Err(error) if self.pulling => self.toast_as(toast::Tone::Bad, &error),
                result if self.shipping.is_some() => self.finish_ship(result, rejected),
                result => self.git_note = Some((owner, result)),
            }
            self.git_job = None;
            self.bringing = false;
            self.pulling = false;
        }

        // The Changes view says whether this branch has a pull request already.
        if self.show_changes && !self.show_settings && self.editor.tab == RightTab::Changes && !self.first_frame {
            self.poll_side(ctx);
        }

        // Polling git spawns several processes; skip it while the window is in the background. A refresh is
        // already due when focus returns.
        let focused = ctx.input(|i| i.viewport().focused != Some(false));
        let shown = focused && self.show_changes && !self.show_settings && !self.page_open();
        if (shown || self.ship_asked.is_some()) && self.git_project.is_some() && self.changes_job.is_none() && self.git_job.is_none() && !self.review.busy() {
            // Other tabs only show the header's line counts.
            let diff_shown = matches!(self.editor.tab, RightTab::Changes | RightTab::Code);
            let fast = Duration::from_secs(2);
            let interval = if self.agents_busy { fast } else if diff_shown { self.git_every(fast) } else { IDLE_GIT_EVERY };
            let delay = self.changes_at.map_or(Duration::ZERO, |at| interval.saturating_sub(at.elapsed()));
            if delay.is_zero() {
                self.refresh_changes(ctx);
            } else {
                ctx.request_repaint_after(delay);
            }
        }
    }

    fn refresh_changes(&mut self, ctx: &egui::Context) {
        if self.changes_job.is_none()
            && self.git_job.is_none()
            && !self.review.busy()
            && let Some(path) = self.git_project.clone()
        {
            self.changes_at = Some(Instant::now());
            let scope = notes_id(&self.git_project, &self.git_thread).with("all-changes");
            let all = ctx.data(|d| d.get_temp::<bool>(scope)).unwrap_or(false);
            let (cwd, thread, core) = (path.clone(), self.git_thread.clone().filter(|_| !all), self.core.clone());
            let project = self.git_project_id();
            self.changes_job = Some((path, spawn_job(ctx, move || {
                if !Path::new(&cwd).is_dir() {
                    return Err("This folder is missing. Changes show once it is back.".into());
                }
                if let Some(project) = project {
                    core.load_viewed(&project);
                }
                if let Some(id) = thread {
                    core.ensure_loaded(&id);
                    let (trees, base, paths) = {
                        let st = core.lock();
                        let t = st.thread(&id).ok_or("The thread is gone")?;
                        let base = t.items.iter().find_map(|i| i.snapshot.clone());
                        (t.change_trees.clone(), base, t.touched_paths.clone())
                    };
                    let view = crate::git::thread_changes(&cwd, &trees, base.as_deref(), &paths)?;
                    return crate::git::review_view(&cwd, Some(view));
                }
                crate::git::review_view(&cwd, None)
            })));
        }
    }

    fn create_pull(&mut self, ctx: &egui::Context) {
        if self.git_job.is_none()
            && !self.review.busy()
            && let Some(path) = self.git_project.clone()
        {
            let (cwd, owner) = (path.clone(), notes_id(&self.git_project, &self.git_thread));
            let form = self.pr_forms.get(&owner).cloned().unwrap_or_default();
            // Discard a refresh that started before this Git action.
            (self.git_note, self.changes_at) = (None, None);
            let core = self.core.clone();
            self.git_job = Some((path, owner, None, spawn_job(ctx, move || {
                let hooks = core.ship_hooks(&cwd)?;
                crate::git::create_pr(&cwd, form.title.trim(), form.body.trim(), form.base.as_deref(), hooks)
            })));
        }
    }

    pub(super) fn start_pull(&mut self, ctx: &egui::Context, path: String) {
        if self.folder_busy(&path) || self.git_job.is_some() || self.review.busy() {
            self.toast_with_action("Wait for the work in this folder to finish, then pull", "Pull", toast::ToastAction::Pull(path));
            return;
        }
        let cwd = path.clone();
        (self.git_note, self.changes_at, self.pulling) = (None, None, true);
        self.git_job = Some((path, notes_id(&self.git_project, &self.git_thread), None, spawn_job(ctx, move || {
            crate::git::pull_rebase(&cwd).map(|()| "Pulled the newer commits. Try again.".to_string())
        })));
    }

    fn start_bring(&mut self, ctx: &egui::Context, thread: String, resolve: bool) {
        if self.git_job.is_none()
            && let Some(path) = self.git_project.clone()
        {
            let owner = notes_id(&self.git_project, &self.git_thread);
            let (core, conflicts) = (self.core.clone(), self.conflicts.clone());
            *conflicts.lock().unwrap_or_else(|e| e.into_inner()) = None;
            (self.git_note, self.changes_at, self.bringing) = (None, None, true);
            self.git_job = Some((path, owner, None, spawn_job(ctx, move || {
                if resolve {
                    return core.resolve_bring(&thread).map(|asked| {
                        if asked { "The agent is resolving the conflict" } else { "No conflict any more. Choose Bring into my folder again." }.to_string()
                    });
                }
                Ok(match core.bring_worktree(&thread)? {
                    crate::git::Brought::Files(0) => "Your folder already has these changes".into(),
                    crate::git::Brought::Files(n) => format!("Updated {n} file{} in your folder, uncommitted", if n == 1 { "" } else { "s" }),
                    crate::git::Brought::Conflicts(files) => {
                        *conflicts.lock().unwrap_or_else(|e| e.into_inner()) = Some((owner, files));
                        String::new()
                    }
                })
            })));
        }
    }

    fn bring_controls(&mut self, ui: &mut Ui, owner: egui::Id) {
        let Some((thread, busy)) = self.git_thread.clone().and_then(|id| {
            let st = self.core.lock();
            let t = st.thread(&id).filter(|t| t.cwd.as_deref().is_some_and(|cwd| cwd.contains("/.leo/worktrees/")))?;
            let busy = t.busy();
            Some((id, busy))
        }) else {
            return;
        };
        let idle = self.git_job.is_none() && !busy;
        let conflicts = self.conflicts.lock().unwrap_or_else(|e| e.into_inner()).clone().filter(|(of, _)| *of == owner);
        let Some((_, files)) = conflicts else {
            let label = if self.bringing { "Bringing…" } else { "Bring into my folder" };
            let button = egui::Button::new(label).min_size(egui::vec2(ui.available_width(), 28.0));
            let bring = ui
                .add_enabled(idle, button)
                .on_hover_text("Adds this thread's changes to your project folder, uncommitted")
                .on_disabled_hover_text(if busy { "Wait for the agent to finish" } else { "Waiting for Git" });
            self.hot.insert("bring", bring.rect);
            if bring.clicked() {
                self.start_bring(ui.ctx(), thread, false);
            }
            return;
        };
        let count = if files.len() == 1 { "1 file conflicts".to_string() } else { format!("{} files conflict", files.len()) };
        let text = format!("{count} with your edits: {}. Nothing in your folder changed.", files.join(", "));
        egui::ScrollArea::vertical().id_salt("bring-conflicts").max_height(66.0).min_scrolled_height(0.0).show(ui, |ui| {
            ui.add(egui::Label::new(RichText::new(text).size(12.0).color(p().text)).wrap());
        });
        ui.horizontal_wrapped(|ui| {
            if ui.add_enabled(idle, primary_button("Ask the agent to resolve")).clicked() {
                self.start_bring(ui.ctx(), thread, true);
            }
            if ui.button("Cancel").clicked() {
                *self.conflicts.lock().unwrap_or_else(|e| e.into_inner()) = None;
            }
        });
    }

    pub(super) fn changes_panel(&mut self, ui: &mut Ui) {
        ResizePanel::Changes.show(ui, self.show_changes, self.core.clone(), Frame::new().fill(p().ground), |ui| self.changes_content(ui));
    }

    pub(super) fn changes_overlay(&mut self, ctx: &egui::Context, bottom: f32, slide: f32) {
        let mut bounds = ctx.content_rect();
        bounds.min.y += 52.0;
        bounds.max.y = bottom;
        let width = 340.0;
        let size = egui::vec2(width, bounds.height().max(0.0));
        let pos = egui::pos2(bounds.right() - width * slide, bounds.top());
        egui::Area::new(egui::Id::new("changes-overlay"))
            .order(egui::Order::Foreground)
            .constrain(false)
            .fixed_pos(pos)
            .default_size(size)
            .show(ctx, |ui| {
                ui.set_clip_rect(bounds);
                ui.set_min_size(size);
                ui.set_max_size(size);
                Frame::new().fill(p().raised).shadow(lift()).show(ui, |ui| {
                    ui.set_min_size(ui.available_size());
                    self.changes_content(ui);
                });
            });
    }

    pub(super) fn close_surface(&mut self, surface: RightTab) {
        let at = self.editor.opened.iter().position(|open| *open == surface);
        self.editor.opened.retain(|open| *open != surface);
        if self.editor.tab == surface {
            let next = at.and_then(|at| self.editor.opened.get(at.min(self.editor.opened.len().saturating_sub(1))));
            self.editor.tab = next.copied().unwrap_or_default();
        }
    }

    fn tab_title(&self, ui: &Ui, surface: RightTab) -> std::sync::Arc<egui::Galley> {
        if let Some((title, _)) = self.beside_tab().filter(|_| surface == RightTab::Beside) {
            let mut job = egui::text::LayoutJob::simple_singleline(title, medium(12.5), p().text);
            job.wrap = egui::text::TextWrapping::truncate_at_width(BESIDE_TITLE);
            return ui.painter().layout_job(job);
        }
        let label = match surface {
            RightTab::GitHistory => "Git",
            RightTab::SideChat => "Chat",
            _ => surface.describe().0,
        };
        ui.painter().layout_no_wrap(label.to_owned(), medium(12.5), p().text)
    }

    fn tabs_width(&self, ui: &Ui, each: f32) -> f32 {
        let open = &self.editor.opened;
        let named = open.contains(&self.editor.tab).then(|| 60.0 + self.tab_title(ui, self.editor.tab).size().x);
        let others = open.len() - usize::from(named.is_some());
        named.unwrap_or_default() + others as f32 * each + 2.0 * open.len().saturating_sub(1) as f32
    }

    fn surface_bar(&mut self, ui: &mut Ui) {
        let shown = egui::Id::new("panel-tab-shown");
        let mut close = None;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 3.0;
            let strip = (ui.available_width() - 32.0).max(1.0);
            egui::ScrollArea::horizontal().id_salt("panel-tabs").max_width(strip).auto_shrink([false, true])
                .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden).show(ui, |ui| {
                ui.spacing_mut().item_spacing.x = 2.0;
                let others = self.editor.opened.iter().filter(|&&open| open != self.editor.tab).count().max(1) as f32;
                let spare = strip - (self.tabs_width(ui, 0.0));
                let narrow = (spare / others).floor().clamp(TAB_MIN, TAB_WIDTH);
                let outside = self.no_project();
                let beside = self.beside_tab();
                for &surface in self.editor.opened.iter().filter(|surface| !outside || !surface.of_project()) {
                    let (name, glyph, hot) = surface.describe();
                    let beside = beside.as_ref().filter(|_| surface == RightTab::Beside);
                    let name = beside.map_or(name, |(title, _)| title.as_str());
                    let selected = self.editor.tab == surface;
                    let attention = surface == RightTab::Code && self.editor.has_attention();
                    let title = selected.then(|| self.tab_title(ui, surface));
                    let width = title.as_ref().map_or(narrow, |text| 60.0 + text.size().x);
                    let closable = selected || narrow >= TAB_WIDTH;
                    let (_, rect) = ui.allocate_space(egui::vec2(width, 30.0));
                    let id = ui.make_persistent_id(hot);
                    let (body, cross) = if closable { rect.split_left_right_at_x(rect.right() - if selected { 22.0 } else { 14.0 }) } else { (rect, egui::Rect::NOTHING) };
                    let tab = ui.interact(body, id, Sense::click());
                    let x = ui.interact(cross, id.with("close"), if closable { Sense::click() } else { Sense::hover() });
                    let row = tab.union(x.clone());
                    tab.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::Button, true, selected, name));
                    if closable {
                        x.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, format!("Close {name}")));
                    }
                    ui.painter().rect_filled(rect, 8, row_fill(ui, &row, selected));
                    if tab.has_focus() || x.has_focus() {
                        ui.painter().rect_stroke(if x.has_focus() { cross } else { body }, 6, Stroke::new(2.0, p().text), egui::StrokeKind::Inside);
                    }
                    let ink = if attention { p().danger } else if selected { p().text } else { p().muted };
                    let centre = if selected { body.left_center() + egui::vec2(16.0, 0.0) } else { rect.center() };
                    if let Some((_, art)) = beside.filter(|(_, art)| sprites::has(art)) {
                        sprites::paint(ui, egui::Rect::from_center_size(centre, egui::Vec2::splat(16.0)), art, sprites::Pose::Still);
                    } else {
                        ui.painter().text(centre, egui::Align2::CENTER_CENTER, glyph, crate::theme::icon_font(15.0), ink);
                    }
                    if let Some(title) = title {
                        let at = egui::pos2(centre.x + 14.0, centre.y - title.size().y / 2.0);
                        ui.painter().galley(at, title, p().text);
                    }
                    if closable && (selected || row.hovered() || tab.has_focus() || x.has_focus() || x.is_pointer_button_down_on()) {
                        let hit = egui::Rect::from_center_size(cross.center(), egui::vec2(cross.width().min(20.0), 20.0));
                        ui.painter().rect_filled(hit, 6, row_fill(ui, &x, false));
                        let ink = if x.hovered() || x.has_focus() { p().text } else { p().muted };
                        ui.painter().text(cross.center(), egui::Align2::CENTER_CENTER, icon::X, crate::theme::icon_font(12.0), ink);
                    }
                    self.hot.insert(hot, body);
                    if selected {
                        self.hot.insert("tab-close", cross);
                        let key = (surface, width.round() as i32, strip.round() as i32);
                        if ui.data(|d| d.get_temp::<(RightTab, i32, i32)>(shown)) != Some(key) {
                            ui.data_mut(|d| d.insert_temp(shown, key));
                            row.scroll_to_me(None);
                        }
                    }
                    let tab = tab.on_hover_text(if attention { format!("{name}: a file has a save error or disk conflict") } else { name.to_owned() });
                    let x = if surface == RightTab::Terminal {
                        self.hot.insert("term-hide", cross);
                        x.on_hover_text("Close tab (terminals keep running)")
                    } else {
                        x.on_hover_text(format!("Close {name}"))
                    };
                    if row.middle_clicked() || x.clicked() && !x.double_clicked() {
                        close = Some(surface);
                    } else if tab.clicked() {
                        self.editor.tab = surface;
                        self.shells.grab = surface == RightTab::Terminal;
                    }
                }
            });
            let new = self.editor.tab == RightTab::Launcher;
            ui.spacing_mut().button_padding = egui::vec2(5.0, 5.0);
            let add = toggle_button(ui, icon::PLUS, "Open another view", "", new);
            self.hot.insert("tab-new", add.rect);
            if add.clicked() {
                self.editor.tab = RightTab::Launcher;
            }
        });
        if let Some(surface) = close {
            if surface == RightTab::Beside {
                self.beside = None;
            }
            self.close_surface(surface);
            if self.editor.opened.is_empty() {
                self.set_panel(false);
            }
        }
    }

    fn launcher(&mut self, ui: &mut Ui) {
        let room = ui.available_height();
        egui::ScrollArea::vertical().id_salt("launcher").auto_shrink([false, true]).show(ui, |ui| self.launcher_rows(ui, room));
    }

    fn launcher_rows(&mut self, ui: &mut Ui, room: f32) {
        const ROW: f32 = 40.0;
        const HEADING: f32 = 18.0;
        const GAP: f32 = 18.0;
        const PAD: f32 = 8.0;
        const GROUPS: [(&str, &[RightTab]); 3] = [
            ("This thread", &[RightTab::SideChat, RightTab::Agents, RightTab::Overview]),
            ("Code", &[RightTab::Code, RightTab::Changes, RightTab::GitHistory, RightTab::Pulls]),
            ("Tools", &[RightTab::Terminal, RightTab::Preview]),
        ];
        let outside = self.no_project();
        let height: f32 = GROUPS.iter().map(|(_, surfaces)| HEADING + ROW * surfaces.len() as f32).sum::<f32>() + GAP * (GROUPS.len() - 1) as f32;
        let font = egui::TextStyle::Body.resolve(ui.style());
        let widest = GROUPS
            .iter()
            .flat_map(|(_, surfaces)| surfaces.iter())
            .map(|surface| ui.painter().layout_no_wrap(surface.describe().0.to_string(), font.clone(), p().text).size().x)
            .fold(0.0, f32::max);
        ui.add_space(((room - height) / 2.0).max(PAD));
        let width = (ui.available_width() - 40.0).clamp(160.0, 240.0);
        let indent = ((width - widest - 17.0 - 8.0) / 2.0 - 8.0).max(0.0);
        let column = egui::Rect::from_min_size(egui::pos2(ui.max_rect().center().x - width / 2.0, ui.cursor().top()), egui::vec2(width, ui.available_height()));
        ui.scope_builder(egui::UiBuilder::new().max_rect(column), |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            for (index, (group, surfaces)) in GROUPS.iter().enumerate() {
                if index > 0 {
                    ui.add_space(GAP);
                }
                ui.allocate_ui_with_layout(egui::vec2(ui.available_width(), 16.0), Layout::left_to_right(Align::Center), |ui| {
                    ui.add_space(8.0 + indent);
                    ui.label(RichText::new(*group).font(medium(11.5)).color(p().faint));
                });
                ui.add_space(2.0);
                for &surface in surfaces.iter().filter(|surface| !outside || !surface.of_project()) {
                    let (name, glyph, hot) = surface.describe();
                    let response = row_of(ui, ROW, name, false, indent, |ui| {
                        ui.label(ico(glyph).size(17.0).color(p().muted));
                        ui.label(RichText::new(name).color(p().text));
                    });
                    self.hot.insert(hot, response.rect);
                    if response.clicked() {
                        self.editor.tab = surface;
                        self.shells.grab = surface == RightTab::Terminal;
                        if surface == RightTab::SideChat {
                            self.side_opened_at = Some(Instant::now());
                            self.side_focus_composer = true;
                        }
                        ui.ctx().request_repaint();
                    }
                }
            }
        });
        ui.add_space(PAD);
    }

    pub(super) fn changes_content(&mut self, ui: &mut Ui) {
        let tab = if self.editor.tab.of_project() && self.no_project() { RightTab::Launcher } else { self.editor.tab };
        if tab != RightTab::Launcher && !self.editor.opened.contains(&tab) {
            self.editor.opened.push(tab);
        }
        let changes = self.changes.take();
        let empty = crate::git::ChangeView::default();
        let view = match &changes {
            Some(Ok(view)) => view,
            _ => &empty,
        };
        let (files, staged) = (view.files.as_slice(), view.staged.as_slice());
        let store = notes_id(&self.git_project, &self.git_thread);
        if matches!(changes, Some(Ok(_))) {
            self.sync_notes(ui, store, view);
        }
        let folders: BTreeSet<&str> = files.iter().chain(staged).map(|f| folder(&f.path)).filter(|dir| !dir.is_empty()).collect();
        Frame::new().inner_margin(Margin { left: 16, right: 20, top: 10, bottom: 10 }).show(ui, |ui| {
            let mut inline = false;
            ui.allocate_ui_with_layout(egui::vec2(ui.available_width(), 32.0), Layout::left_to_right(Align::Center), |ui| {
                ui.add_space(sidebar::under_toggle(ui));
                let covered = super::thread::under_toggles(ui);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if covered > 0.0 {
                        ui.add_space(covered);
                    }
                    ui.spacing_mut().button_padding = egui::vec2(5.0, 5.0);
                    ui.spacing_mut().item_spacing.x = 3.0;
                    self.header_buttons(ui);
                    inline = !self.editor.opened.is_empty() && ui.available_width() >= 190.0_f32.max(self.tabs_width(ui, TAB_SNUG) + 32.0);
                    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                        if inline {
                            self.surface_bar(ui);
                        } else if self.editor.tab == RightTab::Launcher {
                            ui.add(egui::Label::new(RichText::new("New view").font(medium(15.0)).color(p().text)).truncate());
                        }
                    });
                });
            });
            if !inline && !self.editor.opened.is_empty() {
                self.surface_bar(ui);
            }
        });
        match tab {
            RightTab::Overview => {
                self.overview_content(ui, true);
                self.changes = changes;
                return;
            }
            RightTab::Code => {
                self.changes = changes;
                self.code_content(ui);
                return;
            }
            RightTab::Preview => {
                self.changes = changes;
                self.preview_content(ui);
                return;
            }
            RightTab::Terminal => {
                self.changes = changes;
                self.terminals_content(ui);
                return;
            }
            RightTab::Launcher => {
                self.changes = changes;
                self.launcher(ui);
                return;
            }
            RightTab::GitHistory => {
                self.changes = changes;
                self.git_history_content(ui);
                return;
            }
            RightTab::SideChat => {
                self.changes = changes;
                self.side_chat_content(ui);
                return;
            }
            RightTab::Beside => {
                self.changes = changes;
                self.beside_content(ui);
                return;
            }
            RightTab::Agents | RightTab::Pulls => {
                self.changes = changes;
                Frame::new().inner_margin(Margin::symmetric(12, 0)).show(ui, |ui| {
                    if self.editor.tab == RightTab::Agents {
                        self.agents_content(ui);
                    } else {
                        self.pulls_content(ui);
                    }
                });
                return;
            }
            RightTab::Changes => {}
        }
        let (before, after) = self.repo_heads();
        if !after.is_empty() {
            egui::Panel::bottom("repos-after").frame(Frame::new().inner_margin(Margin::symmetric(8, 4))).show_separator_line(true).resizable(false).show(ui, |ui| {
                egui::ScrollArea::vertical().max_height(176.0).show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 1.0;
                    for repo in &after {
                        self.repo_head(ui, repo, false);
                    }
                });
            });
        }
        if let Some((open, closed)) = before.split_last() {
            Frame::new().inner_margin(Margin { left: 8, right: 8, bottom: 6, ..Default::default() }).show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 1.0;
                egui::ScrollArea::vertical().id_salt("repos-before").max_height(176.0).show(ui, |ui| {
                    for repo in closed {
                        self.repo_head(ui, repo, false);
                    }
                });
                self.repo_head(ui, open, true);
            });
        }
        let wide = self.editor.expanded && ui.available_width() >= MASTER_DETAIL && !(files.is_empty() && staged.is_empty());
        let scope = store.with("all-changes");
        let all = ui.data(|d| d.get_temp::<bool>(scope)).unwrap_or(false);
        let chosen = scope.with(("chosen", all));
        let loaded = matches!(changes, Some(Ok(_)));
        let stored_selected = ui.data(|d| d.get_temp::<(bool, String)>(chosen));
        let mut selected = stored_selected.clone().filter(|(side, path)| {
            !loaded || if *side { staged } else { files }.iter().any(|f| f.path == *path)
        });
        if wide && selected.is_none() && loaded {
            let rows = || staged.iter().map(|f| (true, f)).chain(files.iter().map(|f| (false, f)));
            let ticks = self.ticks();
            let first = rows().find(|(_, f)| !ticks.contains_key(&f.viewed)).or_else(|| rows().next());
            selected = first.map(|(side, f)| (side, f.path.clone()));
        }
        let listing = wide || selected.is_none();
        if listing && self.changes_summary(ui, view, &folders, store, all) {
            self.review.confirm = None;
            self.review.error = None;
            self.changes = changes;
            self.changes_job = None;
            self.refresh_changes(ui.ctx());
            ui.label(tag("Checking for changes…"));
            return;
        }
        let mut tools = false;
        if self.git_project.is_some() && self.git_thread == self.thread {
            let focused = self.focused.take();
            let thread = focused.as_ref().map(|(_, t)| t).filter(|t| {
                Some(&t.id) == self.thread.as_ref() && t.loaded && !t.archived && !t.is_worker() && !t.worktree_pending
            });
            tools = thread.is_some();
            let history = thread.is_some_and(|t| self.review_tools(ui, t, store, view));
            self.focused = focused;
            if history {
                self.changes = changes;
                return;
            }
        }
        self.review_error(ui, store);
        if listing && !without_git(&changes) {
            self.changes_footer(ui, view, tools);
        }

        let mut open_editor_path = None;
        let mut asked = None;
        let opened = selected.clone();
        let reading = opened.as_ref().and_then(|(side, path)| if *side { staged } else { files }.iter().find(|f| f.path == *path)).map(|f| f.viewed.clone());
        let unread = reading.filter(|key| !key.is_empty() && !self.ticks().contains_key(key));
        if wide && !self.editor.files_hidden {
            egui::Panel::left("changes-list")
                .resizable(true)
                .default_size(260.0)
                .size_range(220.0..=360.0)
                .show_separator_line(true)
                .frame(Frame::new().inner_margin(Margin::symmetric(6, 4)))
                .show(ui, |ui| {
                    egui::ScrollArea::vertical().id_salt("changes-files").auto_shrink(false).show(ui, |ui| {
                        self.changes_list(ui, view, store, &mut selected, &mut open_editor_path, &mut asked);
                    });
                });
        }
        if let Some((side, path)) = selected.clone().filter(|_| wide || !listing)
            && let Some(file) = if side { staged } else { files }.iter().find(|f| f.path == path)
        {
            if self.reading(ui) && diff::reading_key(ui, egui::Key::V) {
                self.tick(&file.viewed, !self.ticks().contains_key(&file.viewed));
            }
            let back = self.diff_header(ui, file, wide, &mut open_editor_path);
            if back {
                selected = None;
                self.review.confirm = None;
            }
            egui::ScrollArea::vertical().id_salt(("change-detail", chosen, side, &path)).min_scrolled_height(0.0).auto_shrink(false).show(ui, |ui| {
                Frame::new().inner_margin(Margin::symmetric(12, 6)).show(ui, |ui| {
                    self.file_review(ui, &view.root, file, side, store, &mut asked);
                });
            });
        } else {
            egui::ScrollArea::vertical().id_salt("changes-files").min_scrolled_height(0.0).auto_shrink(false).show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
            let settled = matches!(changes, Some(Ok(_))) && self.git_thread.is_some() && !all;
            if files.is_empty() && staged.is_empty() && settled {
                let pr = self.branch_pr().filter(|pr| pr.state == "OPEN");
                let others = view.others;
                if others > 0 {
                    let files = if others == 1 { "file in this folder is" } else { "files in this folder are" };
                    super::activity::empty(ui, "This thread changed nothing", &format!("{others} {files} not committed."));
                } else if !self.side_totals().is_some_and(|(added, removed)| added + removed > 0) {
                    super::activity::empty(ui, "No changes in this thread", "Edits show here as the agent makes them.");
                } else {
                    let next = pr.map_or("Create a pull request when you are ready.".into(), |pr| format!("Pull request #{} is open.", pr.number));
                    super::activity::empty(ui, "Everything is committed", &next);
                }
            } else if without_git(&changes) {
                super::activity::empty(ui, "No Git here", "Changes show once this folder is a Git repository.");
            } else if files.is_empty() && staged.is_empty() {
                let (text, color) = match &changes {
                    Some(Err(e)) => (e.as_str(), p().muted),
                    None if self.git_project.is_none() && self.git_thread.is_some() => ("Worktree unavailable", p().muted),
                    None if self.changes_job.is_some() => ("Checking for changes…", p().faint),
                    _ => ("No changes", p().faint),
                };
                Frame::new().inner_margin(16).show(ui, |ui| {
                    ui.add(egui::Label::new(RichText::new(text).color(color)).wrap());
                    if matches!(changes, Some(Ok(_))) && text == "No changes in this thread" {
                        ui.add(egui::Label::new(RichText::new("There is nothing to review yet.").size(12.0).color(p().faint)).wrap());
                    }
                });
            }
                Frame::new().inner_margin(Margin::symmetric(8, 0)).show(ui, |ui| {
                    self.changes_list(ui, view, store, &mut selected, &mut open_editor_path, &mut asked);
                });
            });
        }
        if selected == opened && unread.is_some_and(|key| self.ticks().contains_key(&key)) {
            selected = self.next_unread(view, selected, wide);
        }
        if selected.is_none() {
            lines::Reader::close(ui, open_lines(store));
        }
        if selected != opened {
            self.review.error = None;
        }
        if loaded || selected.is_some() {
            ui.data_mut(|d| {
                if let Some(selected) = selected {
                    d.insert_temp(chosen, selected);
                } else {
                    d.remove::<(bool, String)>(chosen);
                }
            });
        }
        if let Some((staged, path, ask)) = asked {
            self.answer(ui.ctx(), view, staged, path, ask);
        }
        self.changes = changes;
        if let Some(path) = open_editor_path {
            let path = self.in_code_dir(&path);
            self.open_in_editor(ui.ctx(), path);
        }
    }

    pub(super) fn ticks(&self) -> Arc<crate::viewed::Ticks> {
        self.git_project_id().map(|id| self.core.viewed(&id)).unwrap_or_default()
    }

    fn tick(&self, key: &str, on: bool) {
        if let Some(id) = self.git_project_id() {
            self.core.set_viewed(&id, key, on);
        }
    }

    pub(super) fn reading(&self, ui: &Ui) -> bool {
        !self.terminal_focused() && self.palette.is_none() && !self.show_shortcuts
            && !self.show_settings && self.usage_window.is_none() && ui.memory(|m| m.top_modal_layer().is_none())
    }

    fn next_unread(&self, view: &crate::git::ChangeView, from: Option<(bool, String)>, wide: bool) -> Option<(bool, String)> {
        if !wide {
            return None;
        }
        let ticks = self.ticks();
        let rows: Vec<_> = view.staged.iter().map(|f| (true, f)).chain(view.files.iter().map(|f| (false, f))).collect();
        let at = rows.iter().position(|(side, f)| from.as_ref().is_some_and(|(s, path)| s == side && *path == f.path)).unwrap_or(0);
        let next = rows.iter().cycle().skip(at + 1).take(rows.len()).find(|(_, f)| !f.viewed.is_empty() && !ticks.contains_key(&f.viewed));
        next.map(|(side, f)| (*side, f.path.clone())).or(from)
    }

    fn header_buttons(&mut self, ui: &mut Ui) {
        let (glyph, tip) = if self.editor.expanded { (icon::ARROWS_IN_SIMPLE, "Back to thread") } else { (icon::ARROWS_OUT_SIMPLE, "Full view") };
        let full = toggle_button(ui, glyph, tip, "", false);
        self.hot.insert("editor-expand", full.rect);
        if full.clicked() {
            self.editor.expanded = !self.editor.expanded;
            ui.ctx().request_repaint();
        }
    }

    fn wrap_button(&mut self, ui: &mut Ui) {
        let wrap = self.core.lock().settings.diff_wrap;
        let tip = if wrap { "Keep lines on one row" } else { "Wrap long lines" };
        let lines = toggle_button(ui, icon::ARROW_U_DOWN_LEFT, tip, "", wrap);
        self.hot.insert("diff-wrap", lines.rect);
        if lines.clicked() {
            self.core.update(|st| st.settings.diff_wrap = !wrap);
        }
    }

    fn spacing_button(&mut self, ui: &mut Ui) {
        let hidden = self.core.lock().settings.diff_spacing;
        let tip = if hidden { "Show spacing changes" } else { "Hide spacing changes" };
        let spacing = toggle_button(ui, icon::PARAGRAPH, tip, "", hidden);
        self.hot.insert("diff-spacing", spacing.rect);
        if spacing.clicked() {
            self.core.update(|st| st.settings.diff_spacing = !hidden);
        }
    }

    fn line_switches(&mut self, ui: &mut Ui) {
        let (mut hidden, mut wrap) = {
            let st = self.core.lock();
            (st.settings.diff_spacing, st.settings.diff_wrap)
        };
        let spacing = menu_switch(ui, "Ignore spacing", &mut hidden).inner.0;
        let wrapped = menu_switch(ui, "Wrap long lines", &mut wrap).inner.0;
        if spacing || wrapped {
            self.core.update(|st| (st.settings.diff_spacing, st.settings.diff_wrap) = (hidden, wrap));
            ui.close();
        }
    }

    fn changes_summary(&mut self, ui: &mut Ui, view: &crate::git::ChangeView, folders: &BTreeSet<&str>, store: egui::Id, all: bool) -> bool {
        let mut scope = all;
        let split = self.core.lock().settings.diff_split;
        let whole = ui.available_width();
        let idle = self.git_job.is_none() && !self.review.busy();
        Frame::new().inner_margin(Margin::symmetric(16, 0)).show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 3.0;
                    let refresh = reloading(ui, icon::ARROW_CLOCKWISE, self.changes_job.is_some(), |ui| ui.add_enabled_ui(idle, |ui| toggle_button(ui, icon::ARROW_CLOCKWISE, "Refresh changes", "", false)).inner);
                    if refresh.clicked() {
                        self.refresh_changes(ui.ctx());
                    }
                    let folded_all = folders.iter().all(|dir| folded(ui, store, dir));
                    let (fold_glyph, fold_tip) = if folded_all { (icon::ARROWS_OUT_LINE_VERTICAL, "Expand folders") } else { (icon::ARROWS_IN_LINE_VERTICAL, "Collapse folders") };
                    let split_tip = if split { "Unified diff" } else { "Split diff" };
                    let (mut fold, mut swap) = (false, false);
                    if whole < 360.0 {
                        let more = toggle_button(ui, icon::DOTS_THREE, "View options", "", false);
                        self.hot.insert("diff-view", more.rect);
                        egui::Popup::menu(&more).show(|ui| {
                            menu_list(ui);
                            fold = !folders.is_empty() && menu_item(ui, fold_glyph, fold_tip, "", p().text).clicked();
                            swap = menu_item(ui, icon::COLUMNS, split_tip, "", p().text).clicked();
                            if fold || swap {
                                ui.close();
                            }
                            self.line_switches(ui);
                        });
                    } else {
                        fold = !folders.is_empty() && toggle_button(ui, fold_glyph, fold_tip, "", false).clicked();
                        let layout = toggle_button(ui, icon::COLUMNS, split_tip, "", split);
                        self.hot.insert(if split { "diff-unified" } else { "diff-split" }, layout.rect);
                        swap = layout.clicked();
                        self.spacing_button(ui);
                        self.wrap_button(ui);
                    }
                    if fold {
                        for dir in folders {
                            ui.data_mut(|d| d.insert_temp(store.with(("folder", *dir)), !folded_all));
                        }
                    }
                    if swap {
                        self.core.update(|st| st.settings.diff_split = !split);
                        if !split && whole < diff::SPLIT_EXPANDS_BELOW {
                            self.editor.expanded = true;
                        }
                    }
                    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                        if self.git_thread.is_some() {
                            let label = format!("All · {}", view.all_files);
                            let switch = ui.add_enabled_ui(idle, |ui| choice(ui, "Changes from", &mut scope, &[(false, "This thread"), (true, label.as_str())]));
                            self.hot.insert("changes-scope", switch.response.rect);
                        } else {
                            ui.label(tag(&format!("All · {}", view.all_files)));
                        }
                    });
                });
            });
        });
        ui.add_space(6.0);
        if scope != all {
            ui.data_mut(|d| d.insert_temp(store.with("all-changes"), scope));
            ui.ctx().request_repaint();
        }
        scope != all
    }

    fn diff_header(&mut self, ui: &mut Ui, file: &FileChange, wide: bool, editor: &mut Option<String>) -> bool {
        let mut back = false;
        Frame::new().inner_margin(Margin::symmetric(12, 2)).show(ui, |ui| {
            ui.horizontal(|ui| {
                if wide {
                    let tip = if self.editor.files_hidden { "Show files" } else { "Hide files" };
                    let toggle = toggle_button(ui, icon::SIDEBAR_SIMPLE, tip, "", false);
                    self.hot.insert("diff-files", toggle.rect);
                    if toggle.clicked() {
                        self.editor.files_hidden = !self.editor.files_hidden;
                    }
                } else {
                    let response = toggle_button(ui, icon::ARROW_LEFT, "Back to changes", "", false);
                    self.hot.insert("diff-back", response.rect);
                    back = response.clicked();
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = if wide { 4.0 } else { 0.0 };
                    if !file.viewed.is_empty() {
                        let on = self.ticks().contains_key(&file.viewed);
                        let mark = viewed_box(ui, on, &file.path, "Viewed (V)");
                        self.hot.insert("viewed-open", mark.rect);
                        if mark.clicked() {
                            self.tick(&file.viewed, !on);
                        }
                    }
                    let on_disk = file.status != 'D';
                    let (mut open, mut copy) = (false, false);
                    if wide {
                        open = ui.add_enabled_ui(on_disk, |ui| toggle_button(ui, icon::ARROW_SQUARE_OUT, "Open in editor", "", false)).inner.clicked();
                        copy = toggle_button(ui, icon::COPY, "Copy path", "", false).clicked();
                    } else {
                        let more = toggle_button(ui, icon::DOTS_THREE, "File options", "", false);
                        self.hot.insert("diff-file", more.rect);
                        egui::Popup::menu(&more).show(|ui| {
                            menu_list(ui);
                            open = ui.add_enabled_ui(on_disk, |ui| menu_item(ui, icon::ARROW_SQUARE_OUT, "Open in editor", "", p().text)).inner.clicked();
                            copy = menu_item(ui, icon::COPY, "Copy path", "", p().text).clicked();
                            if open || copy {
                                ui.close();
                            }
                            if !file.lines.is_empty() {
                                self.line_switches(ui);
                            }
                        });
                        ui.add_space(4.0);
                    }
                    if open {
                        *editor = Some(file.path.clone());
                    }
                    if copy {
                        ui.ctx().copy_text(file.path.clone());
                        self.toast_as(Tone::Good, "Copied path");
                    }
                    ui.label(line_counts(file.added, file.removed));
                    ui.add_space(4.0);
                    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                        path_label(ui, &file.path, mono(12.0), p().text);
                    });
                });
            });
        });
        back
    }

    fn review_error(&mut self, ui: &mut Ui, store: egui::Id) {
        let Some((_, error)) = self.review.error.clone().filter(|(owner, _)| *owner == store) else { return };
        Frame::new().outer_margin(Margin::symmetric(12, 4)).show(ui, |ui| {
            error_state_with(ui, "That didn't work", &error, |ui| {
                if icon_pill_button(ui, icon::ARROWS_CLOCKWISE, "Refresh diff", "Refresh diff").clicked() {
                    self.review.error = None;
                    self.refresh_changes(ui.ctx());
                }
                if ui.add(secondary_button("Dismiss")).clicked() {
                    self.review.error = None;
                }
            });
        });
    }

    fn changes_list(
        &mut self,
        ui: &mut Ui,
        view: &crate::git::ChangeView,
        store: egui::Id,
        selected: &mut Option<(bool, String)>,
        open_editor: &mut Option<String>,
        asked: &mut Option<(bool, String, diff::Ask)>,
    ) {
        ui.spacing_mut().item_spacing.y = 0.0;
        let ticks = self.ticks();
        let keys: Vec<_> = view.staged.iter().chain(&view.files).map(|f| &f.viewed).filter(|key| !key.is_empty()).collect();
        if !keys.is_empty() {
            ui.allocate_ui_with_layout(egui::vec2(ui.available_width(), 24.0), Layout::right_to_left(Align::Center), |ui| {
                ui.add_space(8.0);
                ui.label(viewed_count(keys.iter().filter(|key| ticks.contains_key(**key)).count(), keys.len()));
            });
        }
        if view.staged.is_empty() {
            return self.file_rows(ui, &view.files, false, store, selected, open_editor, asked);
        }
        for (name, files, side) in [("Staged", &view.staged, true), ("Unstaged", &view.files, false)] {
            let key = if side { "\0staged" } else { "\0unstaged" };
            let disc_id = store.with(("folder-disc", key));
            let open = !folded(ui, store, key);
            let openness = disclosure_openness(ui.ctx(), disc_id, open);
            if !side {
                ui.add_space(12.0);
            }
            let resp = row(ui, name, false, 0.0, |ui| {
                ui.style_mut().interaction.selectable_labels = false;
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.label(tag(&files.len().to_string()));
                    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                        let (caret_rect, _) = ui.allocate_exact_size(egui::vec2(14.0, 14.0), Sense::hover());
                        disclosure_caret(ui, caret_rect, openness, p().faint, 12.0);
                        ui.label(RichText::new(name).font(medium(11.5)).color(p().faint));
                    });
                });
            });
            let next_open = if resp.clicked() {
                ui.data_mut(|d| d.insert_temp(store.with(("folder", key)), open));
                !open
            } else {
                open
            };
            disclosure_body(ui, disc_id, next_open, |ui| {
                self.file_rows(ui, files, side, store, selected, open_editor, asked);
            });
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn file_rows(
        &mut self,
        ui: &mut Ui,
        files: &[FileChange],
        staged: bool,
        store: egui::Id,
        selected: &mut Option<(bool, String)>,
        open_editor: &mut Option<String>,
        asked: &mut Option<(bool, String, diff::Ask)>,
    ) {
        let mut groups: Vec<(&str, Vec<&FileChange>)> = vec![];
        for f in files {
            let dir = folder(&f.path);
            match groups.iter_mut().find(|g| g.0 == dir) {
                Some(g) => g.1.push(f),
                None => groups.push((dir, vec![f])),
            }
        }
        let ticks = self.ticks();
        ui.push_id(staged, |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            for (dir, group) in &groups {
                let open = dir.is_empty() || !folded(ui, store, dir);
                if !dir.is_empty() {
                    let resp = row(ui, dir, false, 0.0, |ui| {
                        ui.style_mut().interaction.selectable_labels = false;
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            ui.label(tag(&group.len().to_string()));
                            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                                ui.label(ico(if open { icon::CARET_DOWN } else { icon::CARET_RIGHT }).color(p().faint));
                                ui.add(egui::Label::new(RichText::new(*dir).color(p().muted)).truncate().show_tooltip_when_elided(false))
                                    .on_hover_text(*dir);
                            });
                        });
                    });
                    if resp.clicked() {
                        ui.data_mut(|d| d.insert_temp(store.with(("folder", *dir)), open));
                    }
                }
                if !open {
                    continue;
                }
                for f in group {
                    let current = selected.as_ref().is_some_and(|(side, path)| *side == staged && *path == f.path);
                    let mut hunks = self.hunk_controls(staged, (false, false), false);
                    let focus = ui.id().with(("row-actions", &f.path));
                    let mut focused = false;
                    let viewed = ticks.contains_key(&f.viewed);
                    let mut mark = None;
                    let resp = row(ui, &f.path, current, if dir.is_empty() { 0.0 } else { 16.0 }, |ui| {
                        ui.style_mut().interaction.selectable_labels = false;
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            ui.spacing_mut().item_spacing.x = 4.0;
                            if !f.viewed.is_empty() {
                                mark = Some(viewed_box(ui, viewed, &f.path, "Viewed"));
                            }
                            let counts = ui.available_width() >= COUNTS_MIN;
                            if f.removed > 0 && counts {
                                ui.label(tag(&format!("−{}", f.removed)).color(p().removed()));
                            }
                            if f.added > 0 && counts {
                                ui.label(tag(&format!("+{}", f.added)).color(p().added()));
                            }
                            if f.live {
                                let shown = ui.rect_contains_pointer(ui.max_rect().expand2(egui::vec2(8.0, 0.0))) || ui.data(|d| d.get_temp::<bool>(focus)).unwrap_or(false);
                                ui.scope(|ui| {
                                    ui.set_opacity(if shown { 1.0 } else { 0.0 });
                                    focused = diff::file_actions(ui, f, &mut hunks);
                                });
                            }
                            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                                ui.label(RichText::new(f.status.to_string()).font(mono(12.0)).color(status_color(f.status)));
                                let filename = &f.path[f.path.rfind('/').map_or(0, |i| i + 1)..];
                                ui.add(egui::Label::new(RichText::new(filename).color(if viewed { p().faint } else { p().text })).truncate().show_tooltip_when_elided(false))
                                    .on_hover_text(&f.path);
                            });
                        });
                    });
                    ui.data_mut(|d| d.insert_temp(focus, focused));
                    if f.live && !staged {
                        diff::file_confirmation(ui, f, &mut hunks);
                    }
                    if let Some(ask) = hunks.asked {
                        *asked = Some((staged, f.path.clone(), ask));
                    }
                    self.hot.entry(if staged { "staged-file" } else { "changed-file" }).or_insert(resp.rect);
                    if let Some(mark) = mark {
                        self.hot.entry("viewed-file").or_insert(mark.rect);
                        if mark.clicked() {
                            self.tick(&f.viewed, !viewed);
                        }
                    }
                    let root = self.git_dir();
                    resp.context_menu(|ui| {
                        menu_list(ui);
                        if f.status != 'D' && menu_item(ui, icon::ARROW_SQUARE_OUT, "Open in editor", "", p().text).clicked() {
                            *open_editor = Some(f.path.clone());
                            ui.close();
                        }
                        if menu_item(ui, icon::COPY, "Copy path", "", p().text).clicked() {
                            ui.ctx().copy_text(f.path.clone());
                            ui.close();
                        }
                        if let Some(root) = &root
                            && menu_item(ui, icon::FOLDER_OPEN, "Show in Finder", "", p().text).clicked()
                        {
                            reveal_in_finder(format!("{root}/{}", f.path));
                            ui.close();
                        }
                    });
                    if resp.clicked() {
                        *selected = Some((staged, f.path.clone()));
                    }
                }
            }
        });
    }

    fn hunk_controls(&mut self, staged: bool, (split, wrap): (bool, bool), navigate: bool) -> diff::Hunks<'_> {
        diff::Hunks {
            staged,
            split,
            wrap,
            navigate,
            ready: !self.review.busy() && !self.review.outdated && self.git_job.is_none(),
            review: &self.review,
            reader: None,
            asked: None,
            hot: &mut self.hot,
        }
    }

    fn file_review(&mut self, ui: &mut Ui, root: &str, file: &FileChange, staged: bool, store: egui::Id, asked: &mut Option<(bool, String, diff::Ask)>) {
        let (layout, quiet) = {
            let st = self.core.lock();
            ((st.settings.diff_split, st.settings.diff_wrap), st.settings.diff_spacing)
        };
        if let Some(pair) = pictures::pair(root, &file.path, &file.blob, file.live && !staged).filter(|_| file.lines.is_empty()) {
            if let Some(note) = file.note.filter(|note| *note != crate::git::BINARY_NOTE) {
                ui.add(egui::Label::new(tag(note)).wrap());
            }
            pictures::show(ui, &pair, ui.clip_rect().height() - 16.0);
            return;
        }
        let reader = lines::Reader::open(ui, open_lines(store), file.into(), lines::Source::of(root, file, file.live && !staged), quiet);
        if reader.moved {
            self.refresh_changes(ui.ctx());
        }
        if quiet && lines::spacing_matters(&file.path) {
            ui.add(egui::Label::new(RichText::new("Spacing matters in this file").size(12.5).color(p().warn)).wrap());
            ui.add_space(6.0);
        }
        let navigate = self.reading(ui);
        let mut hunks = self.hunk_controls(staged, layout, navigate);
        hunks.reader = Some(&reader);
        diff::diff_body(ui, file, store, true, Some(&mut hunks));
        if let Some(ask) = hunks.asked {
            *asked = Some((staged, file.path.clone(), ask));
        }
    }

    fn answer(&mut self, ctx: &egui::Context, view: &crate::git::ChangeView, staged: bool, path: String, ask: diff::Ask) {
        let (action, hunk, confirm) = match ask {
            diff::Ask::Run(action, hunk) => (action, hunk, false),
            diff::Ask::Confirm(hunk) => (crate::git::Move::Discard, hunk, true),
            diff::Ask::Cancel => {
                self.review.confirm = None;
                ctx.request_repaint();
                return;
            }
        };
        let asked_earlier = self.review.confirm.clone().filter(|r| {
            !confirm && r.action == action && r.target.path == path && r.target.staged == staged && r.target.hunk == hunk
        });
        if let Some(request) = asked_earlier {
            self.start_review(ctx, diff::Work::Review(request));
            return;
        }
        let list = if staged { &view.staged } else { &view.files };
        let Some(file) = list.iter().find(|f| f.path == path) else { return };
        let spacing = if !self.core.lock().settings.diff_spacing {
            0
        } else if let Some(hunk) = &hunk {
            let text = String::from_utf8_lossy(hunk);
            lines::spacing_changes(&text.lines().filter(|line| !line.starts_with('\\')).map(str::to_owned).collect::<Vec<_>>())
        } else {
            lines::spacing_changes(&file.lines)
        };
        let request = diff::Request {
            action,
            spacing,
            thread: self.git_thread.clone().filter(|_| view.committable.contains(&path)),
            target: crate::git::Target { root: view.root.clone(), renamed_from: file.renamed_from.clone(), seen: file.seen.clone(), path, staged, hunk },
            owner: notes_id(&self.git_project, &self.git_thread),
        };
        if confirm {
            self.review.confirm = Some(request);
            ctx.request_repaint();
        } else {
            self.start_review(ctx, diff::Work::Review(request));
        }
    }

    fn review_tools(&mut self, ui: &mut Ui, t: &Thread, store: egui::Id, view: &crate::git::ChangeView) -> bool {
        let open = store.with("checkpoints");
        let mut expanded = ui.data(|d| d.get_temp::<bool>(open)).unwrap_or(false);
        let (enabled, available) = {
            let st = self.core.lock();
            let Some(current) = st.thread(&t.id).filter(|t| !t.archived && !t.worktree_pending) else { return false };
            (st.settings.prefs(current.provider).enabled, self.git_job.is_none() && !current.busy())
        };
        Frame::new().inner_margin(Margin::symmetric(16, 4)).show(ui, |ui| {
            let width = ui.available_rect_before_wrap().x_range();
            let mut tabs = [egui::Rect::NOTHING; 2];
            let nav = ui.horizontal(|ui| {
                for (active, label) in [(false, "Files"), (true, "Checkpoints")] {
                    let color = if expanded == active { p().text } else { p().muted };
                    let tab = ui.add(egui::Button::new(RichText::new(label).color(color)).frame_when_inactive(false));
                    if tab.clicked() {
                        expanded = active;
                    }
                    tab.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::SelectableLabel, true, expanded == active, label));
                    tabs[usize::from(active)] = tab.rect;
                }
                self.hot.insert("checkpoints", tabs[1]);
                ui.data_mut(|d| d.insert_temp(open, expanded));
                let reviewer = self.reviewer();
                let (by, running, why) = self.opinion_from(&reviewer, view);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let label = if running { "Reviewing…" } else { "Review" };
                    let mut face = egui::Atoms::new(ico(icon::EYE).color(p().muted));
                    let roomy = ui.available_width() >= 120.0;
                    if roomy {
                        face.push_right(RichText::new(label).color(p().muted));
                    }
                    face.push_right(ico(icon::CARET_DOWN).size(12.0).color(p().faint));
                    let mut review = ui.add(egui::Button::new(face).frame_when_inactive(false));
                    review.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, label));
                    if !roomy {
                        review = review.on_hover_text(label);
                    }
                    self.hot.insert("review-menu", review.rect);
                    egui::Popup::menu(&review).show(|ui| {
                        menu_list(ui);
                        let last = crate::core::last_request(&t.items).is_some_and(|i| i.snapshot.is_some());
                        for (glyph, label, scope) in [(icon::GIT_DIFF, "Uncommitted changes", ""), (icon::CLOCK_COUNTER_CLOCKWISE, "Last turn", "last"), (icon::GIT_BRANCH, "Current branch", "branch")] {
                            let tip = if !enabled {
                                "Enable this provider in Settings"
                            } else if !available {
                                "Wait for the current operation to finish"
                            } else {
                                "No checkpoint for the last turn"
                            };
                            if ui.add_enabled_ui(enabled && available && (scope != "last" || last), |ui| menu_item(ui, glyph, label, "", p().text)).inner.on_disabled_hover_text(tip).clicked() {
                                self.core.review(&t.id, scope);
                                ui.close();
                            }
                        }
                        ui.separator();
                        let item = ui.add_enabled_ui(why.is_none(), |ui| menu_item(ui, icon::USERS, "Second opinion", "", p().text)).inner;
                        let item = item.on_hover_text(opinion_tip(by)).on_disabled_hover_text(why.unwrap_or_default());
                        self.hot.insert("review", item.rect);
                        if item.clicked() {
                            self.ask_reviewer(by, reviewer.own, view);
                            ui.close();
                        }
                    });
                });
            });
            ui.painter().hline(width, nav.response.rect.bottom(), Stroke::new(1.0, p().line));
            let selected = tabs[usize::from(expanded)];
            ui.painter().hline(selected.x_range(), selected.bottom(), Stroke::new(2.0, p().accent));
            if !expanded {
                return;
            }
            ui.add_space(10.0);
            let snapshots = checkpoints(&t.items);
            if snapshots.is_empty() {
                ui.label(tag("No saved checkpoints in this thread"));
                return;
            }
            let can_restore = available && self.core.can_undo(&t.id);
            let hint = if can_restore {
                "Undo affects all files in this folder, including edits made outside this thread."
            } else {
                "Wait for work in this folder to finish before restoring files."
            };
            ui.add(egui::Label::new(RichText::new(hint).size(12.0).color(p().muted)).wrap());
            let selection = open.with("selection");
            let mut selected = ui.data(|d| d.get_temp::<String>(selection));
            egui::ScrollArea::vertical().id_salt(open).max_height(128.0).show_rows(ui, 32.0, snapshots.len(), |ui, range| {
                for index in range {
                    let item = snapshots[index];
                    let title = item.text.trim().lines().next().unwrap_or("Image attachment");
                    let label = format!("{}  {}", snapshots.len() - index, title.chars().take(120).collect::<String>());
                    let current = selected.as_ref() == Some(&item.id);
                    let response = row(ui, &label, current, 0.0, |ui| {
                        ui.add(egui::Label::new(label.as_str()).truncate());
                    }).on_hover_text(label.as_str());
                    if index == 0 {
                        self.hot.insert("checkpoint-first", response.rect);
                    }
                    if response.clicked() {
                        selected = Some(item.id.clone());
                        ui.data_mut(|d| d.insert_temp(selection, item.id.clone()));
                    }
                }
            });
            if let Some(index) = snapshots.iter().position(|i| Some(&i.id) == selected.as_ref()) {
                let item = snapshots[index];
                ui.add_space(8.0);
                ui.label(tag(&format!("Before prompt {}", snapshots.len() - index)));
                ui.add_enabled_ui(can_restore, |ui| {
                    ui.horizontal_wrapped(|ui| self.user_actions(ui, t, item, true));
                });
            }
        });
        expanded
    }

    pub(super) fn closes(&self) -> Option<String> {
        self.core.lock().thread(self.git_thread.as_ref()?)?.closes()
    }

    /// The provider that writes this thread's drafts: its own, when it can.
    pub(super) fn drafter(&self) -> Option<Provider> {
        let st = self.core.lock();
        let provider = self.git_thread.as_ref().and_then(|id| st.thread(id)).map_or_else(|| st.settings.provider(), |t| t.provider);
        st.settings.prefs(provider).enabled.then_some(provider)
    }

    pub(super) fn start_draft(&mut self, ctx: &egui::Context, owner: egui::Id, diff: Option<String>) {
        let (Some(provider), Some(cwd), None) = (self.drafter(), self.git_project.clone(), &self.draft_job) else { return };
        self.draft_error = None;
        let (core, for_pull, project, issue) = (self.core.clone(), diff.is_none(), self.git_project_id().unwrap_or_default(), self.closes());
        self.draft_job = Some((owner, for_pull, spawn_job(ctx, move || {
            let text = match &diff {
                Some(diff) => crate::draft::commit(&core, provider, &project, &cwd, diff).map(|title| (title, String::new())),
                None => crate::draft::pull(&core, provider, &project, &cwd).map(|(title, body)| (title, crate::draft::closing(body, issue.as_deref(), &cwd))),
            };
            let what = provider.short_label();
            text.map_err(|why| {
                core.log_event("draft", "", serde_json::json!({"provider": what, "error": crate::github::one_line(&why, 300)}));
                if why.contains("no commits") { format!("{why}.") } else { format!("Could not write a draft. {what} did not answer.") }
            })
        })));
    }

    fn finish_draft(&mut self, ctx: &egui::Context) {
        let Some((owner, for_pull, result)) = self.draft_job.as_ref().and_then(|(owner, pull, job)| Some((*owner, *pull, job.lock().unwrap_or_else(|e| e.into_inner()).take()?))) else {
            return;
        };
        self.draft_job = None;
        match result {
            Err(why) => self.draft_error = Some((owner, why)),
            Ok((title, body)) if for_pull => {
                // Words typed while it was writing stay.
                if let Some(form) = self.pr_forms.get_mut(&owner).filter(|f| f.title.is_empty() && f.body.is_empty()) {
                    (form.title, form.body) = (title, body);
                }
            }
            Ok((title, _)) if owner == notes_id(&self.git_project, &self.git_thread) => self.commit_msg = title,
            Ok((title, _)) => {
                ctx.data_mut(|d| d.insert_temp(owner.with("commit"), title));
            }
        }
    }

    fn sync_notes(&mut self, ui: &mut Ui, store: egui::Id, view: &crate::git::ChangeView) {
        let dropped = ui.data_mut(|d| d.remove_temp::<Vec<DiffNote>>(DiffNote::dropped(store))).unwrap_or_default();
        if let Some(thread) = self.review_thread() {
            for note in &dropped {
                if let Some((_, card)) = &note.by {
                    self.core.drop_findings(&thread, card, Some((&note.path, note.line, &note.note)));
                }
            }
        }
        let found = self.latest_review().map_or_else(Vec::new, |(card, _)| self.review_comments(card));
        ui.data_mut(|d| {
            let notes = d.get_temp_mut_or_default::<Vec<DiffNote>>(store);
            notes.retain(|c| c.by.is_none());
            notes.extend(found);
            notes.retain(|c| c.still_in(view.files.iter().chain(&view.staged)));
        });
    }

    fn review_comments(&mut self, card: Item) -> Vec<DiffNote> {
        let Kind::Review { by, .. } = card.kind else { return vec![] };
        match &self.review_notes {
            Some((id, detail, notes)) if *id == card.id && *detail == card.detail => notes.clone(),
            _ => {
                let notes: Vec<DiffNote> = card.findings().into_iter().map(|f| DiffNote::from_review(f, by, &card.id)).collect();
                self.review_notes = Some((card.id, card.detail, notes.clone()));
                notes
            }
        }
    }

    fn draft_failure(&mut self, ui: &mut Ui, owner: egui::Id) -> bool {
        let Some((_, why)) = self.draft_error.clone().filter(|(of, _)| *of == owner) else { return false };
        error_state(ui, "Could not write a draft", &why, Some("Try again"))
    }

    fn pr_form(&mut self, ui: &mut Ui, owner: egui::Id) {
        if let Some(form) = self.pr_forms.get_mut(&owner)
            && let Some(base) = form.base_job.as_ref().and_then(|job| job.lock().unwrap_or_else(|e| e.into_inner()).take())
        {
            (form.base, form.base_job) = (base, None);
        }
        if self.draft_failure(ui, owner) {
            self.start_draft(ui.ctx(), owner, None);
        }
        let writing = self.draft_job.as_ref().is_some_and(|(of, pull, _)| *of == owner && *pull);
        let creating = !self.pulling && self.git_job.as_ref().is_some_and(|(_, of, msg, _)| *of == owner && msg.is_none());
        let idle = self.git_job.is_none() && !self.review.busy();
        let Some(form) = self.pr_forms.get_mut(&owner) else { return };
        let heading = form.base.as_ref().map_or("New pull request".into(), |base| format!("New pull request into {base}"));
        ui.label(RichText::new(heading).size(12.0).color(p().muted));
        let hint = |text: &str| RichText::new(if writing { "Writing…" } else { text }).color(p().muted);
        let title = egui::TextEdit::singleline(&mut form.title).id(owner.with("pr-title")).hint_text(hint("Title"));
        let title = ui.add(title.background_color(p().tint).desired_width(f32::INFINITY).margin(Margin::symmetric(12, 8)));
        self.hot.insert("pr-title", title.rect);
        let body = egui::TextEdit::multiline(&mut form.body).id(owner.with("pr-body")).hint_text(hint("Description")).desired_rows(4);
        egui::ScrollArea::vertical().id_salt("pr-body").max_height(180.0).show(ui, |ui| {
            ui.add(body.background_color(p().tint).desired_width(f32::INFINITY).margin(Margin::symmetric(12, 8)));
        });
        let ready = idle && !form.title.trim().is_empty();
        ui.horizontal(|ui| {
            let create = ui.add_enabled(ready, primary_button(if creating { "Creating PR…" } else { "Create PR" }));
            let create = create.on_disabled_hover_text(if idle { "Write a title first" } else { "Waiting for Git" });
            self.hot.insert("pr-create", create.rect);
            if create.clicked() {
                self.create_pull(ui.ctx());
            }
            if ui.add_enabled(!creating, egui::Button::new("Cancel").min_size(egui::vec2(0.0, 28.0))).clicked() {
                self.pr_forms.remove(&owner);
                self.draft_error = None;
            }
        });
    }

    fn git_result(&self, ui: &mut Ui, store: egui::Id) {
        if let Some((owner, note)) = &self.git_note
            && *owner == store
        {
            let (text, color) = match note {
                Ok(t) => (t.as_str(), p().muted),
                Err(e) => (e.as_str(), p().danger),
            };
            egui::ScrollArea::vertical().max_height(88.0).min_scrolled_height(0.0).show(ui, |ui| {
                ui.add(egui::Label::new(RichText::new(text).size(12.0).color(color)).selectable(true).wrap());
            });
        }
    }

    pub(super) fn commit_field(&mut self, ui: &mut Ui, owner: egui::Id, view: &crate::git::ChangeView) {
        let staged = !view.staged.is_empty();
        let nothing = !staged && view.committable.is_empty();
        let drafter = self.drafter();
        let writing = self.draft_job.as_ref().is_some_and(|(of, pull, _)| *of == owner && !*pull);
        let mut draft = self.draft_failure(ui, owner);
        Frame::new().fill(p().tint).corner_radius(8).inner_margin(Margin { left: 12, right: 4, top: 3, bottom: 3 }).show(ui, |ui| {
            ui.allocate_ui_with_layout(egui::vec2(ui.available_width(), 28.0), Layout::right_to_left(Align::Center), |ui| {
                let enabled = !nothing && self.draft_job.is_none() && self.git_job.is_none() && drafter.is_some();
                let button = ui.add_enabled_ui(enabled, |ui| toggle_button(ui, icon::LIGHTNING, "Draft commit message from the diff", "", false)).inner
                    .on_disabled_hover_text(if drafter.is_none() { "This thread's provider cannot write drafts" } else if nothing { "No changes to describe" } else { "Waiting for the last draft or Git" });
                self.hot.insert("draft-commit", button.rect);
                draft |= button.clicked();
                let hint = if writing { "Writing…" } else { "Commit message" };
                let edit = egui::TextEdit::singleline(&mut self.commit_msg).id(owner.with("commit-edit")).hint_text(RichText::new(hint).color(p().muted));
                ui.add(edit.frame(Frame::NONE).interactive(!writing).desired_width(ui.available_width()));
            });
        });
        if draft {
            self.commit_msg.clear();
            let diff = if staged { crate::draft::diff_text(view.staged.iter()) } else { crate::draft::diff_text(view.files.iter().filter(|f| view.committable.contains(&f.path))) };
            self.start_draft(ui.ctx(), owner, Some(diff));
        }
    }

    // The project view keeps its reviews in a thread it never selects, so the diff stays on screen.
    fn review_thread(&self) -> Option<String> {
        if self.git_thread.is_some() {
            return self.git_thread.clone();
        }
        let (project, holder) = self.project_review.as_ref()?;
        if self.git_project_id().as_ref() != Some(project) {
            return None;
        }
        self.core.ensure_loaded(holder);
        self.core.lock().thread(holder).map(|t| t.id.clone())
    }

    fn latest_review(&self) -> Option<(Item, bool)> {
        let thread = self.review_thread()?;
        let st = self.core.lock();
        let items = &st.thread(&thread)?.items;
        let at = items.iter().rposition(|i| matches!(i.kind, Kind::Review { .. }))?;
        Some((items[at].clone(), !items[at..].iter().any(|i| i.kind == Kind::User)))
    }

    fn reviewer(&self) -> Reviewer {
        let last = self.latest_review();
        let st = self.core.lock();
        let thread = self.git_thread.as_deref().and_then(|id| st.thread(id));
        let own = thread.map_or_else(|| st.settings.provider(), |t| t.provider);
        Reviewer { own, last }
    }

    fn cli_found(&mut self, by: Provider, path: &str) -> bool {
        match self.review_cli.get(&by) {
            Some((at, searched, found)) if searched == path && at.elapsed() < Duration::from_secs(5) => *found,
            _ => {
                let found = crate::env::resolve(by.name(), path).is_some();
                self.review_cli.insert(by, (Instant::now(), path.to_string(), found));
                found
            }
        }
    }

    fn unready(&mut self, by: Provider) -> Option<String> {
        let name = by.short_label();
        let prefs = self.core.lock().settings.prefs(by).clone();
        if !prefs.enabled {
            Some(format!("Turn on {name} in Settings › Providers to review with it."))
        } else if !self.cli_found(by, &prefs.path) {
            Some(format!("Install {name} and sign in to review with it."))
        } else {
            None
        }
    }

    fn review_outcome(&mut self, ui: &mut Ui, reviewer: &Reviewer, view: &crate::git::ChangeView) {
        let Some((card, true)) = &reviewer.last else { return };
        let Kind::Review { by, state } = card.kind else { return };
        match state {
            Reviewed::Found(0) => {
                ui.horizontal(|ui| {
                    ui.label(ico(icon::CHECK_CIRCLE).color(p().good));
                    ui.add(egui::Label::new(RichText::new(format!("{} found nothing to fix.", by.short_label())).color(p().muted)).wrap());
                });
            }
            Reviewed::Failed => {
                let instead = if by == reviewer.own { self.picked_reviewer(reviewer) } else { reviewer.own };
                let independent = self.git_thread.as_deref().is_none_or(|id| {
                    let st = self.core.lock();
                    st.thread(id).is_none_or(|t| t.independent(instead, &st.settings.copilot.model))
                });
                let offered = instead != by && independent && self.unready(instead).is_none();
                Frame::new()
                    .fill(p().bad.gamma_multiply(0.12))
                    .stroke(Stroke::new(1.0, p().bad.gamma_multiply(0.45)))
                    .corner_radius(10)
                    .inner_margin(Margin::symmetric(12, 10))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.add(egui::Label::new(RichText::new(&card.detail).size(12.5).color(p().text)).selectable(true).wrap());
                        if offered {
                            ui.add_space(8.0);
                            let other = ui.button(format!("Review with {} instead", instead.short_label()));
                            self.hot.insert("review-instead", other.rect);
                            if other.clicked() {
                                self.ask_reviewer(instead, reviewer.own, view);
                            }
                        }
                    });
            }
            Reviewed::Running | Reviewed::Found(_) => {}
        }
    }

    fn picked_reviewer(&self, reviewer: &Reviewer) -> Provider {
        let st = self.core.lock();
        let author = self.git_thread.as_deref().and_then(|id| st.thread(id));
        auto_reviewer(&st, reviewer.own, |p| author.is_none_or(|t| t.independent(p, &st.settings.copilot.model))).unwrap_or(reviewer.own)
    }

    fn opinion_from(&mut self, reviewer: &Reviewer, view: &crate::git::ChangeView) -> (Provider, bool, Option<String>) {
        let running = reviewer.last.as_ref().and_then(|(card, _)| match card.kind {
            Kind::Review { by, state: Reviewed::Running } if self.core.reviewing(&card.id) => Some(by),
            _ => None,
        });
        let by = running.unwrap_or_else(|| self.picked_reviewer(reviewer));
        let why = if running.is_some() {
            Some(format!("{} is reviewing the diff", by.short_label()))
        } else if let Some(why) = self.unready(by) {
            Some(why)
        } else if view.files.is_empty() && view.staged.is_empty() {
            Some("No changes to review".into())
        } else {
            None
        };
        (by, running.is_some(), why)
    }

    fn second_opinion(&mut self, ui: &mut Ui, reviewer: &Reviewer, view: &crate::git::ChangeView) {
        let (by, running, why) = self.opinion_from(reviewer, view);
        let enabled = why.is_none() && self.git_project.is_some();
        let ink = if enabled { p().muted } else { p().faint };
        let label = if running { "Reviewing…" } else { "Second opinion" };
        let button = egui::Button::new((ico(icon::EYE).size(14.0).color(ink), RichText::new(label).color(ink)))
            .frame_when_inactive(false)
            .corner_radius(8)
            .min_size(egui::vec2(0.0, 28.0));
        let review = ui.add_enabled(enabled, button).on_hover_text(opinion_tip(by)).on_disabled_hover_text(why.unwrap_or_default());
        self.hot.insert("review", review.rect);
        if review.clicked() {
            self.ask_reviewer(by, reviewer.own, view);
        }
    }

    fn ask_reviewer(&mut self, by: Provider, own: Provider, view: &crate::git::ChangeView) {
        let thread = match (self.review_thread(), self.git_project_id()) {
            (Some(thread), _) => thread,
            (None, Some(project)) => {
                let id = self.core.new_thread(&project, own, "default", None);
                self.core.edit(&id, |t| t.title = "Review the changes".into());
                self.project_review = Some((project, id.clone()));
                id
            }
            (None, None) => return,
        };
        let files = view.staged.iter().chain(&view.files).cloned().collect();
        self.core.second_review(&thread, by, view.root.clone(), files, true);
    }

    fn changes_footer(&mut self, ui: &mut Ui, view: &crate::git::ChangeView, tools: bool) {
        let available = ui.available_rect_before_wrap();
        let margin = Margin::symmetric(16, 12);
        #[allow(deprecated)]
        let footer = egui::Panel::bottom("changes-footer").show_separator_line(false).frame(Frame::new().inner_margin(margin)).show_inside(
            ui,
            |ui| {
                ui.set_max_height((available.height() - margin.sum().y - ui.spacing().interact_size.y).max(0.0));
                let r = ui.max_rect();
                ui.painter().hline(available.x_range(), r.top() - f32::from(margin.top), Stroke::new(1.0, p().line));
                let store = notes_id(&self.git_project, &self.git_thread);
                if self.pr_forms.contains_key(&store) {
                    self.pr_form(ui, store);
                    self.git_result(ui, store);
                    return;
                }
                let reviewer = self.reviewer();
                self.review_outcome(ui, &reviewer, view);
                let notes = ui.data(|d| d.get_temp::<Vec<DiffNote>>(store)).unwrap_or_default();
                if !notes.is_empty() {
                    let label = format!("Send {} comment{}", notes.len(), if notes.len() == 1 { "" } else { "s" });
                    let send = ui.add(primary_button(&label).min_size(egui::vec2(ui.available_width(), 28.0)));
                    self.hot.insert("send-comments", send.rect);
                    if send.clicked() {
                        // Sending may open a new thread, after which the project view's holder is out of reach.
                        let held = self.review_thread().zip(reviewer.last.as_ref().map(|(card, _)| card.id.clone()));
                        let list: Vec<String> =
                            notes.iter().map(|c| format!("- {}:{} `{}`: {}", c.path, c.line, c.text, c.note)).collect();
                        let text = format!(
                            "Review comments on the current diff:\n\n{}\n\nAddress each one, then summarize what you changed.",
                            list.join("\n")
                        );
                        if self.send_to_focused_or_new(&text, reviewer.own, true) {
                            ui.data_mut(|d| d.remove::<Vec<DiffNote>>(store));
                            if let Some((thread, card)) = &held {
                                self.core.drop_findings(thread, card, None);
                            }
                        }
                    }
                }
                self.ship_footer(ui, view, !notes.is_empty());
                if !tools {
                    self.second_opinion(ui, &reviewer, view);
                }
                self.bring_controls(ui, store);
                self.git_result(ui, store);
            },
        );
        if (footer.response.rect.bottom() - available.bottom()).abs() > 0.5 {
            ui.ctx().request_discard("Changes footer height changed");
        }
    }

    /// Sends to the focused thread when `reuse`, otherwise (or with no focus) starts a new one on `provider`.
    fn send_to_focused_or_new(&mut self, text: &str, provider: Provider, reuse: bool) -> bool {
        if reuse && let Some(id) = self.thread.clone() {
            if !self.provider_enabled() {
                return false;
            }
            if self.transcript_unloaded(&id) {
                self.toast_as(Tone::Warn, "Wait for the transcript to finish loading");
                return false;
            }
            let place = self.git_project.as_deref().filter(|_| self.picks_repo());
            self.core.send(&id, &place.map_or_else(|| text.to_owned(), |path| format!("These changes are in {path:?}.\n\n{text}")));
            return true;
        }
        let Some(project) = self.project.clone() else { return false };
        let composer = reuse && self.thread.is_none();
        let provider = if composer { self.provider } else { provider };
        if !self.core.lock().settings.prefs(provider).enabled {
            self.toast_as(Tone::Warn, "Enable the review provider in Settings first.");
            return false;
        }
        let (model, effort) = {
            let st = self.core.lock();
            if composer {
                (self.model.clone(), Some(self.effort.clone()).filter(|effort| !effort.is_empty()))
            } else if let Some(t) = self.thread.as_ref().and_then(|id| st.thread(id)).filter(|t| t.provider == provider) {
                (t.model.clone(), t.effort.clone())
            } else if st.settings.model == AUTO {
                ("default".into(), None)
            } else {
                (st.settings.model.clone(), Some(st.settings.effort.clone()))
            }
        };
        let id = self.core.new_thread(&project, provider, &model, None);
        if composer {
            self.core.use_last_options(&id);
        }
        self.core.edit(&id, |t| t.effort = effort);
        // An explicit cwd makes the thread own the worktree and delete it with the thread.
        let project_path = self.project_path();
        let prompt = match self.git_project.as_deref().filter(|path| Some(*path) != project_path.as_deref()) {
            Some(path) => format!("The Changes panel shows the worktree at {path:?}. Use this directory for every file read and run git with `-C` set to that exact path.\n\n{text}"),
            None => text.to_owned(),
        };
        self.core.send(&id, &prompt);
        self.thread = Some(id);
        true
    }

    pub(super) fn cancel_diff_draft(&mut self, ctx: &egui::Context) -> bool {
        if self.show_changes && !self.show_settings && ctx.input(|i| i.events.iter().any(first_escape))
            && (self.review.confirm.take().is_some()
                || ctx.data_mut(|d| d.remove_temp::<DiffDraft>(notes_id(&self.git_project, &self.git_thread).with("draft"))).is_some())
        {
            return ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::Escape));
        }
        false
    }

    pub(super) fn toggle_terminal(&mut self) {
        if self.remote_open() {
            return;
        }
        let was_hidden = self.page_open() && !self.show_settings;
        self.show_agents = false;
        (self.compare, self.captain_form, self.review_page) = (None, None, None);
        if was_hidden || !self.show_terminal {
            self.open_terminal_drawer();
        } else {
            self.hide_terminal_drawer();
        }
    }

    pub(super) fn terminal_drawer(&mut self, ui: &mut Ui) {
        let path = self.terminal_path();
        if path.is_none() && self.terminal_cmd.take().is_some() {
            self.recheck_on_terminal_exit = false;
            self.toast_as(Tone::Warn, "Select an available project before signing in or out.");
        }
        let frame = Frame::new().fill(p().ground).stroke(Stroke::new(1.0, p().line)).inner_margin(Margin::symmetric(16, 8));
        ResizePanel::Terminal.show(ui, self.show_terminal, self.core.clone(), frame, |ui| {
            self.show_shells(ui, path.as_deref(), true);
        });
    }
}

fn opinion_tip(by: Provider) -> String {
    format!("Review with {}. A second agent reads the diff. It cannot change files.", by.short_label())
}

fn checkpoints(items: &[Item]) -> Vec<&Item> {
    items.iter().rev().filter(|item| {
        item.kind == Kind::User && item.snapshot.is_some() && item.detail != crate::core::STEER_DETAIL && item.detail != crate::core::AUTO_DETAIL
    }).collect()
}

fn folded(ui: &Ui, store: egui::Id, dir: &str) -> bool {
    ui.data(|d| d.get_temp(store.with(("folder", dir)))).unwrap_or(false)
}

pub(super) fn notes_id(project: &Option<String>, thread: &Option<String>) -> egui::Id {
    egui::Id::new(("diff-notes", project, thread))
}

/// Text and background colours of a unified-diff line.
pub(super) fn diff_colors(line: &str) -> (Color32, Color32) {
    match line.as_bytes().first() {
        Some(b'+') => (p().text, p().added().gamma_multiply(0.16)),
        Some(b'-') => (p().text, p().removed().gamma_multiply(0.16)),
        Some(b'@') => (p().faint, Color32::TRANSPARENT),
        _ => (p().muted, Color32::TRANSPARENT),
    }
}

fn open_lines(store: egui::Id) -> egui::Id {
    store.with("open-lines")
}

fn folder(path: &str) -> &str {
    path.rfind('/').map_or("", |i| &path[..i])
}

fn status_color(status: char) -> Color32 {
    match status {
        'A' => p().good,
        'D' => p().bad,
        _ => p().muted,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn editor_drafts_survive_exit_and_restore_without_overwriting_conflicts() {
        let dir = crate::core::tests::TestDir::new();
        let conflicted = dir.file("conflict.rs", b"outside edit");
        let matched = dir.file("matched.rs", b"outside edit");
        let root = dir.0.to_str().unwrap();
        let open_app = || {
            let store = crate::store::Store::open(dir.0.join("data"));
            let lock = (0..500)
                .find_map(|_| {
                    store.lock().ok().or_else(|| {
                        std::thread::sleep(std::time::Duration::from_millis(10));
                        None
                    })
                })
                .expect("the previous app kept the data folder locked");
            let mut app = App::new(Core::new(store, || {}), lock, Default::default());
            app.project = Some(app.core.open_project(root));
            app
        };
        let mut app = open_app();
        app.editor.root = Some(root.into());
        app.editor.open_path = Some("conflict.rs".into());
        app.editor.saved = "old version".into();
        app.editor.buffer = "current draft".into();
        for (path, buffer) in [("missing.rs", "failed draft"), ("matched.rs", "already saved")] {
            app.editor.drafts.insert((root.into(), path.into()), Draft {
                saved: "old version".into(),
                buffer: buffer.into(),
                sig: None,
                conflict: path == "matched.rs",
            });
        }
        eframe::App::on_exit(&mut app);
        drop(app);

        std::fs::write(matched, "already saved").unwrap();
        let mut app = open_app();
        assert_eq!(app.toasts.len(), 1);
        assert!(!app.editor.drafts.contains_key(&(root.into(), "matched.rs".into())));
        assert_eq!(app.core.store.load_editor_drafts().unwrap().len(), 2);
        let missing = app.editor.drafts.get(&(root.into(), "missing.rs".into())).unwrap();
        assert_eq!(missing.buffer, "failed draft");
        assert!(missing.conflict);
        let ctx = egui::Context::default();
        app.open_in_editor(&ctx, "conflict.rs".into());
        assert_eq!(app.editor.buffer, "current draft");
        assert!(app.editor.conflict && app.editor.save_at.is_none());
        assert_eq!(std::fs::read_to_string(&conflicted).unwrap(), "outside edit");
        dir.file("missing.rs", b"failed draft");
        assert!(app.editor.flush_current(&ctx, true));
        eframe::App::on_exit(&mut app);
        assert_eq!(std::fs::read_to_string(conflicted).unwrap(), "current draft");
        let recovery = dir.0.join("data/editor-drafts.json");
        assert!(!recovery.exists());
        drop(app);

        std::fs::write(&recovery, b"broken recovery").unwrap();
        let mut app = open_app();
        assert_eq!(app.toasts.len(), 1);
        eframe::App::on_exit(&mut app);
        let kept = std::fs::read_dir(recovery.parent().unwrap()).unwrap().map(|entry| entry.unwrap())
            .find(|entry| entry.file_name().to_string_lossy().starts_with("editor-drafts.damaged-")).unwrap();
        assert_eq!(std::fs::read(kept.path()).unwrap(), b"broken recovery");
    }

    #[test]
    fn code_editor_auto_saves_and_flushes_on_exit() {
        let dir = crate::core::tests::TestDir::new();
        std::fs::create_dir_all(&dir.0).unwrap();
        let file = dir.0.join("auto.rs");
        std::fs::write(&file, "let x = 1;\n").unwrap();
        let root = dir.0.to_string_lossy().into_owned();
        let store = crate::store::Store::open(dir.0.clone());
        let lock = store.lock().unwrap();
        let mut app = App::new(Core::new(store, || {}), lock, Default::default());
        let ctx = egui::Context::default();
        let (signal, done) = std::sync::mpsc::channel();
        ctx.set_request_repaint_callback(move |_| {
            let _ = signal.send(());
        });
        app.editor.root = Some(root.clone());
        app.editor.open_path = Some("auto.rs".into());
        app.editor.saved = "let x = 1;\n".into();
        app.editor.buffer = "let x = 2;\n".into();
        app.editor.save_at = Some(Instant::now() - Duration::from_millis(1));
        app.tick_editor(&ctx);
        done.recv_timeout(Duration::from_secs(2)).unwrap();
        app.tick_editor(&ctx);
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "let x = 2;\n");
        assert!(!app.editor.is_dirty());
        assert!(app.editor.saved_at.is_some());

        app.editor.buffer = "let x = 3;\n".into();
        app.editor.flush_sync();
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "let x = 3;\n");
        assert!(!app.editor.is_dirty());
    }

    #[test]
    fn code_editor_detects_conflict_queues_switches_and_caches_line_count() {
        let dir = crate::core::tests::TestDir::new();
        std::fs::create_dir_all(&dir.0).unwrap();
        let a = dir.0.join("a.rs");
        let b = dir.0.join("b.rs");
        std::fs::write(&a, "let a = 1;\n").unwrap();
        std::fs::write(&b, "let b = 1;\n").unwrap();
        let root = dir.0.to_str().unwrap();

        // External modification returns Conflict without clobbering disk.
        std::fs::write(&a, "agent edit\n").unwrap();
        let res = write_editable_file(root, "a.rs", Some("let a = 1;\n"), "user edit\n");
        assert!(matches!(res, Err(SaveErr::Conflict)));
        assert_eq!(std::fs::read_to_string(&a).unwrap(), "agent edit\n");
        // Forced overwrite succeeds and returns a fresh signature.
        let sig = write_editable_file(root, "a.rs", None, "user edit\n").unwrap();
        assert!(sig.is_some());
        assert_eq!(std::fs::read_to_string(&a).unwrap(), "user edit\n");

        // Rapid file switches flush sequentially through pending_writes.
        let store = crate::store::Store::open(dir.0.clone());
        let lock = store.lock().unwrap();
        let mut app = App::new(Core::new(store, || {}), lock, Default::default());
        app.editor.enqueue_write(root.into(), "a.rs".into(), "user edit\n".into(), "a2\n".into(), false);
        app.editor.enqueue_write(root.into(), "b.rs".into(), "let b = 1;\n".into(), "b2\n".into(), false);
        app.editor.enqueue_write(root.into(), "a.rs".into(), "wrong-later\n".into(), "a3\n".into(), false);
        app.editor.flush_sync();
        assert_eq!(std::fs::read_to_string(&a).unwrap(), "a3\n");
        assert_eq!(std::fs::read_to_string(&b).unwrap(), "b2\n");
        assert!(!app.editor.has_attention());

        // The cached line count updates only when marked dirty.
        app.editor.buffer = "one\ntwo\nthree\n".into();
        app.editor.lines_dirty = true;
        app.editor.count_lines();
        assert_eq!(app.editor.line_count, 4);
        app.editor.buffer = "single".into();
        app.editor.count_lines();
        assert_eq!(app.editor.line_count, 4);
        app.editor.lines_dirty = true;
        app.editor.count_lines();
        assert_eq!(app.editor.line_count, 1);
    }

    #[test]
    fn a_selection_is_quoted_with_its_place_and_file_types_have_their_own_colors() {
        assert_eq!(quote("src/a.rs", 3, 3, "let x = 1;\n"), "`src/a.rs` line 3:\n```\nlet x = 1;\n```\n");
        assert_eq!(quote("a.md", 1, 2, "```\ncode"), "`a.md` lines 1-2:\n````\n```\ncode\n````\n");
        assert!(quote("a.md", 1, 1, "````").starts_with("`a.md` line 1:\n`````\n"));
        assert_eq!(file_mark("Main.RS"), (icon::FILE_RS, p().orange));
        assert_eq!(file_mark("CLAUDE.md"), (icon::ASTERISK, p().orange));
        assert_eq!(file_mark("LICENSE"), (icon::FILE_TEXT, p().muted));
    }

    #[test]
    fn code_editor_saves_atomically_and_rejects_escape_and_binary() {
        let dir = crate::core::tests::TestDir::new();
        std::fs::create_dir_all(&dir.0).unwrap();
        let root = dir.0.to_str().unwrap();
        std::fs::write(dir.0.join("hello.rs"), "fn main() {}\n").unwrap();
        std::fs::write(dir.0.join("blob.bin"), b"\x00\x01\x02").unwrap();
        assert_eq!(read_editable_file(root, "hello.rs").unwrap().text, "fn main() {}\n");
        write_editable_file(root, "hello.rs", Some("fn main() {}\n"), "fn main() { println!(\"hi\"); }\n").unwrap();
        assert_eq!(read_editable_file(root, "hello.rs").unwrap().text, "fn main() { println!(\"hi\"); }\n");
        assert!(read_editable_file(root, "blob.bin").err().unwrap().contains("Binary"));
        assert!(read_editable_file(root, "../outside").is_err());
        assert!(write_editable_file(root, "../outside", None, "nope").is_err());
    }

    #[test]
    fn a_found_word_is_the_one_nearest_its_line() {
        let text = "é word\nx\na Word word\n\nword";
        assert_eq!(word_near(text, 3, "word"), 11..15);
        assert_eq!(word_near(text, 1, "word"), 2..6);
        assert_eq!(word_near(text, 99, "word"), text.chars().count() - 4..text.chars().count());
        assert_eq!(word_near(text, 2, "gone"), 7..7);
        assert_eq!(word_near("", 9, "gone"), 0..0);
    }

    #[test]
    fn words_in_files_open_at_their_line_and_escape_brings_the_tree_back() {
        let dir = crate::core::tests::TestDir::new();
        let root = dir.0.join("repo");
        std::fs::create_dir_all(root.join("src")).unwrap();
        std::fs::write(root.join("needle.md"), "nothing\n").unwrap();
        std::fs::write(root.join("src/deep.rs"), format!("{}let a = Needle;\n", "fill\n".repeat(200))).unwrap();
        std::fs::write(root.join("big.txt"), format!("needle\n{}", "x\n".repeat(600_000))).unwrap();
        let store = Store::open(dir.0.join("data"));
        let lock = store.lock().unwrap();
        let mut app = App::new(Core::new(store, || {}), lock, Default::default());
        let project = app.core.open_project(&root.to_string_lossy());
        app.select_project(project);
        let ctx = egui::Context::default();
        crate::theme::install(&ctx);
        ctx.all_styles_mut(|s| s.animation_time = 0.0);
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(420.0, 700.0));
        let frame = |app: &mut App, events: Vec<egui::Event>| {
            app.hot.remove("files-hit");
            let _ = ctx.run_ui(egui::RawInput { screen_rect: Some(screen), events, ..Default::default() }, |ui| app.code_content(ui));
        };
        let key = |key, pressed| egui::Event::Key { key, physical_key: None, pressed, repeat: false, modifiers: egui::Modifiers::NONE };
        let until = |app: &mut App, done: &dyn Fn(&App) -> bool| {
            let end = Instant::now() + Duration::from_secs(20);
            while !done(app) {
                assert!(Instant::now() < end, "the files view never got there");
                std::thread::sleep(Duration::from_millis(5));
                frame(app, vec![]);
            }
        };

        app.editor.find_in_files(&ctx);
        frame(&mut app, vec![]);
        until(&mut app, &|app| app.editor.files_loaded);
        frame(&mut app, vec![egui::Event::Text("ne".into())]);
        assert!(app.editor.search.is_none(), "two letters only look at names");
        frame(&mut app, vec![egui::Event::Text("e".into())]);
        let old = app.editor.search.as_ref().unwrap().stop.clone();
        frame(&mut app, vec![egui::Event::Text("dle".into())]);
        assert!(old.load(Ordering::Relaxed), "typing on ends the old search");
        until(&mut app, &|app| app.editor.search.as_ref().is_some_and(|search| search.found.is_some()));
        let found = app.editor.search.as_ref().unwrap().found.clone().unwrap();
        let places: Vec<_> = found.0.iter().map(|hit| (hit.path.as_str(), hit.line, hit.large)).collect();
        assert_eq!((places, found.1), (vec![("big.txt", 1, true), ("src/deep.rs", 201, false)], false));

        frame(&mut app, vec![]);
        assert!(app.hot.contains_key("files-hit"));
        for _ in 0..5 {
            frame(&mut app, vec![key(Key::ArrowDown, true), key(Key::ArrowDown, false)]);
        }
        frame(&mut app, vec![key(Key::Enter, true)]);
        assert_eq!(app.editor.open_path.as_deref(), Some("src/deep.rs"));
        until(&mut app, &|app| app.editor.load_job.is_none() && !app.editor.buffer.is_empty());
        frame(&mut app, vec![]);
        assert!(app.editor.jump.is_some(), "a held Return never types over the selected word");
        frame(&mut app, vec![key(Key::Enter, false)]);
        frame(&mut app, vec![]);
        assert!(app.editor.jump.is_none());
        assert_eq!(app.editor.cursor_pos, (201, 15));
        assert!(!app.editor.is_dirty());

        app.editor.find_in_files(&ctx);
        assert!(app.editor.open_path.is_none() && app.editor.filter.is_empty());
        frame(&mut app, vec![]);
        frame(&mut app, vec![egui::Event::Text("needle".into())]);
        assert_eq!(app.editor.filter, "needle");
        app.escape_text_edit = Some(egui::Id::new("code-files-filter"));
        frame(&mut app, vec![]);
        assert!(app.editor.filter.is_empty() && app.editor.search.is_none());
    }

    #[test]
    fn kept_tree_rows_follow_files_folds_filter_and_drafts() {
        let mut editor = CodeEditor { files: vec!["b.rs".into(), "src/z.rs".into(), "src/a/x.rs".into()], ..Default::default() };
        let paths = |editor: &mut CodeEditor| editor.tree_rows().iter().map(|row| row.2.clone()).collect::<Vec<_>>();
        assert_eq!(paths(&mut editor), ["src", "src/a", "src/a/x.rs", "src/z.rs", "b.rs"]);
        assert!(Arc::ptr_eq(&editor.tree_rows(), &editor.tree_rows()));
        editor.collapsed_dirs.insert("src".into());
        assert_eq!(paths(&mut editor), ["src", "b.rs"]);
        editor.filter = "Z.RS".into();
        assert_eq!(paths(&mut editor), ["src/z.rs"]);
        editor.filter.clear();
        editor.collapsed_dirs.clear();
        let root = "root".to_string();
        editor.root = Some(root.clone());
        editor.drafts.insert((root, "new.rs".into()), Draft { saved: String::new(), buffer: "x".into(), sig: None, conflict: false });
        assert!(paths(&mut editor).contains(&"new.rs".to_string()));
        editor.drafts.clear();
        assert!(!paths(&mut editor).contains(&"new.rs".to_string()));
        let ctx = egui::Context::default();
        editor.files_job = Some(("root".into(), spawn_job(&ctx, || vec!["only.rs".into()])));
        let until = Instant::now() + Duration::from_secs(5);
        while editor.files_job.is_some() {
            editor.poll(&ctx);
            assert!(Instant::now() < until);
            std::thread::yield_now();
        }
        assert_eq!(paths(&mut editor), ["only.rs"]);
        editor.reset_root(&ctx, None);
        assert!(paths(&mut editor).is_empty());
    }

    #[test]
    fn git_reads_slow_down_unless_an_agent_works_in_the_shown_folder() {
        let dir = crate::core::tests::TestDir::new();
        let store = crate::store::Store::open(dir.0.clone());
        let lock = store.lock().unwrap();
        let mut app = App::new(Core::new(store, || {}), lock, Default::default());
        let project = app.core.open_project(&dir.0.to_string_lossy());
        let id = app.core.new_thread(&project, Provider::Codex, "default", None);
        let elsewhere = app.core.new_thread(&project, Provider::Codex, "default", Some(&id));
        app.core.edit(&elsewhere, |t| (t.status, t.cwd) = (Status::Running, Some("/elsewhere".into())));
        app.project = Some(project);
        let ctx = egui::Context::default();
        let fast = Duration::from_secs(2);
        let idle = Instant::now().checked_sub(IDLE_AFTER * 2).unwrap();
        app.active_at = idle;
        app.changes_at = Some(Instant::now());
        app.note_activity(&ctx);
        assert!(!app.agents_busy, "a worker in another folder changes nothing here");
        assert_eq!(app.git_every(fast), IDLE_GIT_EVERY);
        assert!(app.changes_at.is_some());
        app.core.edit(&id, |t| t.status = Status::Running);
        app.note_activity(&ctx);
        assert_eq!(app.git_every(fast), fast);
        assert!(app.changes_at.is_none(), "a turn that starts is read at once");
        app.changes_at = Some(Instant::now());
        app.note_activity(&ctx);
        assert!(app.changes_at.is_some());
        app.core.edit(&id, |t| t.status = Status::Idle);
        app.note_activity(&ctx);
        assert!(app.changes_at.is_none(), "a turn that ends is read at once");
        app.active_at = idle;
        app.changes_at = Some(Instant::now());
        let _ = ctx.run_ui(egui::RawInput { events: vec![egui::Event::WindowFocused(true)], ..Default::default() }, |_| app.note_activity(&ctx));
        assert!(app.changes_at.is_none(), "coming back is read at once");
        assert_eq!(app.git_every(fast), fast);

        let dir = crate::core::tests::TestDir::new();
        let (core, main, [api, _]) = crate::core::tests::shop(&dir);
        let whole = core.new_thread(&main, Provider::Codex, "default", None);
        let own = crate::core::tests::TestDir::new();
        let store = crate::store::Store::open(own.0.clone());
        let mut app = App::new(core, store.lock().unwrap(), Default::default());
        app.project = Some(api);
        app.note_activity(&ctx);
        assert!(!app.agents_busy);
        app.core.edit(&whole, |t| t.status = Status::Running);
        app.note_activity(&ctx);
        assert!(app.agents_busy, "a thread in the main project can edit the shown repo");
    }

    #[test]
    fn find_shows_its_matches_again_when_it_is_opened_again() {
        let mut editor = CodeEditor { buffer: "one two one".into(), find_query: "one".into(), ..Default::default() };
        let mut matches = |open| {
            editor.find_open = open;
            editor.ensure_matches();
            editor.cached_matches.len()
        };
        assert_eq!([true, false, true].map(&mut matches), [2, 0, 2]);
    }

    #[test]
    fn commit_drafts_follow_the_selected_thread() {
        let dir = crate::core::tests::TestDir::new();
        let store = crate::store::Store::open(dir.0.clone());
        let lock = store.lock().unwrap();
        let mut app = App::new(Core::new(store, || {}), lock, Default::default());
        let project = app.core.open_project(&dir.0.to_string_lossy());
        let a = app.core.new_thread(&project, Provider::Codex, "default", None);
        let b = app.core.new_thread(&project, Provider::Codex, "default", None);
        let ctx = egui::Context::default();
        app.open_thread(project.clone(), a.clone());
        app.update_git(&ctx);
        app.commit_msg = "Only for A".into();
        app.open_thread(project.clone(), b);
        app.update_git(&ctx);
        assert!(app.commit_msg.is_empty());
        app.open_thread(project, a);
        app.update_git(&ctx);
        assert_eq!(app.commit_msg, "Only for A");
    }

    #[test]
    fn failed_commit_restores_only_its_own_draft_and_preserves_new_typing() {
        let dir = crate::core::tests::TestDir::new();
        let store = crate::store::Store::open(dir.0.clone());
        let lock = store.lock().unwrap();
        let mut app = App::new(Core::new(store, || {}), lock, Default::default());
        let project = app.core.open_project(&dir.0.to_string_lossy());
        let a = app.core.new_thread(&project, Provider::Codex, "default", None);
        let b = app.core.new_thread(&project, Provider::Codex, "default", None);
        let ctx = egui::Context::default();
        let gone = crate::git::ChangeView { committable: vec!["gone.rs".into()], ..Default::default() };
        for next in ["", "New message"] {
            app.open_thread(project.clone(), a.clone());
            app.update_git(&ctx);
            app.commit_msg = "Keep me".into();
            app.ship(&ctx, &gone, super::super::ship::Way::Commit);
            assert!(app.commit_msg.is_empty());
            app.commit_msg = next.into();
            app.open_thread(project.clone(), b.clone());
            let until = Instant::now() + Duration::from_secs(3);
            while app.git_job.is_some() && Instant::now() < until {
                app.update_git(&ctx);
                std::thread::yield_now();
            }
            assert!(app.git_job.is_none());
            assert!(app.commit_msg.is_empty());
            app.open_thread(project.clone(), a.clone());
            app.update_git(&ctx);
            assert_eq!(app.commit_msg, if next.is_empty() { "Keep me" } else { next });
            if !next.is_empty() {
                assert!(app.git_note.as_ref().unwrap().1.as_ref().unwrap_err().contains("Keep me"));
            }
        }
    }

    #[test]
    fn disabled_provider_does_not_consume_review_comments() {
        let dir = crate::core::tests::TestDir::new();
        let store = crate::store::Store::open(dir.0.clone());
        let lock = store.lock().unwrap();
        let mut app = App::new(Core::new(store, || {}), lock, Default::default());
        let project = app.core.open_project(&dir.0.to_string_lossy());
        let id = app.core.new_thread(&project, Provider::Codex, "default", None);
        app.open_thread(project, id);
        app.core.update(|st| st.settings.codex.enabled = false);
        assert!(!app.send_to_focused_or_new("comment", Provider::Claude, true));
        assert!(!app.send_to_focused_or_new("review", Provider::Codex, false));
        assert_eq!(app.core.lock().threads.len(), 1);
    }

    #[test]
    fn opening_an_agent_reveals_its_saved_checkpoints() {
        let dir = crate::core::tests::TestDir::new();
        let store = crate::store::Store::open(dir.0.clone());
        let lock = store.lock().unwrap();
        let mut app = App::new(Core::new(store, || {}), lock, Default::default());
        let project = app.core.open_project(&dir.0.to_string_lossy());
        let id = app.core.new_thread(&project, Provider::Codex, "default", None);
        app.core.edit(&id, |t| {
            t.status = Status::Running;
            let mut prompt = Item::new(Kind::User, "inspect the workspace");
            prompt.snapshot = Some("tree@123".into());
            t.items.push(prompt);
        });
        app.toggle_agents();
        let ctx = egui::Context::default();
        crate::theme::install(&ctx);
        let frame = |app: &mut App, events| {
            app.hot.clear();
            let _ = ctx.run_ui(egui::RawInput { events, ..Default::default() }, |ui| {
                if app.show_agents {
                    app.agents_page(ui);
                } else {
                    let thread = app.core.lock().thread(app.thread.as_ref().unwrap()).unwrap().clone();
                    app.review_tools(ui, &thread, ui.id(), &Default::default());
                }
            });
        };
        for target in ["agent-first", "checkpoints", "checkpoint-first"] {
            frame(&mut app, vec![]);
            let pos = app.hot[target].center();
            for pressed in [true, false] {
                let button = egui::Event::PointerButton { pos, pressed, button: egui::PointerButton::Primary, modifiers: egui::Modifiers::NONE };
                frame(&mut app, vec![egui::Event::PointerMoved(pos), button]);
            }
        }
        assert_eq!(app.thread, Some(id));
        assert!(!app.show_agents && app.draft.is_empty());
    }

    #[test]
    fn a_reviewers_comments_stay_one_row_each_in_the_diff_and_can_be_dropped() {
        let dir = crate::core::tests::TestDir::new();
        let repo = dir.0.join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        let cwd = repo.to_str().unwrap();
        assert!(std::process::Command::new("git").current_dir(&repo).args(["init", "-q", "--template="]).status().unwrap().success());
        std::fs::write(repo.join("a.txt"), "one\n").unwrap();
        let before = crate::git::snapshot(cwd, Duration::from_secs(10)).unwrap();
        std::fs::write(repo.join("a.txt"), "two\n").unwrap();
        let after = crate::git::snapshot(cwd, Duration::from_secs(10)).unwrap();

        let store = crate::store::Store::open(dir.0.join("data"));
        let lock = store.lock().unwrap();
        let mut app = App::new(Core::new(store, || {}), lock, Default::default());
        let project = app.core.open_project(cwd);
        let id = app.core.new_thread(&project, Provider::Claude, "default", None);
        let found = ["First problem.", "Second problem."]
            .map(|note| crate::core::Finding { path: "a.txt".into(), line: 1, new_side: true, text: "two".into(), note: note.into(), ..Default::default() });
        let mut card = Item::new(Kind::Review { by: Provider::Codex, state: Reviewed::Found(2) }, "Review the changes");
        card.detail = serde_json::to_string(&found).unwrap();
        app.core.edit(&id, |t| {
            t.change_trees.insert("a.txt".into(), (before, after));
            t.touched_paths.push("a.txt".into());
            t.items.push(card);
        });
        app.open_thread(project, id.clone());
        app.show_changes = true;
        app.editor.tab = RightTab::Changes;
        app.editor.expanded = true;
        let ctx = egui::Context::default();
        crate::theme::install(&ctx);
        ctx.enable_accesskit();
        ctx.all_styles_mut(|s| s.animation_time = 0.0);
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1000.0, 700.0));
        let frame = |app: &mut App, events| {
            app.hot.clear();
            let out = ctx.run_ui(egui::RawInput { screen_rect: Some(screen), events, ..Default::default() }, |ui| {
                app.update_git(&ctx);
                app.changes_content(ui);
            });
            let nodes = out.platform_output.accesskit_update.map(|u| u.nodes).unwrap_or_default();
            nodes.iter().filter(|(_, n)| n.label() == Some("Drop this comment")).filter_map(|(_, n)| n.bounds()).collect::<Vec<_>>()
        };
        let until = Instant::now() + Duration::from_secs(10);
        while frame(&mut app, vec![]).len() < 2 {
            assert!(Instant::now() < until, "the comments never showed");
            std::thread::sleep(Duration::from_millis(5));
        }
        frame(&mut app, vec![]);
        let drops = frame(&mut app, vec![]);
        assert!(drops[1].y0 - drops[0].y0 < 60.0, "{drops:?}");

        let pos = egui::pos2((drops[0].x0 + drops[0].x1) as f32 / 2.0, (drops[0].y0 + drops[0].y1) as f32 / 2.0);
        for pressed in [true, false] {
            let button = egui::Event::PointerButton { pos, pressed, button: egui::PointerButton::Primary, modifiers: egui::Modifiers::NONE };
            frame(&mut app, vec![egui::Event::PointerMoved(pos), button]);
        }
        assert_eq!(frame(&mut app, vec![]).len(), 1);
        let kept: Vec<String> = app.core.lock().thread(&id).unwrap().items.iter().flat_map(|i| i.findings()).map(|f| f.note).collect();
        assert_eq!(kept, ["Second problem."]);
    }

    #[cfg(unix)]
    #[test]
    fn a_review_asked_for_in_the_project_view_stays_on_that_diff() {
        use std::os::unix::fs::PermissionsExt;
        let dir = crate::core::tests::TestDir::new();
        let repo = dir.0.join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        assert!(std::process::Command::new("git").current_dir(&repo).args(["init", "-q", "--template="]).status().unwrap().success());
        std::fs::write(repo.join("a.txt"), "two\n").unwrap();
        let reviewer = dir.0.join("codex");
        std::fs::write(&reviewer, r##"#!/bin/sh
cat <<'END'
{"type":"item.completed","item":{"type":"agent_message","text":"[{\"file\":\"a.txt\",\"line\":1,\"comment\":\"First problem.\"}]"}}
END
"##).unwrap();
        std::fs::set_permissions(&reviewer, std::fs::Permissions::from_mode(0o700)).unwrap();

        let store = crate::store::Store::open(dir.0.join("data"));
        let lock = store.lock().unwrap();
        let mut app = App::new(Core::new(store, || {}), lock, Default::default());
        app.core.update(|st| st.settings.codex.path = reviewer.to_string_lossy().into_owned());
        let project = app.core.open_project(repo.to_str().unwrap());
        app.project = Some(project);
        app.thread = None;
        app.show_changes = true;
        app.editor.tab = RightTab::Changes;
        app.editor.expanded = true;
        let ctx = egui::Context::default();
        crate::theme::install(&ctx);
        ctx.enable_accesskit();
        ctx.all_styles_mut(|s| s.animation_time = 0.0);
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1000.0, 700.0));
        let frame = |app: &mut App, events| {
            app.hot.clear();
            let out = ctx.run_ui(egui::RawInput { screen_rect: Some(screen), events, ..Default::default() }, |ui| {
                app.update_git(&ctx);
                app.changes_content(ui);
            });
            let nodes = out.platform_output.accesskit_update.map(|u| u.nodes).unwrap_or_default();
            nodes.iter().filter(|(_, n)| n.label() == Some("Drop this comment")).count()
        };
        let click = |app: &mut App, pos| {
            for pressed in [true, false] {
                let button = egui::Event::PointerButton { pos, pressed, button: egui::PointerButton::Primary, modifiers: egui::Modifiers::NONE };
                frame(app, vec![egui::Event::PointerMoved(pos), button]);
            }
        };
        let until = Instant::now() + Duration::from_secs(20);
        while app.changes.as_ref().is_none_or(|view| view.as_ref().is_ok_and(|view| view.files.is_empty())) || !app.hot.contains_key("review") {
            assert!(Instant::now() < until, "the diff never showed");
            std::thread::sleep(Duration::from_millis(5));
            frame(&mut app, vec![]);
        }
        frame(&mut app, vec![]);
        let review = app.hot["review"].center();
        click(&mut app, review);
        while frame(&mut app, vec![]) < 1 {
            assert!(Instant::now() < until, "the comment never showed on the project's diff");
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!((app.thread.clone(), app.core.lock().threads.len()), (None, 1));

        app.core.store.flush();
        app.core.collect_garbage(Duration::ZERO);
        assert!(!app.core.lock().threads[0].loaded);
        frame(&mut app, vec![]);
        assert_eq!(frame(&mut app, vec![]), 1, "an unloaded transcript took the comment with it");
    }

    #[test]
    fn clicking_through_the_panel_stages_discards_and_undoes_in_a_thread() {
        let dir = crate::core::tests::TestDir::new();
        let repo = dir.0.join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        let run = |args: &[&str]| {
            let out = std::process::Command::new("git").current_dir(&repo).args(["-c", "user.name=t", "-c", "user.email=t@t"]).args(args).output().unwrap();
            assert!(out.status.success(), "{args:?}");
            String::from_utf8(out.stdout).unwrap()
        };
        let text = |first: &str, last: &str| {
            let mut lines: Vec<String> = (0..20).map(|n| format!("line {n}")).collect();
            (lines[1], lines[18]) = (first.into(), last.into());
            lines.join("\n") + "\n"
        };
        let file = repo.join("a.txt");
        let disk = || std::fs::read_to_string(&file).unwrap();
        run(&["init", "-q", "--template="]);
        for (key, value) in [("user.name", "t"), ("user.email", "t@t"), ("commit.gpgSign", "false"), ("core.hooksPath", "/dev/null")] {
            run(&["config", "--local", key, value]);
        }
        std::fs::write(&file, text("line 1", "line 18")).unwrap();
        run(&["add", "a.txt"]);
        run(&["-c", "commit.gpgSign=false", "commit", "-qm", "init"]);
        let cwd = repo.to_str().unwrap();
        let before = crate::git::snapshot(cwd, Duration::from_secs(10)).unwrap();
        std::fs::write(&file, text("first", "second")).unwrap();
        let after = crate::git::snapshot(cwd, Duration::from_secs(10)).unwrap();

        let store = crate::store::Store::open(dir.0.join("data"));
        let lock = store.lock().unwrap();
        let mut app = App::new(Core::new(store, || {}), lock, Default::default());
        let project = app.core.open_project(cwd);
        let id = app.core.new_thread(&project, Provider::Codex, "default", None);
        app.core.edit(&id, |t| {
            t.change_trees.insert("a.txt".into(), (before.clone(), after.clone()));
            t.touched_paths.push("a.txt".into());
        });
        app.open_thread(project, id.clone());
        app.show_changes = true;
        app.editor.tab = RightTab::Changes;
        let ctx = egui::Context::default();
        crate::theme::install(&ctx);
        ctx.all_styles_mut(|s| s.animation_time = 0.0);
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(400.0, 700.0));
        let frame = |app: &mut App, events| {
            app.hot.clear();
            let _ = ctx.run_ui(egui::RawInput { screen_rect: Some(screen), events, ..Default::default() }, |ui| {
                app.update_git(&ctx);
                app.changes_content(ui);
                app.draw_toasts(&ctx);
            });
        };
        let settle = |app: &mut App| {
            let until = Instant::now() + Duration::from_secs(10);
            loop {
                frame(app, vec![]);
                let idle = !app.review.busy() && !app.review.outdated && app.changes_job.is_none() && app.git_job.is_none();
                if idle && matches!(app.changes, Some(Ok(_))) {
                    break;
                }
                assert!(Instant::now() < until, "git never settled");
                std::thread::sleep(Duration::from_millis(5));
            }
            frame(app, vec![]);
            frame(app, vec![]);
        };
        let click = |app: &mut App, target: &str| {
            settle(app);
            let pos = app.hot.get(target).unwrap_or_else(|| panic!("no {target}")).center();
            for pressed in [true, false] {
                let button = egui::Event::PointerButton { pos, pressed, button: egui::PointerButton::Primary, modifiers: egui::Modifiers::NONE };
                frame(app, vec![egui::Event::PointerMoved(pos), button]);
            }
        };

        click(&mut app, "changed-file");
        click(&mut app, "stage-hunk");
        settle(&mut app);
        assert_eq!(run(&["show", ":a.txt"]), text("first", "line 18"));

        click(&mut app, "discard-hunk");
        assert_eq!(disk(), text("first", "second"), "Discard asks first");
        click(&mut app, "confirm-discard");
        settle(&mut app);
        assert_eq!(disk(), text("first", "line 18"));
        let kept = app.core.lock().thread(&id).unwrap().change_trees["a.txt"].1.clone();
        assert_ne!(kept, after, "the thread's saved diff follows the discard");

        click(&mut app, "undo-discard");
        settle(&mut app);
        assert_eq!(disk(), text("first", "second"));

        click(&mut app, "changed-file");
        click(&mut app, "discard-hunk");
        settle(&mut app);
        std::fs::write(&file, text("first", "agent")).unwrap();
        frame(&mut app, vec![]);
        let pos = app.hot["confirm-discard"].center();
        for pressed in [true, false] {
            let button = egui::Event::PointerButton { pos, pressed, button: egui::PointerButton::Primary, modifiers: egui::Modifiers::NONE };
            frame(&mut app, vec![egui::Event::PointerMoved(pos), button]);
        }
        settle(&mut app);
        assert_eq!(disk(), text("first", "agent"), "a stale hunk changes nothing");
        assert!(app.review.error.as_ref().is_some_and(|(_, e)| e.contains("Nothing was changed")));

        std::fs::write(&file, text("first", "second")).unwrap();
        app.changes_at = None;
        frame(&mut app, vec![]);
        click(&mut app, "discard-hunk");
        click(&mut app, "confirm-discard");
        settle(&mut app);
        let kept = app.core.lock().thread(&id).unwrap().change_trees["a.txt"].1.clone();
        std::fs::write(&file, disk().replace("line 9\n", "mine\n")).unwrap();
        click(&mut app, "undo-discard");
        settle(&mut app);
        assert_eq!(disk(), text("first", "line 18").replace("line 9\n", "mine\n"), "Undo refuses a file that changed");
        let saved = app.core.lock().thread(&id).unwrap().change_trees["a.txt"].1.clone();
        assert_eq!(saved, kept, "Undo must not record an edit made outside the thread as the thread's");

        app.toasts.clear();
        app.commit_msg = "staged only".into();
        settle(&mut app);
        assert_eq!(app.changes.as_ref().map(|v| v.as_ref().unwrap().staged.len()), Some(1));
        app.review.outdated = true;
        let pos = app.hot["commit"].center();
        for pressed in [true, false] {
            let button = egui::Event::PointerButton { pos, pressed, button: egui::PointerButton::Primary, modifiers: egui::Modifiers::NONE };
            app.hot.clear();
            let events = vec![egui::Event::PointerMoved(pos), button];
            let _ = ctx.run_ui(egui::RawInput { screen_rect: Some(screen), events, ..Default::default() }, |ui| app.changes_content(ui));
        }
        assert!(app.git_job.is_none(), "Commit waits for a fresh diff");
        app.review.outdated = false;
        click(&mut app, "commit");
        settle(&mut app);
        assert_eq!(run(&["log", "-1", "--format=%s"]), "staged only\n");
        assert_eq!(run(&["show", "HEAD:a.txt"]), text("first", "line 18"));
        assert_eq!(disk(), text("first", "line 18").replace("line 9\n", "mine\n"));

        app.changes_job = Some((cwd.into(), Default::default()));
        let scope_button = app.hot["changes-scope"];
        for pos in [scope_button.center(), scope_button.left_bottom() + egui::vec2(40.0, 54.0)] {
            for pressed in [true, false] {
                let button = egui::Event::PointerButton { pos, pressed, button: egui::PointerButton::Primary, modifiers: egui::Modifiers::NONE };
                frame(&mut app, vec![egui::Event::PointerMoved(pos), button]);
            }
            frame(&mut app, vec![]);
        }
        let scope = notes_id(&app.git_project, &app.git_thread).with("all-changes");
        assert_eq!(ctx.data(|d| d.get_temp::<bool>(scope)), Some(true), "a background refresh must not swallow the click");
        settle(&mut app);
    }

    #[test]
    fn checkpoints_only_offer_saved_user_turns_newest_first() {
        let mut first = Item::new(Kind::User, "first");
        first.snapshot = Some("tree@123".into());
        let mut steer = first.clone();
        steer.detail = crate::core::STEER_DETAIL.into();
        let mut automatic = first.clone();
        automatic.detail = crate::core::AUTO_DETAIL.into();
        let mut notice = first.clone();
        notice.kind = Kind::Notice;
        let mut last = Item::new(Kind::User, "last");
        last.snapshot = Some("tree@456".into());
        let items = [first, steer, automatic, notice, Item::new(Kind::User, "unsaved"), last];
        assert_eq!(checkpoints(&items).iter().map(|i| i.text.as_str()).collect::<Vec<_>>(), ["last", "first"]);
        assert!(checkpoints(&[]).is_empty());
    }

    #[test]
    fn terminal_and_changes_follow_the_selected_worktree() {
        let dir = crate::core::tests::TestDir::new();
        let store = crate::store::Store::open(dir.0.clone());
        let lock = store.lock().unwrap();
        let mut app = App::new(Core::new(store, || {}), lock, Default::default());
        let project = app.core.open_project(&dir.0.to_string_lossy());
        let id = app.core.new_thread(&project, Provider::Codex, "default", None);
        app.open_thread(project, id.clone());
        app.core.edit(&id, |t| t.cwd = Some("/repo/.leo/worktrees/fox".into()));
        assert_eq!(app.terminal_path().as_deref(), Some("/repo/.leo/worktrees/fox"));
        assert_eq!(app.git_dir(), app.terminal_path());
        app.core.edit(&id, |t| {
            t.cwd = None;
            t.worktree_pending = true;
        });
        assert!(app.git_dir().is_none() && app.terminal_path().is_none());
    }

    #[test]
    fn worker_publishes_before_repainting() {
        let ctx = egui::Context::default();
        let (signal, repaint) = std::sync::mpsc::channel();
        ctx.set_request_repaint_callback(move |_| {
            let _ = signal.send(());
        });
        let slot = spawn_job(&ctx, || std::thread::current().id());
        repaint.recv_timeout(Duration::from_secs(2)).unwrap();
        let worker = slot.lock().unwrap().take().unwrap();
        assert_ne!(worker, std::thread::current().id());
    }

    #[test]
    fn compact_commit_row_fits_a_narrow_panel() {
        let dir = crate::core::tests::TestDir::new();
        let store = crate::store::Store::open(dir.0.clone());
        let lock = store.lock().unwrap();
        let mut app = App::new(Core::new(store, || {}), lock, Default::default());
        app.git_project = Some(dir.0.to_string_lossy().into_owned());
        let view = crate::git::ChangeView {
            files: vec![FileChange { path: "a.rs".into(), status: 'M', added: 2, live: true, ..Default::default() }, FileChange { path: "b.rs".into(), status: 'A', added: 3, live: true, ..Default::default() }],
            committable: vec!["a.rs".into(), "b.rs".into()],
            all_files: 2,
            ..Default::default()
        };
        let ctx = egui::Context::default();
        crate::theme::install(&ctx);
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(320.0, 400.0));
        let mut out = ctx.run_ui(egui::RawInput { screen_rect: Some(screen), ..Default::default() }, |ui| {
            app.changes_footer(ui, &view, false);
        });
        out.textures_delta.clear();
        for key in ["draft-commit", "commit", "commit-more", "review"] {
            let rect = app.hot[key];
            assert!(screen.contains_rect(rect), "{key} clipped: {rect:?}");
        }
        assert!((app.hot["commit"].center().y - app.hot["commit-more"].center().y).abs() < 2.0);
    }

    #[test]
    fn file_row_actions_confirm_discard_and_keep_diff_closed() {
        let dir = crate::core::tests::TestDir::new();
        let repo = dir.0.join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        let run = |args: &[&str]| {
            let out = std::process::Command::new("git").arg("-C").arg(&repo).args(args).output().unwrap();
            assert!(out.status.success(), "{args:?}");
        };
        run(&["init", "-q", "--template="]);
        for (key, value) in [("user.name", "t"), ("user.email", "t@t"), ("commit.gpgSign", "false"), ("core.hooksPath", "/dev/null")] {
            run(&["config", "--local", key, value]);
        }
        let tracked = repo.join("a.txt");
        let untracked = repo.join("new.txt");
        std::fs::write(&tracked, "one\n").unwrap();
        run(&["add", "a.txt"]);
        run(&["commit", "-qm", "init"]);
        std::fs::write(&tracked, "two\n").unwrap();
        std::fs::write(&untracked, "fresh\n").unwrap();

        let store = crate::store::Store::open(dir.0.join("data"));
        let lock = store.lock().unwrap();
        let mut app = App::new(Core::new(store, || {}), lock, Default::default());
        let cwd = repo.to_str().unwrap();
        let project = app.core.open_project(cwd);
        app.git_project = Some(cwd.into());
        app.project = Some(project);
        app.show_changes = true;
        app.editor.tab = RightTab::Changes;
        let ctx = egui::Context::default();
        crate::theme::install(&ctx);
        ctx.all_styles_mut(|s| s.animation_time = 0.0);
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(320.0, 600.0));
        let frame = |app: &mut App, events| {
            app.hot.clear();
            let _ = ctx.run_ui(egui::RawInput { screen_rect: Some(screen), events, ..Default::default() }, |ui| {
                app.update_git(&ctx);
                app.changes_content(ui);
                app.draw_toasts(&ctx);
            });
        };
        let settle = |app: &mut App| {
            let until = Instant::now() + Duration::from_secs(10);
            loop {
                frame(app, vec![]);
                let idle = !app.review.busy() && !app.review.outdated && app.changes_job.is_none() && app.git_job.is_none();
                if idle && matches!(app.changes, Some(Ok(_))) {
                    break;
                }
                assert!(Instant::now() < until, "git never settled");
                std::thread::sleep(Duration::from_millis(5));
            }
            frame(app, vec![]);
            frame(app, vec![]);
        };
        let click = |app: &mut App, target: &str| {
            settle(app);
            let pos = app.hot.get(target).unwrap_or_else(|| panic!("no {target}")).center();
            for pressed in [true, false] {
                let button = egui::Event::PointerButton { pos, pressed, button: egui::PointerButton::Primary, modifiers: egui::Modifiers::NONE };
                frame(app, vec![egui::Event::PointerMoved(pos), button]);
            }
        };

        settle(&mut app);
        assert!(screen.contains_rect(app.hot["stage-file"]));
        assert!(screen.contains_rect(app.hot["discard-file"]));
        click(&mut app, "discard-file");
        settle(&mut app);
        assert!(!app.hot.contains_key("confirm-discard") && !app.hot.contains_key("diff-back"));
        assert_eq!(std::fs::read_to_string(&tracked).unwrap(), "one\n");
        assert_eq!(std::fs::read_to_string(&untracked).unwrap(), "fresh\n");
        click(&mut app, "undo-discard");
        settle(&mut app);
        assert_eq!(std::fs::read_to_string(&tracked).unwrap(), "two\n");
        std::fs::write(&tracked, "one\n").unwrap();
        app.changes_at = None;
        frame(&mut app, vec![]);
        settle(&mut app);
        click(&mut app, "discard-file");
        settle(&mut app);
        assert!(untracked.exists(), "a new file is asked about first");
        click(&mut app, "confirm-discard");
        settle(&mut app);
        assert!(!untracked.exists());
        click(&mut app, "undo-discard");
        settle(&mut app);
        assert_eq!(std::fs::read_to_string(&untracked).unwrap(), "fresh\n");
    }

    #[test]
    fn a_tick_follows_the_diff_and_opens_the_next_file_only_in_full_view() {
        let dir = crate::core::tests::TestDir::new();
        let store = crate::store::Store::open(dir.0.clone());
        let lock = store.lock().unwrap();
        let mut app = App::new(Core::new(store, || {}), lock, Default::default());
        let project = app.core.open_project(&dir.0.to_string_lossy());
        app.project = Some(project.clone());
        app.git_project = Some(dir.0.to_string_lossy().into_owned());
        let file = |path: &str, viewed: &str| FileChange { path: path.into(), status: 'M', added: 1, viewed: viewed.into(), ..Default::default() };
        let (a, b, c) = ("00000000000000aa", "00000000000000bb", "00000000000000cc");
        let view = crate::git::ChangeView { files: vec![file("a.rs", a), file("b.rs", b), file("c.rs", c), file("sub", "")], all_files: 4, ..Default::default() };
        app.tick(a, true);
        app.tick(b, true);
        let at = |path: &str| Some((false, path.to_string()));
        assert_eq!(app.next_unread(&view, at("a.rs"), true), at("c.rs"));
        assert_eq!(app.next_unread(&view, at("a.rs"), false), None, "the narrow panel goes back to the list");
        app.tick(c, true);
        assert_eq!(app.next_unread(&view, at("c.rs"), true), at("c.rs"));
        app.tick(a, false);

        let ctx = egui::Context::default();
        crate::theme::install(&ctx);
        ctx.all_styles_mut(|s| s.animation_time = 0.0);
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(320.0, 400.0));
        let draw = |app: &mut App, events| {
            app.hot.clear();
            let out = ctx.run_ui(egui::RawInput { screen_rect: Some(screen), events, ..Default::default() }, |ui| {
                app.changes_list(ui, &view, egui::Id::new("list"), &mut None, &mut None, &mut None);
            });
            out.shapes.iter().filter_map(|s| match &s.shape {
                egui::Shape::Text(t) => Some(t.galley.text().to_string()),
                _ => None,
            }).collect::<Vec<_>>()
        };
        draw(&mut app, vec![]);
        assert!(draw(&mut app, vec![]).iter().any(|text| text == "2 of 3 viewed"));
        assert!(screen.contains_rect(app.hot["viewed-file"]));
        let pos = app.hot["viewed-file"].center();
        for pressed in [true, false] {
            let button = egui::Event::PointerButton { pos, pressed, button: egui::PointerButton::Primary, modifiers: egui::Modifiers::NONE };
            draw(&mut app, vec![egui::Event::PointerMoved(pos), button]);
        }
        assert!(app.core.viewed(&project).contains_key(a));
        assert!(draw(&mut app, vec![]).iter().any(|text| text == "All viewed"));
    }

    #[test]
    fn the_launcher_and_new_tab_button_fit_a_narrow_panel() {
        let dir = crate::core::tests::TestDir::new();
        let store = crate::store::Store::open(dir.0.clone());
        let lock = store.lock().unwrap();
        let mut app = App::new(Core::new(store, || {}), lock, Default::default());
        let ctx = egui::Context::default();
        crate::theme::install(&ctx);
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(320.0, 550.0));
        let frame = |app: &mut App| {
            let _ = ctx.run_ui(egui::RawInput { screen_rect: Some(screen), ..Default::default() }, |ui| app.changes_content(ui));
        };
        frame(&mut app);
        for tab in RightTab::SURFACES {
            assert!(screen.contains_rect(app.hot[tab.describe().2]), "{tab:?}");
        }
        app.editor.opened = RightTab::SURFACES.to_vec();
        frame(&mut app);
        assert!(screen.contains_rect(app.hot["tab-new"]), "{:?}", app.hot["tab-new"]);
    }

    #[test]
    fn only_selected_and_hovered_panel_tabs_show_close_without_shifting() {
        let dir = crate::core::tests::TestDir::new();
        let store = crate::store::Store::open(dir.0.clone());
        let lock = store.lock().unwrap();
        let mut app = App::new(Core::new(store, || {}), lock, Default::default());
        app.editor.opened = RightTab::SURFACES.to_vec();
        let ctx = egui::Context::default();
        crate::theme::install(&ctx);
        let frame = |app: &mut App, pos| {
            let input = egui::RawInput { events: vec![egui::Event::PointerMoved(pos)], ..Default::default() };
            let out = ctx.run_ui(input, |ui| app.surface_bar(ui));
            out.shapes.iter().filter_map(|s| match &s.shape {
                egui::Shape::Text(t) if t.galley.text() == icon::X && t.fallback_color.a() > 0 => Some(t.pos),
                _ => None,
            }).collect::<Vec<_>>()
        };
        frame(&mut app, egui::pos2(10.0, 100.0));
        app.editor.tab = RightTab::Launcher;
        let away = egui::pos2(10.0, 100.0);
        assert!(frame(&mut app, away).is_empty());
        for tab in RightTab::SURFACES {
            let key = tab.describe().2;
            app.editor.tab = tab;
            let crosses = frame(&mut app, away);
            let cross = app.hot["tab-close"];
            assert_eq!(crosses.len(), 1);
            assert!(cross.contains(crosses[0]), "selected {tab:?}");
            app.editor.tab = RightTab::Launcher;
            frame(&mut app, away);
            let body = app.hot[key];
            let crosses = frame(&mut app, body.center());
            assert_eq!(crosses.len(), 1);
            assert!(crosses[0].x >= body.right() && crosses[0].x < body.right() + 22.0, "hovered {tab:?}");
            assert_eq!(app.hot[key], body);
        }
    }

    #[test]
    fn the_active_panel_tab_stays_in_view_when_the_strip_narrows() {
        let dir = crate::core::tests::TestDir::new();
        let store = crate::store::Store::open(dir.0.clone());
        let lock = store.lock().unwrap();
        let mut app = App::new(Core::new(store, || {}), lock, Default::default());
        app.editor.opened = vec![RightTab::Changes, RightTab::Preview, RightTab::GitHistory, RightTab::Code, RightTab::SideChat];
        app.editor.tab = RightTab::SideChat;
        let ctx = egui::Context::default();
        crate::theme::install(&ctx);
        let mut out = Default::default();
        for step in 0..60 {
            let width = if step == 0 { 290.0 } else { 180.0 };
            let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(width, 100.0))), time: Some(step as f64 / 30.0), ..Default::default() };
            out = ctx.run_ui(input, |ui| app.surface_bar(ui));
            out.textures_delta.clear();
        }
        assert!(out.shapes.iter().any(|s| matches!(&s.shape, egui::Shape::Text(t) if t.galley.text() == "Chat" && s.clip_rect.contains_rect(t.visual_bounding_rect()))));
    }

    #[test]
    fn a_full_tab_row_leaves_the_panel_its_width() {
        let dir = crate::core::tests::TestDir::new();
        let store = crate::store::Store::open(dir.0.clone());
        let lock = store.lock().unwrap();
        let mut app = App::new(Core::new(store, || {}), lock, Default::default());
        app.editor.opened = RightTab::SURFACES.to_vec();
        app.editor.tab = RightTab::SideChat;
        let ctx = egui::Context::default();
        crate::theme::install(&ctx);
        for width in [200.0, 272.0, 308.0, 400.0] {
            let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(width, 100.0))), ..Default::default() };
            let mut used = 0.0;
            let mut out = ctx.run_ui(input, |ui| {
                app.surface_bar(ui);
                used = ui.min_rect().width();
            });
            out.textures_delta.clear();
            assert!(used <= width + 0.5, "{used} in a {width} pt row");
        }
    }

    #[test]
    fn five_open_views_all_fit_a_default_width_panel_row() {
        let dir = crate::core::tests::TestDir::new();
        let store = crate::store::Store::open(dir.0.clone());
        let lock = store.lock().unwrap();
        let mut app = App::new(Core::new(store, || {}), lock, Default::default());
        app.editor.opened = vec![RightTab::Changes, RightTab::Preview, RightTab::GitHistory, RightTab::Code, RightTab::SideChat];
        app.editor.tab = RightTab::SideChat;
        let ctx = egui::Context::default();
        crate::theme::install(&ctx);
        let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(280.0, 100.0))), ..Default::default() };
        let mut out = ctx.run_ui(input, |ui| app.surface_bar(ui));
        out.textures_delta.clear();
        let glyphs = app.editor.opened.iter().map(|surface| surface.describe().1).chain(["Chat"]);
        for glyph in glyphs {
            assert!(out.shapes.iter().any(|s| matches!(&s.shape, egui::Shape::Text(t) if t.galley.text() == glyph && s.clip_rect.contains_rect(t.visual_bounding_rect()))), "{glyph:?} is cut off");
        }
    }

    #[test]
    fn a_double_click_closes_only_one_panel_tab() {
        let dir = crate::core::tests::TestDir::new();
        let store = crate::store::Store::open(dir.0.clone());
        let lock = store.lock().unwrap();
        let mut app = App::new(Core::new(store, || {}), lock, Default::default());
        app.editor.opened = vec![RightTab::Overview, RightTab::Pulls, RightTab::Agents];
        app.editor.tab = RightTab::Overview;
        let ctx = egui::Context::default();
        crate::theme::install(&ctx);
        let mut time = 0.0;
        let mut frame = |app: &mut App, events: Vec<egui::Event>| {
            time += 0.03;
            let input = egui::RawInput { time: Some(time), events, ..Default::default() };
            let mut out = ctx.run_ui(input, |ui| app.surface_bar(ui));
            out.textures_delta.clear();
        };
        frame(&mut app, vec![]);
        let at = app.hot["tab-close"].center();
        let press = |pressed| egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
        frame(&mut app, vec![egui::Event::PointerMoved(at)]);
        for _ in 0..2 {
            frame(&mut app, vec![press(true)]);
            frame(&mut app, vec![press(false)]);
        }
        assert!(app.editor.opened == [RightTab::Pulls, RightTab::Agents] && app.editor.tab == RightTab::Pulls);
        let at = app.hot["tab-close"].center();
        let press = |pressed| egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
        frame(&mut app, vec![egui::Event::PointerMoved(at + egui::vec2(0.0, 200.0))]);
        frame(&mut app, vec![egui::Event::PointerMoved(at)]);
        frame(&mut app, vec![press(true)]);
        frame(&mut app, vec![press(false)]);
        assert!(app.editor.opened == [RightTab::Agents], "coming back to it closes it");
    }
}
