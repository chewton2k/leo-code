use crate::theme;
use alacritty_terminal::grid::{Dimensions, Grid};
use alacritty_terminal::index::{Column, Line, Point};
use alacritty_terminal::selection::{SelectionRange, SelectionType};
use alacritty_terminal::term::cell::{Cell, Flags};
use alacritty_terminal::vte::ansi::Color;
use eframe::egui::{self, Event, Key, Modifiers, Ui};
use egui_term::{BackendCommand, BackendSettings, ColorPalette, FontSettings, PtyEvent, TerminalBackend, TerminalFont, TerminalMode, TerminalTheme, TerminalView};
use serde_json::{Value, json};
use std::collections::HashSet;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, channel};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, Weak};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const PHONE_HOLD: Duration = Duration::from_secs(4);
const PHONE_SCROLLBACK: usize = 300;
const PHONE_MAX_OPEN: usize = 16;
const PICK_LINES: usize = 2_000;
const PICK_BYTES: usize = 64 * 1024;
const SPACERS: Flags = Flags::WIDE_CHAR_SPACER.union(Flags::LEADING_WIDE_CHAR_SPACER);

struct Pty {
    backend: TerminalBackend,
    cell: (u16, u16),
    phone: Option<(Instant, u16, u16)>,
    typed: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Typing {
    Done,
    Starting,
    Busy,
    RunsLines,
    Failed,
}

const SHELL_START: Duration = Duration::from_secs(3);
const COMMAND_CAP: usize = 8 * 1024;

pub fn command_in(lang: &str, code: &str) -> Option<Result<String, &'static str>> {
    let lang = lang.to_ascii_lowercase();
    if !matches!(lang.as_str(), "sh" | "bash" | "zsh" | "shell" | "console") || code.len() > COMMAND_CAP {
        return None;
    }
    let code = code.replace("\r\n", "\n");
    let prompted: Vec<&str> = code.lines().filter_map(|line| line.trim_start().strip_prefix("$ ")).collect();
    let text = if lang == "console" && !prompted.is_empty() { prompted.join("\n") } else { code };
    let text = text.trim_end_matches('\n');
    if text.trim().is_empty() {
        return None;
    }
    Some(if text.chars().any(hidden) { Err("Has hidden characters") } else { Ok(text.to_string()) })
}

fn hidden(c: char) -> bool {
    c.is_control() && !matches!(c, '\t' | '\n')
        || matches!(c, '\u{ad}' | '\u{61c}' | '\u{180e}' | '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{feff}' | '\u{e0000}'..='\u{e007f}')
}

fn leaves_text(event: &Event) -> Option<bool> {
    match event {
        Event::Text(text) | Event::Ime(egui::ImeEvent::Commit(text)) => (!text.is_empty()).then_some(true),
        Event::Paste(_) => Some(true),
        Event::Key { key: Key::Enter, pressed: true, .. } => Some(false),
        Event::Key { key: Key::C, pressed: true, modifiers, .. } if modifiers.ctrl && !modifiers.mac_cmd => Some(false),
        Event::Key { key: Key::ArrowUp | Key::ArrowDown, pressed: true, .. } => Some(true),
        _ => None,
    }
}

type Live = Arc<Mutex<Pty>>;

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

struct Listed {
    id: u64,
    cwd: String,
    pid: i32,
    pty: Weak<Mutex<Pty>>,
    typed_from: HashSet<String>,
}

pub struct Shared {
    window: OnceLock<egui::Context>,
    listed: Mutex<Vec<Listed>>,
    opening: Mutex<()>,
    opened: Mutex<Vec<Terminal>>,
    last: AtomicU64,
}

impl Default for Shared {
    fn default() -> Self {
        let launched = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |since| since.as_millis() as u64);
        Shared { window: OnceLock::new(), listed: Mutex::default(), opening: Mutex::default(), opened: Mutex::default(), last: AtomicU64::new(launched) }
    }
}

impl Shared {
    pub fn attach(&self, ctx: &egui::Context) {
        self.window.get_or_init(|| ctx.clone());
    }

    pub fn add(&self, terminal: Terminal) -> Terminal {
        self.register(&terminal);
        terminal
    }

    fn register(&self, terminal: &Terminal) -> Option<u64> {
        let pty = terminal.backend.as_ref()?;
        let pid = lock(pty).backend.pty_id() as i32;
        let id = self.last.fetch_add(1, Ordering::Relaxed) + 1;
        lock(&self.listed).push(Listed { id, cwd: terminal.cwd.clone(), pid, pty: Arc::downgrade(pty), typed_from: HashSet::new() });
        Some(id)
    }

    fn running(&self) -> Vec<(u64, String, i32, Live)> {
        let mut listed = lock(&self.listed);
        let mut running = Vec::new();
        listed.retain(|entry| match entry.pty.upgrade() {
            Some(pty) if unsafe { libc::kill(entry.pid, 0) } == 0 => {
                running.push((entry.id, entry.cwd.clone(), entry.pid, pty));
                true
            }
            _ => false,
        });
        running
    }

    fn find(&self, id: u64) -> Option<(i32, Live)> {
        self.running().into_iter().find(|entry| entry.0 == id).map(|entry| (entry.2, entry.3))
    }

    pub fn list(&self) -> Vec<(u64, String)> {
        self.running().into_iter().map(|entry| (entry.0, entry.1)).collect()
    }

    pub fn open(&self, cwd: &str) -> Result<u64, &'static str> {
        let Some(ctx) = self.window.get() else { return Err("Leo's window is not ready yet.") };
        let _one_at_a_time = lock(&self.opening);
        if self.running().len() >= PHONE_MAX_OPEN {
            return Err("Too many terminals are open. Close one first.");
        }
        let terminal = Terminal::new(ctx, cwd, self.last.load(Ordering::Relaxed) + 1);
        let Some(id) = self.register(&terminal) else { return Err("Could not start a shell.") };
        lock(&self.opened).push(terminal);
        ctx.request_repaint();
        Ok(id)
    }

    pub fn has_opened(&self) -> bool {
        !lock(&self.opened).is_empty()
    }

    pub fn take_opened(&self) -> Vec<Terminal> {
        std::mem::take(&mut *lock(&self.opened))
    }

    pub fn screen(&self, id: u64, cols: u16, rows: u16, seen: &str) -> Option<Value> {
        let (_, live) = self.find(id)?;
        let mut pty = lock(&live);
        let (cols, rows) = (cols.clamp(20, 200), rows.clamp(5, 100));
        pty.phone = Some((Instant::now(), cols, rows));
        let (width, height) = pty.cell;
        pty.backend.process_command(BackendCommand::Resize(
            egui::vec2(f32::from(cols) * f32::from(width), f32::from(rows) * f32::from(height)).into(),
            egui::vec2(f32::from(width), f32::from(height)).into(),
        ));
        let content = pty.backend.sync();
        let (lines, cursor) = phone_lines(&content.grid, content.terminal_mode);
        let app_cursor = content.terminal_mode.contains(TerminalMode::APP_CURSOR);
        let paste = content.terminal_mode.contains(TerminalMode::BRACKETED_PASTE);
        drop(pty);
        let (lines, cursor) = (json!(lines), json!(cursor));
        let mut hasher = DefaultHasher::new();
        (lines.to_string(), cursor.to_string(), app_cursor, paste).hash(&mut hasher);
        let rev = format!("{:x}", hasher.finish());
        let lines = if rev == seen { Value::Null } else { lines };
        Some(json!({"rev": rev, "lines": lines, "cursor": cursor, "appCursor": app_cursor, "bracketedPaste": paste}))
    }

    pub fn input(&self, id: u64, bytes: Vec<u8>, from: &str) -> Option<bool> {
        let (_, live) = self.find(id)?;
        {
            let mut pty = lock(&live);
            pty.typed = !matches!(bytes.last(), Some(b'\r' | b'\n' | 3));
            pty.backend.process_command(BackendCommand::Write(bytes));
        }
        Some(lock(&self.listed).iter_mut().find(|entry| entry.id == id).is_some_and(|entry| entry.typed_from.insert(from.to_string())))
    }

    pub fn close(&self, id: u64) -> bool {
        let Some((pid, _)) = self.find(id) else { return false };
        unsafe { libc::kill(pid, libc::SIGHUP) == 0 }
    }
}

type Run = (String, Value, Value, u8);

fn paint(color: Color) -> Value {
    let hex = |r: u8, g: u8, b: u8| json!(format!("#{r:02x}{g:02x}{b:02x}"));
    match color {
        Color::Named(name) => match name as usize {
            n @ 0..16 => json!(n),
            n @ 259..=266 => json!(n - 259),
            _ => Value::Null,
        },
        Color::Indexed(n @ 0..16) => json!(n),
        Color::Indexed(n @ 16..232) => {
            let step = |v: u8| if v == 0 { 0 } else { 55 + 40 * v };
            let n = n - 16;
            hex(step(n / 36), step(n / 6 % 6), step(n % 6))
        }
        Color::Indexed(n) => {
            let grey = 8 + 10 * (n - 232);
            hex(grey, grey, grey)
        }
        Color::Spec(rgb) => hex(rgb.r, rgb.g, rgb.b),
    }
}

fn runs(grid: &Grid<Cell>, line: Line) -> Vec<Run> {
    let mut runs: Vec<Run> = Vec::new();
    for column in 0..grid.columns() {
        let cell = &grid[line][Column(column)];
        if cell.flags.intersects(SPACERS) {
            continue;
        }
        let (mut fg, mut bg) = (paint(cell.fg), paint(cell.bg));
        if cell.flags.contains(Flags::INVERSE) {
            (fg, bg) = (if bg.is_null() { json!("bg") } else { bg }, if fg.is_null() { json!("fg") } else { fg });
        }
        let bold = u8::from(cell.flags.contains(Flags::BOLD));
        let hidden = cell.flags.contains(Flags::HIDDEN);
        let shown = if hidden || cell.c == '\t' { ' ' } else { cell.c };
        match runs.last_mut() {
            Some(run) if run.1 == fg && run.2 == bg && run.3 == bold => run.0.push(shown),
            _ => runs.push((shown.to_string(), fg, bg, bold)),
        }
        if !hidden && let Some(run) = runs.last_mut() {
            run.0.extend(cell.zerowidth().into_iter().flatten());
        }
    }
    while let Some(last) = runs.last_mut().filter(|run| run.2.is_null()) {
        let kept = last.0.trim_end_matches(' ').len();
        last.0.truncate(kept);
        if kept > 0 {
            break;
        }
        runs.pop();
    }
    runs
}

fn chars_before(grid: &Grid<Cell>, line: Line, column: usize) -> usize {
    (0..column.min(grid.columns()))
        .map(|at| &grid[line][Column(at)])
        .filter(|cell| !cell.flags.intersects(SPACERS))
        .map(|cell| 1 + if cell.flags.contains(Flags::HIDDEN) { 0 } else { cell.zerowidth().map_or(0, <[char]>::len) })
        .sum()
}

fn phone_lines(grid: &Grid<Cell>, mode: TerminalMode) -> (Vec<Vec<Run>>, Option<(usize, usize)>) {
    let back = grid.history_size().min(PHONE_SCROLLBACK);
    let mut lines: Vec<Vec<Run>> = (-(back as i32)..grid.screen_lines() as i32).map(|at| runs(grid, Line(at))).collect();
    let cursor = mode.contains(TerminalMode::SHOW_CURSOR)
        .then(|| ((back as i32 + grid.cursor.point.line.0).max(0) as usize, chars_before(grid, grid.cursor.point.line, grid.cursor.point.column.0)));
    if !mode.contains(TerminalMode::ALT_SCREEN) {
        let written = lines.iter().rposition(|line| !line.is_empty()).map_or(0, |at| at + 1);
        lines.truncate(written.max(cursor.map_or(0, |(line, _)| line + 1)));
    }
    (lines, cursor)
}

pub struct Picked {
    pub text: String,
    pub clipped: bool,
    pub anchor: Option<egui::Rect>,
    pub pane: egui::Rect,
    pub bar: Option<egui::Rect>,
    pub opened: Instant,
    pub frame: u64,
}

fn picked_text(grid: &Grid<Cell>, range: &SelectionRange) -> Option<(String, bool)> {
    let first = range.start.line.0.max(-(grid.history_size() as i32));
    let last = range.end.line.0.min(grid.screen_lines() as i32 - 1);
    let from = first.max(last + 1 - PICK_LINES as i32);
    let mut text = String::new();
    for line in from..=last {
        let mut row = String::new();
        for column in (0..grid.columns()).filter(|column| range.contains(Point::new(Line(line), Column(*column)))) {
            let cell = &grid[Line(line)][Column(column)];
            if cell.flags.contains(Flags::HIDDEN) {
                row.push(' ');
            } else if !cell.flags.intersects(SPACERS) {
                row.push(cell.c);
                row.extend(cell.zerowidth().into_iter().flatten());
            }
        }
        if grid[Line(line)][Column(grid.columns() - 1)].flags.contains(Flags::WRAPLINE) {
            text.push_str(&row);
        } else {
            text.push_str(row.trim_end());
            text.push('\n');
        }
    }
    let cut = text.len().saturating_sub(PICK_BYTES);
    let cut = (cut..=text.len()).find(|at| text.is_char_boundary(*at)).unwrap_or(0);
    let kept = text[cut..].trim_end();
    let start = kept.len() - kept.trim_start().len();
    let start = kept[..start].rfind('\n').map_or(0, |at| at + 1);
    (!kept.is_empty()).then(|| (kept[start..].to_string(), from > first || cut > 0))
}

fn picked_rect(grid: &Grid<Cell>, range: &SelectionRange, origin: egui::Pos2, cell: egui::Vec2) -> Option<egui::Rect> {
    let offset = grid.display_offset() as i32;
    let top = (range.start.line.0 + offset).max(0);
    let bottom = (range.end.line.0 + offset).min(grid.screen_lines() as i32 - 1);
    let (left, right) = if range.start.line == range.end.line { (range.start.column.0, range.end.column.0 + 1) } else { (0, grid.columns()) };
    let at = |column: usize, line: i32| origin + egui::vec2(column as f32 * cell.x, line as f32 * cell.y);
    (top <= bottom).then(|| egui::Rect::from_min_max(at(left, top), at(right, bottom + 1)))
}

pub struct Terminal {
    pub picked: Option<Picked>,
    pressing: bool,
    pub cwd: String,
    pub focused: bool,
    backend: Option<Live>,
    events: Receiver<(u64, PtyEvent)>,
    error: Option<String>,
    started_at: Instant,
}

impl Terminal {
    pub fn new(ctx: &egui::Context, cwd: &str, id: u64) -> Self {
        let started_at = Instant::now();
        let (tx, events) = channel();
        let settings = BackendSettings {
            // A desktop launch can have no TERM. Set it for this PTY's shell only.
            shell: "/usr/bin/env".into(),
            args: vec!["TERM=xterm-256color".into(), std::env::var("SHELL").unwrap_or_else(|_| "/bin/zsh".into()), "-l".into()],
            working_directory: Some(cwd.into()),
        };
        let (backend, error) = match TerminalBackend::new(id, ctx.clone(), tx, settings) {
            Ok(b) => (Some(Terminal::share(b)), None),
            Err(e) => (None, Some(format!("Could not start a shell: {e}"))),
        };
        Terminal { cwd: cwd.to_string(), focused: true, backend, events, error, started_at, picked: None, pressing: false }
    }

    fn share(backend: TerminalBackend) -> Live {
        Arc::new(Mutex::new(Pty { backend, cell: (1, 1), phone: None, typed: false }))
    }

    /// Type a command into the shell, as if the user had.
    pub fn run(&mut self, command: &str) {
        if let Some(pty) = &self.backend {
            lock(pty).backend.process_command(BackendCommand::Write(format!("{command}\n").into_bytes()));
        }
    }

    pub fn type_in(&self, text: &str) -> Typing {
        let Some(live) = &self.backend else { return Typing::Failed };
        let mut pty = lock(live);
        let brackets = pty.backend.sync().terminal_mode.contains(TerminalMode::BRACKETED_PASTE);
        if !brackets && self.started_at.elapsed() < SHELL_START {
            return Typing::Starting;
        }
        let shell = pty.backend.pty_id() as i32;
        if pty.typed || foreground(shell).or_else(|| suspended(shell)).is_some() {
            return Typing::Busy;
        }
        let bytes = match brackets {
            true => format!("\x1b[200~{text}\x1b[201~"),
            false if text.contains('\n') => return Typing::RunsLines,
            false => text.replace('\t', " "),
        };
        pty.typed = true;
        pty.backend.process_command(BackendCommand::Write(bytes.into_bytes()));
        Typing::Done
    }

    pub fn busy_with(&self) -> Option<String> {
        let shell = lock(self.backend.as_ref()?).backend.pty_id() as i32;
        let program = foreground(shell).or_else(|| suspended(shell))?;
        Some(command_label(&typed_command(program).unwrap_or_default()))
    }

    pub fn failed_to_start(&self) -> bool {
        self.backend.is_none()
    }

    pub fn exited(&mut self) -> bool {
        for (_, event) in self.events.try_iter() {
            match event {
                // shortcut: use observation time until PTY events carry an exit timestamp.
                PtyEvent::ChildExit(status) if !status.success() && self.started_at.elapsed() < Duration::from_secs(2) => {
                    self.error = Some(format!("Shell startup failed ({status}). Check startup files."));
                }
                PtyEvent::Exit => return true,
                _ => {}
            }
        }
        false
    }

    pub fn startup_error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    pub fn unpick(&mut self) {
        self.picked = None;
        if let Some(pty) = &self.backend {
            lock(pty).backend.process_command(BackendCommand::SelectStart(SelectionType::Simple, 0.0, 0.0));
        }
    }

    fn hide_pick(&mut self, ui: &Ui, allow_keyboard: bool) {
        let Some(picked) = &self.picked else { return };
        let (pressed, held, pos) = ui.input(|i| (i.pointer.any_pressed(), i.pointer.any_down() || i.pointer.any_released(), i.pointer.interact_pos()));
        let mut hide = if pressed { !pos.is_some_and(|pos| picked.bar.is_some_and(|bar| bar.contains(pos))) } else { !self.focused && !held };
        if self.focused && allow_keyboard {
            ui.input_mut(|i| {
                i.events.retain(|event| match event {
                    Event::Key { key: Key::Escape, pressed: true, modifiers, .. } if modifiers.is_none() && !hide => {
                        hide = true;
                        false
                    }
                    Event::Key { pressed: true, modifiers, .. } => {
                        hide |= !modifiers.command;
                        true
                    }
                    Event::Text(_) | Event::Paste(_) => {
                        hide = true;
                        true
                    }
                    _ => true,
                });
            });
        }
        if hide {
            self.picked = None;
        }
    }

    fn pick(&mut self, ui: &Ui, pty: &Pty, response: &egui::Response, pane: egui::Rect) {
        let (pressed, released) = ui.input(|i| (i.pointer.primary_pressed(), i.pointer.primary_released()));
        if pressed {
            self.pressing = self.focused && response.contains_pointer();
        }
        let content = pty.backend.last_content();
        let Some(range) = content.selectable_range.filter(|_| !content.terminal_mode.intersects(TerminalMode::MOUSE_MODE)) else {
            self.picked = None;
            return;
        };
        if released
            && std::mem::take(&mut self.pressing)
            && let Some((text, clipped)) = picked_text(&content.grid, &range)
        {
            self.picked = Some(Picked { text, clipped, anchor: None, pane, bar: None, opened: Instant::now(), frame: 0 });
            ui.ctx().request_repaint();
        }
        if let Some(picked) = &mut self.picked {
            let cell = egui::vec2(f32::from(pty.cell.0), f32::from(pty.cell.1));
            picked.anchor = picked_rect(&content.grid, &range, response.rect.min, cell);
            (picked.pane, picked.frame) = (pane, ui.ctx().cumulative_frame_nr());
        }
    }

    pub fn show(&mut self, ui: &mut Ui, allow_keyboard: bool) -> Option<egui::Id> {
        self.hide_pick(ui, allow_keyboard);
        let Some(live) = self.backend.clone() else {
            ui.label(egui::RichText::new(self.error.as_deref().unwrap_or("")).color(theme::p().faint));
            return None;
        };
        let mut pty = lock(&live);
        let take_focus = self.focused && allow_keyboard && !egui::Popup::is_any_open(ui.ctx())
            && ui.memory(|m| m.top_modal_layer().is_none());
        if take_focus && let Some(typed) = ui.input(|i| i.events.iter().rev().find_map(leaves_text)) {
            pty.typed = typed;
        }
        let palette = ColorPalette {
            background: egui::ecolor::HexColor::Hex6(theme::p().terminal_bg).to_string(),
            foreground: egui::ecolor::HexColor::Hex6(theme::p().text).to_string(),
            ..Default::default()
        };
        let font = TerminalFont::new(FontSettings { font_type: theme::code_mono(13.5) });
        let measure = font.font_measure(ui.ctx());
        pty.cell = (measure.width.max(1.0) as u16, measure.height.max(1.0) as u16);
        let area = ui.available_rect_before_wrap();
        let held = pty.phone.and_then(|(at, cols, rows)| Some((PHONE_HOLD.checked_sub(at.elapsed())?, cols, rows)));
        let rect = held.map_or(area, |(_, cols, rows)| {
            let size = egui::vec2(f32::from(cols) * f32::from(pty.cell.0), f32::from(rows) * f32::from(pty.cell.1));
            egui::Rect::from_min_size(egui::pos2(area.left(), area.top().min(area.bottom() - size.y)), size)
        });
        let mut pane = ui.new_child(egui::UiBuilder::new().id_salt("pty").max_rect(rect));
        pane.set_clip_rect(area.intersect(ui.clip_rect()));
        let view = TerminalView::new(&mut pane, &mut pty.backend)
            .set_focus(take_focus)
            .set_size(rect.size())
            .set_theme(TerminalTheme::new(Box::new(palette)))
            .set_font(font);
        let response = pane.add(view);
        self.pick(ui, &pty, &response, area.intersect(ui.clip_rect()));
        ui.allocate_rect(area, egui::Sense::hover());
        if let Some((left, ..)) = held {
            ui.ctx().request_repaint_after(left);
            let painter = ui.painter().with_clip_rect(area.intersect(ui.clip_rect()));
            let label = painter.layout_no_wrap("Sized for your phone".into(), egui::FontId::proportional(11.0), theme::p().muted);
            let chip = egui::Align2::RIGHT_BOTTOM.anchor_size(area.right_bottom() - egui::vec2(4.0, 4.0), label.size() + egui::vec2(16.0, 8.0));
            painter.rect(chip, 8, theme::p().terminal_bg, egui::Stroke::new(1.0, theme::p().line), egui::StrokeKind::Inside);
            painter.galley(chip.min + egui::vec2(8.0, 4.0), label, theme::p().muted);
        }
        if !response.has_focus() {
            return None;
        }
        ui.memory_mut(|m| m.set_focus_lock_filter(response.id, egui::EventFilter {
            tab: true, horizontal_arrows: true, vertical_arrows: true, escape: true,
        }));
        // shortcut: forward common shell keys until egui_term separates keyboard focus from mouse hover.
        if !response.contains_pointer() {
            let (events, modifiers) = ui.input(|i| (i.events.clone(), i.modifiers));
            let backend = &mut pty.backend;
            let app_cursor = backend.last_content().terminal_mode.contains(TerminalMode::APP_CURSOR);
            for event in events {
                let input = match event {
                    Event::Copy if cfg!(target_os = "macos") || modifiers.shift => {
                        ui.ctx().copy_text(backend.selectable_content());
                        continue;
                    }
                    Event::Copy => vec![3],
                    Event::Paste(text) if cfg!(target_os = "macos") || modifiers.shift => text.into_bytes(),
                    Event::Paste(_) => vec![22],
                    Event::Text(text) => text.into_bytes(),
                    Event::Key { key, pressed: true, modifiers, .. } => key_bytes(key, modifiers, app_cursor),
                    _ => continue,
                };
                if !input.is_empty() {
                    backend.process_command(BackendCommand::Write(input));
                }
            }
        }
        Some(response.id)
    }
}

fn process(pid: i32) -> Option<libc::proc_bsdinfo> {
    let mut info = std::mem::MaybeUninit::<libc::proc_bsdinfo>::uninit();
    let size = std::mem::size_of::<libc::proc_bsdinfo>() as i32;
    let read = unsafe { libc::proc_pidinfo(pid, libc::PROC_PIDTBSDINFO, 0, info.as_mut_ptr().cast(), size) };
    (read == size).then(|| unsafe { info.assume_init() })
}

fn foreground(shell: i32) -> Option<i32> {
    let info = process(shell)?;
    (info.e_tpgid != 0 && info.e_tpgid != info.pbi_pgid).then_some(info.e_tpgid as i32)
}

fn suspended(shell: i32) -> Option<i32> {
    let mut children = [0i32; 256];
    unsafe { libc::proc_listchildpids(shell, children.as_mut_ptr().cast(), std::mem::size_of_val(&children) as i32) };
    children.into_iter().filter(|pid| *pid > 0).find(|pid| process(*pid).is_some_and(|info| info.pbi_status == libc::SSTOP))
}

fn typed_command(pid: i32) -> Option<String> {
    let mut buffer = vec![0u8; 1 << 20];
    let mut size = buffer.len();
    let mut name = [libc::CTL_KERN, libc::KERN_PROCARGS2, pid];
    let read = unsafe { libc::sysctl(name.as_mut_ptr(), name.len() as u32, buffer.as_mut_ptr().cast(), &mut size, std::ptr::null_mut(), 0) };
    if read != 0 {
        return None;
    }
    let (count, rest) = buffer.get(..size)?.split_first_chunk::<4>()?;
    let path_end = rest.iter().position(|b| *b == 0)?;
    let start = path_end + rest[path_end..].iter().position(|b| *b != 0)?;
    let words = rest[start..].split(|b| *b == 0).take(usize::try_from(i32::from_ne_bytes(*count)).ok()?);
    Some(words.map(String::from_utf8_lossy).collect::<Vec<_>>().join(" "))
}

fn command_label(args: &str) -> String {
    let mut words: Vec<&str> = args.split_whitespace().collect();
    let base = |word: &str| word.rsplit('/').next().unwrap_or_default().to_string();
    let runner = words.first().is_some_and(|w| {
        let name = base(w).to_lowercase();
        ["node", "python", "ruby", "perl", "bash", "zsh", "sh"].iter().any(|r| name.starts_with(r))
    });
    if runner && words.get(1).is_some_and(|w| w.starts_with('/')) {
        words.remove(0);
    }
    let Some((first, rest)) = words.split_first() else { return "A program".into() };
    let label = std::iter::once(base(first)).chain(rest.iter().map(|w| w.to_string())).collect::<Vec<_>>().join(" ");
    if label.chars().count() > 40 { label.chars().take(39).chain(['\u{2026}']).collect() } else { label }
}

fn key_bytes(key: Key, modifiers: Modifiers, app_cursor: bool) -> Vec<u8> {
    if modifiers.mac_cmd {
        return vec![];
    }
    if modifiers.ctrl && !modifiers.alt && let [letter @ b'A'..=b'Z'] = key.name().as_bytes() {
        return vec![letter - b'A' + 1];
    }
    let sequence = match key {
        Key::Enter => "\r",
        Key::Tab if modifiers.shift => "\x1b[Z",
        Key::Tab => "\t",
        Key::Escape => "\x1b",
        Key::Backspace if modifiers.alt => "\x1b\x7f",
        Key::Backspace => "\x7f",
        Key::Insert => "\x1b[2~",
        Key::Delete => "\x1b[3~",
        Key::PageUp => "\x1b[5~",
        Key::PageDown => "\x1b[6~",
        Key::ArrowUp | Key::ArrowDown | Key::ArrowRight | Key::ArrowLeft | Key::Home | Key::End => {
            let end = match key {
                Key::ArrowUp => b'A', Key::ArrowDown => b'B', Key::ArrowRight => b'C', Key::ArrowLeft => b'D',
                Key::Home => b'H', _ => b'F',
            };
            let modifier = u8::from(modifiers.shift) + 2 * u8::from(modifiers.alt) + 4 * u8::from(modifiers.ctrl);
            if modifier != 0 {
                return vec![27, b'[', b'1', b';', b'1' + modifier, end];
            }
            return vec![27, if app_cursor { b'O' } else { b'[' }, end];
        }
        _ => "",
    };
    sequence.as_bytes().to_vec()
}

#[cfg(test)]
pub(crate) fn scripted(ctx: &egui::Context, script: &str) -> Terminal {
    let (tx, events) = channel();
    let settings = BackendSettings { shell: "/bin/sh".into(), args: vec!["-c".into(), script.into()], working_directory: Some("/".into()) };
    let backend = TerminalBackend::new(0, ctx.clone(), tx, settings).unwrap();
    Terminal { cwd: "/".into(), focused: false, backend: Some(Terminal::share(backend)), events, error: None, started_at: Instant::now(), picked: None, pressing: false }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_paused_program_counts_as_running_and_a_waiting_shell_does_not() {
        let ctx = egui::Context::default();
        let seen = |script: &str, want: Option<&str>| {
            let shell = scripted(&ctx, script);
            let until = Instant::now() + Duration::from_secs(5);
            while shell.busy_with().as_deref() != want && Instant::now() < until {
                std::thread::sleep(Duration::from_millis(20));
            }
            shell.busy_with()
        };
        assert_eq!(seen("set -m; sleep 21 & sleep 0.3; kill -STOP $!; read x", Some("sleep 21")).as_deref(), Some("sleep 21"));
        assert_eq!(seen("read x", None), None);
    }

    #[test]
    fn only_plain_shell_commands_are_offered_and_their_last_line_end_is_dropped() {
        let ready = |lang: &str, code: &str| command_in(lang, code).and_then(Result::ok);
        assert_eq!(ready("bash", "npm test\r\n\n").as_deref(), Some("npm test"));
        assert_eq!(ready("zsh", "a\n\tb").as_deref(), Some("a\n\tb"));
        assert_eq!(ready("console", "$ ls\na.txt\n$ cat a.txt\nhi").as_deref(), Some("ls\ncat a.txt"));
        assert_eq!(ready("console", "ls").as_deref(), Some("ls"));
        for (lang, code) in [("", "ls"), ("rust", "ls"), ("sh", "\n"), ("sh", &*"x".repeat(COMMAND_CAP + 1))] {
            assert_eq!(command_in(lang, code), None, "{lang}");
        }
        for code in ["ls\x1b[201~\nrm x", "ls\rrm x", "ls\u{3}", "a\u{202e}b", "a\u{200b}b", "a\u{9b}b"] {
            assert_eq!(command_in("sh", code), Some(Err("Has hidden characters")), "{code:?}");
        }
    }

    #[test]
    fn a_command_is_put_at_the_prompt_without_running_and_only_in_a_free_shell() {
        let ctx = egui::Context::default();
        let dir = crate::core::tests::TestDir::new();
        std::fs::create_dir_all(&dir.0).unwrap();
        let (mark, heard) = (dir.0.join("mark"), dir.0.join("heard"));
        let shell = scripted(&ctx, &format!("stty -echo -icanon; printf '\\033[?2004h'; exec cat > '{}'", heard.display()));
        let until = Instant::now() + Duration::from_secs(5);
        let text = format!("touch {}\nls", mark.display());
        while shell.type_in(&text) == Typing::Starting && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(20));
        }
        let read = || std::fs::read_to_string(&heard).unwrap_or_default();
        while !read().ends_with("\x1b[201~") && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(read(), format!("\x1b[200~{text}\x1b[201~"));
        assert_eq!(shell.type_in("ls"), Typing::Busy, "something is typed already");

        let mut old = scripted(&ctx, "exec cat");
        assert_eq!(old.type_in("ls"), Typing::Starting);
        old.started_at = Instant::now().checked_sub(SHELL_START).unwrap();
        assert_eq!(old.type_in("ls\npwd"), Typing::RunsLines);
        assert_eq!(old.type_in("ls"), Typing::Done);
        assert!(!mark.exists());
    }

    #[test]
    fn a_running_command_is_named_the_way_it_was_typed() {
        assert_eq!(command_label("npm run dev"), "npm run dev");
        assert_eq!(command_label("node /opt/homebrew/bin/vite --port 5173"), "vite --port 5173");
        assert_eq!(command_label("/usr/bin/python3 -m http.server"), "python3 -m http.server");
        assert_eq!(command_label(""), "A program");
        assert_eq!(command_label(&"x".repeat(90)).chars().count(), 40);
    }

    #[test]
    fn a_phone_reads_color_and_scrollback_at_its_own_width() {
        let ctx = egui::Context::default();
        let shared = Shared::default();
        let _shell = shared.add(scripted(&ctx, "printf '\\033[1;32mgreen\\033[0m\\n'; seq 1 40; printf done; exec cat"));
        let (id, cwd) = shared.list()[0].clone();
        assert_eq!(cwd, "/");
        let until = Instant::now() + Duration::from_secs(2);
        let screen = loop {
            let screen = shared.screen(id, 30, 10, "").unwrap();
            if screen["lines"].to_string().contains("done") || Instant::now() > until {
                break screen;
            }
            std::thread::sleep(Duration::from_millis(10));
        };
        let lines = screen["lines"].as_array().unwrap();
        assert_eq!(lines[0], json!([["green", 2, null, 1]]));
        assert_eq!(lines[40], json!([["40", null, null, 0]]));
        assert_eq!(screen["cursor"], json!([41, 4]));
        let again = shared.screen(id, 30, 10, screen["rev"].as_str().unwrap()).unwrap();
        assert_eq!(again["lines"], Value::Null);
        assert!(shared.screen(id + 1, 30, 10, "").is_none());
        assert_eq!(shared.input(id + 1, b"x".to_vec(), "phone"), None);
        assert!(!shared.close(id + 1));
    }

    #[test]
    fn a_phone_cursor_counts_characters_and_inverse_keeps_the_page_colors() {
        let ctx = egui::Context::default();
        let shared = Shared::default();
        let _shell = shared.add(scripted(&ctx, "printf '\\033[7minv\\033[0m\\n\\033[38;5;196m\\346\\274\\242e\\314\\201\\033[0mz'; exec cat"));
        let id = shared.list()[0].0;
        assert!(id > 1_000_000_000_000 && id < 1 << 53);
        let until = Instant::now() + Duration::from_secs(2);
        let screen = loop {
            let screen = shared.screen(id, 30, 10, "").unwrap();
            if screen["lines"].to_string().contains('z') || Instant::now() > until {
                break screen;
            }
            std::thread::sleep(Duration::from_millis(10));
        };
        assert_eq!(screen["lines"][0], json!([["inv", "bg", "fg", 0]]));
        assert_eq!(screen["lines"][1], json!([["\u{6f22}e\u{301}", "#ff0000", null, 0], ["z", null, null, 0]]));
        assert_eq!(screen["cursor"], json!([1, 4]));
        assert_eq!(shared.input(id, b"x".to_vec(), "phone"), Some(true));
        assert_eq!(shared.input(id, b"x".to_vec(), "phone"), Some(false));
        assert_eq!(shared.input(id, b"x".to_vec(), "tablet"), Some(true));
    }

    #[test]
    fn focused_terminal_keys_send_shell_controls_without_hover() {
        assert_eq!(key_bytes(Key::C, Modifiers::CTRL, false), b"\x03");
        assert_eq!(key_bytes(Key::C, Modifiers::MAC_CMD | Modifiers::COMMAND, false), b"");
        assert_eq!(key_bytes(Key::Backspace, Modifiers::NONE, false), b"\x7f");
        assert_eq!(key_bytes(Key::Delete, Modifiers::NONE, false), b"\x1b[3~");
        assert_eq!(key_bytes(Key::ArrowLeft, Modifiers::NONE, true), b"\x1bOD");
        assert_eq!(key_bytes(Key::ArrowLeft, Modifiers::ALT, false), b"\x1b[1;3D");
        assert_eq!(key_bytes(Key::A, Modifiers::NONE, false), b"");
    }

    #[test]
    fn terminal_keeps_keyboard_input_after_the_pointer_leaves() {
        use std::os::unix::process::ExitStatusExt;

        let ctx = egui::Context::default();
        let (tx, events) = channel();
        let backend = TerminalBackend::new(0, ctx.clone(), tx, BackendSettings {
            shell: "/bin/sh".into(),
            args: vec!["-c".into(), "stty -echo -icanon && printf 'READY\\n' && exec cat -v".into()],
            working_directory: None,
        }).unwrap();
        let mut terminal = Terminal { cwd: "/".into(), focused: true, backend: Some(Terminal::share(backend)), events, error: None, started_at: Instant::now(), picked: None, pressing: false };
        let frame = |terminal: &mut Terminal, events| {
            let _ = ctx.run_ui(egui::RawInput { events, screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(600.0, 400.0))), ..Default::default() }, |ui| {
                ui.set_max_size(egui::vec2(300.0, 150.0));
                terminal.show(ui, true);
            });
        };
        let wait_for = |terminal: &mut Terminal, text: &str| {
            let until = Instant::now() + Duration::from_secs(2);
            while Instant::now() < until {
                let mut pty = lock(terminal.backend.as_ref().unwrap());
                let grid = &pty.backend.sync().grid;
                let found = grid.display_iter().map(|cell| cell.c).collect::<String>().contains(text);
                drop(pty);
                if found {
                    return true;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            false
        };
        let press = |key, modifiers| Event::Key { key, physical_key: Some(key), pressed: true, repeat: false, modifiers };
        frame(&mut terminal, vec![Event::PointerMoved(egui::pos2(40.0, 40.0))]);
        assert!(wait_for(&mut terminal, "READY"));
        frame(&mut terminal, vec![
            Event::PointerMoved(egui::pos2(500.0, 300.0)), Event::Text("x".into()),
            press(Key::Backspace, Modifiers::NONE), press(Key::Delete, Modifiers::NONE),
        ]);
        assert!(wait_for(&mut terminal, "x^?^[[3~"));
        frame(&mut terminal, vec![press(Key::C, Modifiers::CTRL)]);
        let until = Instant::now() + Duration::from_secs(2);
        while let Ok((_, event)) = terminal.events.recv_timeout(until.saturating_duration_since(Instant::now())) {
            if let PtyEvent::ChildExit(status) = event {
                assert_eq!(status.signal(), Some(libc::SIGINT));
                return;
            }
        }
        panic!("Ctrl+C did not interrupt the foreground program");
    }

    #[test]
    fn a_selection_is_offered_on_release_and_escape_only_hides_the_offer() {
        let ctx = egui::Context::default();
        let mut terminal = scripted(&ctx, "stty -echo -icanon; printf '\\n  first line\\nsecond\\n'; exec cat -v");
        terminal.focused = true;
        let frame = |terminal: &mut Terminal, events| {
            let _ = ctx.run_ui(egui::RawInput { events, screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(600.0, 400.0))), ..Default::default() }, |ui| {
                terminal.show(ui, true);
            });
        };
        let screen = |terminal: &Terminal| lock(terminal.backend.as_ref().unwrap()).backend.sync().grid.display_iter().map(|cell| cell.c).collect::<String>();
        let button = |pos, pressed| Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
        let key = |key| Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::NONE };
        let until = Instant::now() + Duration::from_secs(2);
        frame(&mut terminal, vec![Event::PointerMoved(egui::pos2(20.0, 20.0))]);
        while !screen(&terminal).contains("second") && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(10));
        }
        let (from, to) = (egui::pos2(9.0, 9.0), egui::pos2(500.0, 120.0));
        let drag = |terminal: &mut Terminal| {
            frame(terminal, vec![Event::PointerMoved(from), button(from, true)]);
            frame(terminal, vec![Event::PointerMoved(to)]);
            assert!(terminal.picked.is_none());
            frame(terminal, vec![button(to, false)]);
        };
        drag(&mut terminal);
        let picked = terminal.picked.as_ref().expect("the selection is offered");
        assert_eq!((picked.text.as_str(), picked.clipped), ("  first line\nsecond", false));
        assert!(picked.anchor.is_some());

        frame(&mut terminal, vec![key(Key::Escape)]);
        assert!(terminal.picked.is_none());
        frame(&mut terminal, vec![Event::Text("x".into())]);
        let until = Instant::now() + Duration::from_secs(2);
        while !screen(&terminal).contains('x') && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(10));
        }
        let shown = screen(&terminal);
        assert!(shown.contains('x') && !shown.contains("^["), "{shown}");

        drag(&mut terminal);
        assert!(terminal.picked.is_some());
        terminal.unpick();
        frame(&mut terminal, vec![]);
        assert!(lock(terminal.backend.as_ref().unwrap()).backend.last_content().selectable_range.is_none());
        frame(&mut terminal, vec![button(from, true)]);
        frame(&mut terminal, vec![button(from, false)]);
        assert!(terminal.picked.is_none());
    }

    #[test]
    fn a_long_selection_keeps_its_end_and_a_blank_one_is_not_offered() {
        let ctx = egui::Context::default();
        let terminal = scripted(&ctx, "seq 1 2100; printf done; exec cat");
        let mut pty = lock(terminal.backend.as_ref().unwrap());
        let until = Instant::now() + Duration::from_secs(3);
        while !pty.backend.sync().grid.display_iter().map(|cell| cell.c).collect::<String>().contains("done") && Instant::now() < until {
            drop(pty);
            std::thread::sleep(Duration::from_millis(10));
            pty = lock(terminal.backend.as_ref().unwrap());
        }
        let grid = &pty.backend.sync().grid;
        let end = grid.cursor.point;
        let (text, clipped) = picked_text(grid, &SelectionRange::new(Point::new(Line(-(grid.history_size() as i32)), Column(0)), end, false)).unwrap();
        assert!(clipped && text.ends_with("2100\ndone"));
        assert_eq!(text.lines().count(), PICK_LINES);
        let blank = Point::new(end.line, Column(end.column.0 + 2));
        assert_eq!(picked_text(grid, &SelectionRange::new(blank, Point::new(end.line, Column(end.column.0 + 9)), false)), None);
    }

    #[test]
    fn only_a_shell_exit_dismisses_the_terminal() {
        let (tx, events) = channel();
        let mut terminal = Terminal {
            cwd: "/".into(), focused: false, backend: None, events, error: Some("Shell failed to start".into()), started_at: Instant::now(), picked: None, pressing: false,
        };
        assert!(terminal.failed_to_start());
        tx.send((0, PtyEvent::Wakeup)).unwrap();
        assert!(!terminal.exited());
        tx.send((0, PtyEvent::Exit)).unwrap();
        assert!(terminal.exited());
    }

    #[test]
    fn early_nonzero_exit_is_explained_when_pty_exit_arrives() {
        use std::os::unix::process::ExitStatusExt;
        use std::process::ExitStatus;

        let (tx, events) = channel();
        let mut terminal = Terminal { cwd: "/".into(), focused: false, backend: None, events, error: None, started_at: Instant::now(), picked: None, pressing: false };
        tx.send((0, PtyEvent::ChildExit(ExitStatus::from_raw(7 << 8)))).unwrap();
        assert!(!terminal.exited());
        tx.send((0, PtyEvent::Exit)).unwrap();
        assert!(terminal.exited());
        assert!(terminal.startup_error().unwrap().contains("exit status: 7"));
    }
}