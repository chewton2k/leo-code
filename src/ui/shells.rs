use super::*;
use crate::terminal::{Terminal, Typing};

#[derive(Clone, Debug, PartialEq)]
pub(super) enum Split {
    One(u64),
    Two(bool, Box<Split>, Box<Split>),
}

impl Split {
    fn divide(&mut self, at: u64, new: u64, beside: bool) {
        match self {
            Split::One(id) if *id == at => *self = Split::Two(beside, Box::new(Split::One(at)), Box::new(Split::One(new))),
            Split::One(_) => {}
            Split::Two(_, a, b) => {
                a.divide(at, new, beside);
                b.divide(at, new, beside);
            }
        }
    }

    fn without(self, gone: u64) -> Option<Split> {
        match self {
            Split::One(id) => (id != gone).then_some(Split::One(id)),
            Split::Two(beside, a, b) => match (a.without(gone), b.without(gone)) {
                (Some(a), Some(b)) => Some(Split::Two(beside, Box::new(a), Box::new(b))),
                (a, b) => a.or(b),
            },
        }
    }

    fn ids(&self) -> Vec<u64> {
        match self {
            Split::One(id) => vec![*id],
            Split::Two(_, a, b) => [a.ids(), b.ids()].concat(),
        }
    }
}

#[derive(Default)]
struct Folder {
    groups: Vec<Split>,
    group: usize,
    active: u64,
}

impl Folder {
    fn add(&mut self, id: u64) {
        self.groups.push(Split::One(id));
        self.group = self.groups.len() - 1;
        self.active = id;
    }

    fn divide(&mut self, new: u64, beside: bool) {
        match self.groups.get_mut(self.group) {
            Some(group) => {
                group.divide(self.active, new, beside);
                self.active = new;
            }
            None => self.add(new),
        }
    }

    fn show_group(&mut self, at: usize) {
        self.group = at;
        self.active = self.groups.get(at).and_then(|g| g.ids().first().copied()).unwrap_or(0);
    }

    fn remove(&mut self, id: u64) {
        let Some(at) = self.groups.iter().position(|g| g.ids().contains(&id)) else { return };
        match self.groups.remove(at).without(id) {
            Some(rest) => self.groups.insert(at, rest),
            None if at < self.group || self.group >= self.groups.len() => self.group = self.group.saturating_sub(1),
            None => {}
        }
        if self.active == id || !self.groups.get(self.group).is_some_and(|g| g.ids().contains(&self.active)) {
            self.show_group(self.group);
        }
    }
}

#[derive(Default)]
pub(super) struct Shells {
    folders: HashMap<String, Folder>,
    live: HashMap<u64, Terminal>,
    starting: HashMap<u64, Job<Terminal>>,
    last_id: u64,
    shown: (Option<String>, String),
    focus_id: Option<egui::Id>,
    pub(super) grab: bool,
    pub(super) wants_focus: bool,
}

impl Shells {
    fn start(&mut self, ctx: &egui::Context, path: &str, shared: &std::sync::Arc<crate::terminal::Shared>) -> u64 {
        self.last_id += 1;
        let (id, at, cwd, shared) = (self.last_id, ctx.clone(), path.to_string(), shared.clone());
        self.starting.insert(id, spawn_job(ctx, move || shared.add(Terminal::new(&at, &cwd, id))));
        id
    }

    fn adopt(&mut self, terminal: Terminal) {
        self.last_id += 1;
        let folder = self.folders.entry(terminal.cwd.clone()).or_default();
        if folder.groups.is_empty() {
            folder.add(self.last_id);
        } else {
            folder.groups.push(Split::One(self.last_id));
        }
        self.live.insert(self.last_id, terminal);
    }

    fn follow(&mut self, owner: (Option<String>, String), keyboard: Option<egui::Id>) -> bool {
        if self.shown != owner {
            self.shown = owner;
            self.wants_focus = false;
        } else if keyboard.is_some() && keyboard != self.focus_id {
            self.wants_focus = false;
        }
        let grabbed = std::mem::take(&mut self.grab);
        self.wants_focus |= grabbed;
        grabbed
    }

    fn has_shell(&self) -> bool {
        self.folders.get(&self.shown.1).is_some_and(|f| !f.groups.is_empty())
    }

    fn kill(&mut self, path: &str, id: u64) {
        if let Some(folder) = self.folders.get_mut(path) {
            folder.remove(id);
        }
        self.live.remove(&id);
        self.starting.remove(&id);
    }

    fn discard_folder(&mut self, path: &str) {
        for id in self.folders.remove(path).into_iter().flat_map(|f| f.groups).flat_map(|g| g.ids()) {
            self.live.remove(&id);
            self.starting.remove(&id);
        }
    }

    pub(super) fn discard(&mut self, ids: &HashSet<u64>) {
        for id in ids {
            self.live.remove(id);
            self.starting.remove(id);
            self.folders.values_mut().for_each(|f| f.remove(*id));
        }
        self.wants_focus = false;
    }

    pub(super) fn discard_shown(&mut self) {
        let (_, path) = std::mem::take(&mut self.shown);
        self.discard_folder(&path);
        self.wants_focus = false;
    }

    fn reap(&mut self, keep: impl Fn(&str) -> bool) -> Vec<Terminal> {
        let ready: Vec<(u64, Terminal)> = self.starting.iter()
            .filter_map(|(id, job)| job.lock().unwrap_or_else(|e| e.into_inner()).take().map(|t| (*id, t)))
            .collect();
        for (id, terminal) in ready {
            self.starting.remove(&id);
            self.live.insert(id, terminal);
        }
        let exited: Vec<u64> = self.live.iter_mut().filter_map(|(id, t)| t.exited().then_some(*id)).collect();
        let mut ended = Vec::new();
        for id in exited {
            ended.extend(self.live.remove(&id));
            self.folders.values_mut().for_each(|f| f.remove(id));
        }
        let gone: Vec<String> = self.folders.keys().filter(|path| !keep(path)).cloned().collect();
        for path in gone {
            self.discard_folder(&path);
        }
        ended
    }

    pub(super) fn picking(&mut self) -> impl Iterator<Item = &mut Terminal> {
        self.live.values_mut().filter(|terminal| terminal.picked.is_some())
    }

    pub(super) fn clear(&mut self) {
        *self = Self::default();
    }

    #[allow(clippy::too_many_arguments)]
    fn draw(&mut self, ui: &mut Ui, path: &str, split: &Split, rect: egui::Rect, allow_keyboard: bool, inset: bool, divided: bool) {
        if rect.width() <= 16.0 || rect.height() <= 12.0 {
            return;
        }
        match split {
            Split::Two(beside, first, second) => {
                let (a, b) = halves(rect, *beside);
                ui.painter().line_segment(
                    if *beside { [a.right_top(), a.right_bottom()] } else { [a.left_bottom(), a.right_bottom()] },
                    Stroke::new(1.0, p().line),
                );
                self.draw(ui, path, first, a, allow_keyboard, true, true);
                self.draw(ui, path, second, b, allow_keyboard, true, true);
            }
            Split::One(id) => {
                let Some(folder) = self.folders.get_mut(path) else { return };
                if ui.input(|i| i.pointer.any_pressed()) && ui.rect_contains_pointer(rect) {
                    folder.active = *id;
                }
                let active = folder.active == *id;
                if divided && active {
                    ui.painter().hline(rect.x_range(), rect.top() + 1.0, Stroke::new(2.0, p().muted));
                }
                let inner = if inset { rect.shrink2(egui::vec2(8.0, 6.0)) } else { rect };
                let mut pane = ui.new_child(egui::UiBuilder::new().id_salt(("shell", *id)).max_rect(inner));
                pane.set_clip_rect(inner.intersect(ui.clip_rect()));
                match self.live.get_mut(id) {
                    Some(terminal) => {
                        terminal.focused = active && self.wants_focus;
                        if let Some(focused) = terminal.show(&mut pane, allow_keyboard) {
                            self.focus_id = Some(focused);
                        }
                    }
                    None => {
                        pane.label(RichText::new("Starting shell…").color(p().faint));
                    }
                }
            }
        }
    }
}

fn halves(rect: egui::Rect, beside: bool) -> (egui::Rect, egui::Rect) {
    // shortcut: panes split evenly; add a drag handle if people want uneven ones.
    if beside {
        (rect.with_max_x(rect.center().x), rect.with_min_x(rect.center().x + 1.0))
    } else {
        (rect.with_max_y(rect.center().y), rect.with_min_y(rect.center().y + 1.0))
    }
}

fn closing_terminal(trash: &egui::Response, shells: &Shells, path: &str, active: u64, hot: &mut HashMap<&'static str, egui::Rect>) -> Option<(String, u64)> {
    let busy = trash.clicked().then(|| shells.live.get(&active).and_then(Terminal::busy_with));
    if busy == Some(None) {
        return Some((path.into(), active));
    }
    let popup = egui::Popup::from_response(trash)
        .open_memory(busy.is_some().then_some(egui::SetOpenCommand::Bool(true)))
        .frame(Frame::popup(&trash.ctx.global_style()).inner_margin(14))
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside);
    let id = popup.get_id();
    if let Some(Some(command)) = busy {
        trash.ctx.data_mut(|d| d.insert_temp(id, (path.to_string(), active, command)));
    }
    let mut closed = None;
    popup.show(|ui| {
        let Some((path, shell, command)) = ui.data(|d| d.get_temp::<(String, u64, String)>(id)) else { return };
        ui.set_width(244.0);
        ui.spacing_mut().item_spacing.y = 6.0;
        ui.label(RichText::new("Close this terminal?").font(medium(14.0)).color(p().text));
        ui.add(egui::Label::new(RichText::new(format!("{command} is still running and will stop.")).size(12.5).color(p().muted)).wrap());
        ui.add_space(4.0);
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let close = ui.add(egui::Button::new(RichText::new("Close").font(medium(13.0)).color(p().page)).fill(p().danger).stroke(Stroke::NONE).corner_radius(8).min_size(egui::vec2(0.0, 28.0)));
            hot.insert("term-close-confirm", close.rect);
            if close.clicked() {
                closed = Some((path, shell));
            }
            if ui.add(egui::Button::new(RichText::new("Cancel").font(medium(13.0)).color(p().text)).corner_radius(8).min_size(egui::vec2(0.0, 28.0))).clicked() || closed.is_some() {
                egui::Popup::close_id(ui.ctx(), id);
            }
        });
    });
    closed
}

pub(super) struct Typed {
    path: String,
    text: String,
    at: Instant,
    fresh: bool,
}

const TYPE_WAIT: Duration = Duration::from_secs(15);

fn home() -> String {
    std::env::var("HOME").ok().filter(|home| !home.is_empty()).unwrap_or_else(|| "/".into())
}

impl App {
    pub(super) fn terminal_path(&self) -> Option<String> {
        if self.project.is_some() || self.thread.is_some() {
            self.work_dir()
        } else {
            Some(home())
        }
    }

    pub(super) fn open_terminal_drawer(&mut self) {
        self.show_terminal = true;
        self.drawer_shells.grab = true;
        self.shells.wants_focus = false;
        if let Some(path) = self.terminal_path()
            && let Some(folder) = self.drawer_shells.folders.get(&path)
        {
            let active = folder.active;
            if self.drawer_shells.live.get(&active).is_some_and(Terminal::failed_to_start) {
                self.drawer_shells.kill(&path, active);
            }
            if self.drawer_shells.folders[&path].groups.is_empty() {
                self.drawer_shells.discard_folder(&path);
            }
        }
    }

    pub(super) fn type_in_terminal(&mut self, text: String) {
        if let Some(path) = self.terminal_path() {
            self.open_terminal_drawer();
            self.terminal_text = Some(Typed { path, text, at: Instant::now(), fresh: false });
        }
    }

    pub(super) fn hide_terminal_drawer(&mut self) {
        self.show_terminal = false;
        self.terminal_text = None;
        self.drawer_shells.wants_focus = false;
        self.drawer_shells.grab = false;
        self.focus_composer = true;
    }

    pub(super) fn side_terminal_focused(&self) -> bool {
        !self.page_open() && self.show_changes && self.editor.tab == changes::RightTab::Terminal
            && self.shells.wants_focus && self.shells.shown.0 == self.thread && self.shells.has_shell()
    }

    pub(super) fn terminal_focused(&self) -> bool {
        (!self.page_open() && !self.remote_open() && self.show_terminal && self.drawer_shells.wants_focus
            && self.drawer_shells.shown.0 == self.thread && self.drawer_shells.has_shell())
            || self.side_terminal_focused()
    }

    pub(super) fn reap_shells(&mut self) {
        if self.core.terminals.has_opened() {
            for terminal in self.core.terminals.take_opened() {
                self.shells.adopt(terminal);
            }
        }
        if self.shells.folders.is_empty() && self.drawer_shells.folders.is_empty() && self.auth_shells.is_empty() {
            return;
        }
        let (side_exits, drawer_exits) = {
            let home = home();
            let st = self.core.lock();
            let keep = |path: &str| path == home || st.projects.iter().any(|p| p.path == path)
                || st.threads.iter().any(|t| t.cwd.as_deref() == Some(path));
            (self.shells.reap(keep), self.drawer_shells.reap(keep))
        };
        if let Some(error) = side_exits.iter().rev().find_map(Terminal::startup_error) {
            self.toast_as(Tone::Bad, error);
        }
        for terminal in drawer_exits {
            let empty = self.drawer_shells.folders.get(&terminal.cwd).is_some_and(|f| f.groups.is_empty());
            if empty {
                self.drawer_shells.discard_folder(&terminal.cwd);
            }
            if self.show_terminal && self.terminal_path().as_ref() == Some(&terminal.cwd) {
                if let Some(error) = terminal.startup_error() {
                    self.toast_as(Tone::Bad, error);
                }
                if empty {
                    if self.terminal_cmd.take().is_some() && terminal.startup_error().is_none() {
                        self.toast_as(Tone::Bad, "The shell exited before running the command. Try again.");
                    }
                    self.recheck_on_terminal_exit = false;
                    self.hide_terminal_drawer();
                }
            }
        }
        let watching = self.auth_shells.len();
        self.auth_shells.retain(|id| self.drawer_shells.live.contains_key(id));
        self.recheck_providers_due |= self.auth_shells.len() != watching;
        if self.shells.wants_focus && !self.shells.has_shell() {
            self.shells.wants_focus = false;
            self.focus_composer = true;
        }
    }

    pub(super) fn terminals_content(&mut self, ui: &mut Ui) {
        let path = self.terminal_path();
        self.show_shells(ui, path.as_deref(), false);
    }

    pub(super) fn show_shells(&mut self, ui: &mut Ui, path: Option<&str>, drawer: bool) {
        let open = if drawer { self.show_terminal } else { self.show_changes };
        let (shells, other) = if drawer { (&mut self.drawer_shells, &mut self.shells) } else { (&mut self.shells, &mut self.drawer_shells) };
        if open && ui.input(|i| i.pointer.any_pressed()) {
            if ui.rect_contains_pointer(ui.max_rect()) {
                shells.grab = true;
            } else {
                shells.wants_focus = false;
            }
        }
        if path.is_none() {
            shells.wants_focus = false;
            if !drawer {
                ui.vertical_centered(|ui| ui.label(RichText::new("Terminal unavailable until the worktree is ready.").color(p().faint)));
                return;
            }
        }
        let ctx = ui.ctx().clone();
        let keyboard = ctx.memory(|m| m.focused());
        if let Some(path) = path.filter(|_| open) {
            if shells.follow((self.thread.clone(), path.to_owned()), keyboard)
                && let Some(id) = keyboard
                && Some(id) != shells.focus_id
            {
                ctx.memory_mut(|m| m.surrender_focus(id));
            }
            if shells.wants_focus {
                other.wants_focus = false;
            }
            if !shells.folders.contains_key(path) {
                let id = shells.start(&ctx, path, &self.core.terminals);
                shells.folders.entry(path.to_owned()).or_default().add(id);
            }
        }
        let (groups, group, active) = path.and_then(|path| shells.folders.get(path)).map(|f| (f.groups.clone(), f.group, f.active)).unwrap_or_default();
        let (mut show, mut divide, mut add, mut trash, mut close, mut first) = (None, None, false, None, false, None);
        let shell = std::env::var("SHELL").ok().and_then(|path| path.rsplit('/').next().map(str::to_string)).unwrap_or_else(|| "shell".into());
        let margin = if drawer { Margin::ZERO } else { Margin::symmetric(12, 4) };
        Frame::new().inner_margin(margin).show(ui, |ui| {
            let compact = drawer && path.is_some() && ui.available_width() < 190.0;
            let folder_label = |ui: &mut Ui| {
                if let Some(path) = path {
                    let short = tilde(path, &std::env::var("HOME").unwrap_or_default());
                    ui.add(egui::Label::new(RichText::new(short).size(12.0).color(p().faint)).truncate().show_tooltip_when_elided(false))
                        .on_hover_text(path);
                }
            };
            ui.horizontal(|ui| {
                ui.with_layout(Layout::right_to_left(Align::Center).with_main_wrap(compact), |ui| {
                    let mut button = |ui: &mut Ui, glyph: &str, label: &str, hot: [&'static str; 2]| {
                        let response = toggle_button(ui, glyph, label, "", false);
                        self.hot.insert(hot[usize::from(drawer)], response.rect);
                        response
                    };
                    ui.spacing_mut().item_spacing.x = 2.0;
                    if drawer {
                        ui.spacing_mut().button_padding.x = 5.0;
                        close = button(ui, icon::X, "Hide terminal drawer", ["", "drawer-term-hide"]).clicked();
                    }
                    if !groups.is_empty() {
                        trash = Some(button(ui, icon::TRASH, "Close this terminal", ["term-trash", "drawer-term-trash"]));
                        if button(ui, icon::ROWS, "Split down", ["term-split-down", "drawer-term-split-down"]).clicked() {
                            divide = Some(false);
                        }
                        if button(ui, icon::COLUMNS, "Split right", ["term-split-right", "drawer-term-split-right"]).clicked() {
                            divide = Some(true);
                        }
                    }
                    if !drawer || compact {
                        add = button(ui, icon::PLUS, "New terminal", ["term-new", "drawer-term-new"]).clicked();
                    }
                    if compact {
                        ui.end_row();
                    }
                    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                        if !groups.is_empty() {
                            let mut strip = ui.available_width();
                            if drawer && !compact {
                                let after_add = (strip - 44.0).max(1.0);
                                let path_space = (strip * 0.4).min(240.0).min((after_add - 80.0).max(0.0));
                                strip = after_add - path_space;
                            }
                            egui::ScrollArea::horizontal().id_salt("term-tabs").max_width(strip).min_scrolled_width(0.0).show(ui, |ui| {
                                for at in 0..groups.len() {
                                    let name = if at == 0 { shell.clone() } else { format!("{shell} {}", at + 1) };
                                    let selected = at == group;
                                    let tab = if drawer && selected {
                                        ui.selectable_label(true, (ico(icon::TERMINAL_WINDOW).color(p().muted), name))
                                    } else {
                                        ui.selectable_label(selected, name)
                                    };
                                    if at == 0 {
                                        first = Some(tab.rect);
                                    }
                                    if drawer && selected {
                                        let id = ui.id().with("selected");
                                        let shown = (egui::Id::new(path), group, groups.len(), strip.round() as i32);
                                        if ui.data(|data| data.get_temp::<(egui::Id, usize, usize, i32)>(id)) != Some(shown) {
                                            ui.data_mut(|data| data.insert_temp(id, shown));
                                            tab.scroll_to_me(None);
                                        }
                                    }
                                    if tab.clicked() {
                                        show = Some(at);
                                    }
                                }
                            });
                        }
                        if drawer && !compact && path.is_some() {
                            add = button(ui, icon::PLUS, "New terminal", ["term-new", "drawer-term-new"]).clicked();
                            ui.add_space(8.0);
                            folder_label(ui);
                        }
                    });
                });
            });
            if compact {
                folder_label(ui);
            }
        });
        if let Some(rect) = first {
            self.hot.insert(if drawer { "drawer-term-first" } else { "term-first" }, rect);
        }
        let Some(path) = path else {
            ui.label(RichText::new("Terminal unavailable until the worktree is ready.").color(p().faint));
            if close {
                self.hide_terminal_drawer();
            }
            return;
        };
        let mut command_failed = false;
        if drawer && open && !close
            && let Some(terminal) = shells.live.get_mut(&active)
            && let Some(command) = self.terminal_cmd.take()
        {
            let recheck = std::mem::take(&mut self.recheck_on_terminal_exit);
            if terminal.failed_to_start() {
                command_failed = true;
            } else {
                terminal.run(&command);
                if recheck {
                    self.auth_shells.insert(active);
                }
            }
        }
        let mut copied = None;
        if drawer && open && !close && let Some(typed) = &mut self.terminal_text {
            let late = typed.at.elapsed() > TYPE_WAIT;
            let state = shells.live.get(&active).map_or(Typing::Starting, |terminal| if typed.path == path { terminal.type_in(&typed.text) } else { Typing::Failed });
            match state {
                Typing::Done => self.terminal_text = None,
                Typing::Starting if !late => ctx.request_repaint_after(Duration::from_millis(100)),
                Typing::Busy if !typed.fresh => (typed.fresh, add) = (true, true),
                Typing::RunsLines => copied = Some("Copied. This shell would run each line as it is pasted."),
                Typing::Busy => copied = Some("Copied. The new terminal is busy."),
                Typing::Starting | Typing::Failed => copied = Some("Copied. The terminal did not open."),
            }
        }
        let rect = ui.available_rect_before_wrap();
        if !drawer {
            ui.painter().rect_filled(rect, 0, p().terminal_bg);
            ui.painter().hline(rect.x_range(), rect.top(), Stroke::new(1.0, p().line));
        }
        let allow_keyboard = open && !close && self.palette.is_none() && !self.show_shortcuts;
        match groups.get(group) {
            Some(split) => {
                shells.draw(ui, path, split, rect, allow_keyboard, !drawer, false);
                ui.allocate_rect(rect, Sense::hover());
            }
            None => {
                ui.vertical_centered(|ui| {
                    ui.add_space((ui.available_height() * 0.3).max(24.0));
                    add |= ui.button("New terminal").clicked();
                });
            }
        }
        if open && !close {
            if add || divide.is_some() {
                shells.grab = true;
                let id = shells.start(&ctx, path, &self.core.terminals);
                let folder = shells.folders.entry(path.to_owned()).or_default();
                if let Some(beside) = divide {
                    folder.divide(id, beside);
                } else {
                    folder.add(id);
                }
            }
            if let Some(at) = show && let Some(folder) = shells.folders.get_mut(path) {
                folder.show_group(at);
                shells.grab = true;
            }
            if let Some((path, id)) = trash.and_then(|trash| closing_terminal(&trash, shells, path, active, &mut self.hot)) {
                shells.kill(&path, id);
                if drawer && !shells.has_shell() {
                    shells.wants_focus = false;
                    self.focus_composer = true;
                }
            }
        }
        if close {
            self.hide_terminal_drawer();
        }
        if let Some(words) = copied
            && let Some(typed) = self.terminal_text.take()
        {
            ctx.copy_text(typed.text);
            self.toast(words);
        }
        if command_failed {
            self.toast_as(Tone::Bad, "The shell could not start. Try the command again after reopening Terminal.");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_shell_opened_from_a_phone_joins_its_folder_without_taking_over() {
        let ctx = egui::Context::default();
        let mut shells = Shells::default();
        shells.adopt(crate::terminal::scripted(&ctx, "exec cat"));
        assert_eq!((shells.folders["/"].group, shells.folders["/"].active), (0, 1));
        shells.adopt(crate::terminal::scripted(&ctx, "exec cat"));
        let folder = &shells.folders["/"];
        assert_eq!((folder.groups.len(), folder.group, folder.active, shells.live.len()), (2, 0, 1, 2));
    }

    #[test]
    fn side_terminals_give_up_the_keyboard_on_a_thread_switch_or_another_field() {
        let owner = |thread: &str| (Some(thread.to_string()), "/project".to_string());
        let mut shells = Shells { grab: true, ..Default::default() };
        assert!(shells.follow(owner("a"), None) && shells.wants_focus);
        shells.follow(owner("a"), None);
        assert!(shells.wants_focus);
        shells.follow(owner("b"), None);
        assert!(!shells.wants_focus);
        shells.grab = true;
        shells.follow(owner("b"), None);
        shells.follow(owner("b"), Some(egui::Id::new("composer")));
        assert!(!shells.wants_focus);
    }

    #[test]
    fn shells_of_a_removed_folder_and_killed_shells_are_dropped_even_while_starting() {
        let mut shells = Shells::default();
        for (id, path) in [(1, "/kept"), (2, "/kept"), (3, "/gone")] {
            shells.folders.entry(path.to_string()).or_default().add(id);
            shells.starting.insert(id, Job::default());
        }
        shells.kill("/kept", 2);
        assert!(shells.reap(|path| path == "/kept").is_empty());
        assert_eq!(shells.starting.keys().collect::<Vec<_>>(), [&1]);
        assert_eq!(shells.folders.keys().collect::<Vec<_>>(), ["/kept"]);
    }

    #[test]
    fn narrow_drawer_can_hide_without_killing_its_shell_and_trash_leaves_the_side_shell_running() {
        let dir = crate::core::tests::TestDir::new();
        let store = crate::store::Store::open(dir.0.clone());
        let lock = store.lock().unwrap();
        let mut app = App::new(Core::new(store, || {}), lock, Default::default());
        let ctx = egui::Context::default();
        crate::theme::install(&ctx);
        ctx.all_styles_mut(|style| style.animation_time = 0.0);
        let path = format!("{}/{}", home(), "a-long-worktree-directory/".repeat(8));
        app.project = Some(app.core.open_project(&path));
        let shared = app.core.terminals.clone();
        let mut drawer_shell = crate::terminal::scripted(&ctx, "exec cat");
        drawer_shell.cwd = path.clone();
        app.drawer_shells.adopt(shared.add(drawer_shell));
        let drawer_id = shared.list()[0].0;
        let mut side_shell = crate::terminal::scripted(&ctx, "exec cat");
        side_shell.cwd = path;
        app.shells.adopt(shared.add(side_shell));
        let side_shell = shared.list()[1].clone();
        app.open_terminal_drawer();

        let wide = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(320.0, 360.0));
        let narrow = wide.with_max_x(160.0);
        let frame = |app: &mut App, screen, events| {
            let _ = ctx.run_ui(egui::RawInput { screen_rect: Some(screen), events, ..Default::default() }, |ui| {
                app.terminal_drawer(ui);
            });
        };
        let click = |app: &mut App, target| {
            let pos = app.hot[target].center();
            for pressed in [true, false] {
                let button = egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
                frame(app, wide, vec![egui::Event::PointerMoved(pos), button]);
            }
        };
        for screen in [narrow, wide] {
            frame(&mut app, screen, vec![]);
            for key in ["drawer-term-new", "drawer-term-split-right", "drawer-term-split-down", "drawer-term-trash", "drawer-term-hide"] {
                assert!(screen.contains_rect(app.hot[key]), "{key} clipped at {} points", screen.width());
            }
        }
        click(&mut app, "drawer-term-hide");
        assert!(!app.show_terminal);
        assert_eq!(shared.list()[0].0, drawer_id);

        app.open_terminal_drawer();
        frame(&mut app, wide, vec![]);
        click(&mut app, "drawer-term-trash");
        assert!(app.show_terminal);
        assert_eq!(shared.list(), [side_shell]);
    }

    #[test]
    fn closing_a_terminal_asks_only_while_something_runs_in_it() {
        let dir = crate::core::tests::TestDir::new();
        let store = crate::store::Store::open(dir.0.clone());
        let lock = store.lock().unwrap();
        let mut app = App::new(Core::new(store, || {}), lock, Default::default());
        let ctx = egui::Context::default();
        crate::theme::install(&ctx);
        ctx.all_styles_mut(|style| style.animation_time = 0.0);
        app.project = Some(app.core.open_project("/"));
        let shared = app.core.terminals.clone();
        app.drawer_shells.adopt(shared.add(crate::terminal::scripted(&ctx, "set -m; sleep 47; exec cat")));
        app.open_terminal_drawer();
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(640.0, 360.0));
        let frame = |app: &mut App, events| {
            let _ = ctx.run_ui(egui::RawInput { screen_rect: Some(screen), events, ..Default::default() }, |ui| app.terminal_drawer(ui));
        };
        let click = |app: &mut App, target| {
            let pos = app.hot[target].center();
            for pressed in [true, false] {
                let button = egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
                frame(app, vec![egui::Event::PointerMoved(pos), button]);
            }
            frame(app, vec![]);
        };
        let busy = |app: &App| app.drawer_shells.live.values().next().and_then(Terminal::busy_with);
        let until = Instant::now() + Duration::from_secs(5);
        while busy(&app).as_deref() != Some("sleep 47") {
            assert!(Instant::now() < until, "saw {:?}", busy(&app));
            std::thread::sleep(Duration::from_millis(20));
        }
        frame(&mut app, vec![]);
        click(&mut app, "drawer-term-trash");
        assert_eq!(shared.list().len(), 1, "it asks first");
        assert!(screen.contains_rect(app.hot["term-close-confirm"]));
        click(&mut app, "term-close-confirm");
        assert!(shared.list().is_empty());
        assert!(!egui::Popup::is_any_open(&ctx));
    }

    #[test]
    fn a_command_from_a_reply_goes_to_a_new_tab_when_the_shell_is_taken() {
        let dir = crate::core::tests::TestDir::new();
        let store = crate::store::Store::open(dir.0.clone());
        let lock = store.lock().unwrap();
        let mut app = App::new(Core::new(store, || {}), lock, Default::default());
        let ctx = egui::Context::default();
        crate::theme::install(&ctx);
        app.project = Some(app.core.open_project("/"));
        app.drawer_shells.adopt(crate::terminal::scripted(&ctx, "printf '\\033[?2004h'; exec cat"));
        app.type_in_terminal("ls".into());
        let frame = |app: &mut App| {
            let _ = ctx.run_ui(Default::default(), |ui| app.terminal_drawer(ui));
        };
        let until = Instant::now() + Duration::from_secs(5);
        while app.terminal_text.is_some() && Instant::now() < until {
            frame(&mut app);
            std::thread::sleep(Duration::from_millis(20));
        }
        assert_eq!((app.terminal_text.is_none(), app.drawer_shells.folders["/"].groups.len()), (true, 1));
        app.type_in_terminal("pwd".into());
        frame(&mut app);
        assert!(app.terminal_text.as_ref().is_some_and(|typed| typed.fresh), "the first one still holds ls");
        assert_eq!(app.drawer_shells.folders["/"].groups.len(), 2);
        app.hide_terminal_drawer();
        assert!(app.terminal_text.is_none(), "a closed drawer types nothing later");
    }

    #[test]
    fn splitting_and_trashing_keep_the_focus_on_a_pane_that_exists() {
        let mut folder = Folder::default();
        folder.add(1);
        folder.divide(2, true);
        folder.divide(3, false);
        assert_eq!(folder.groups[0].ids(), [1, 2, 3]);
        assert_eq!(folder.active, 3);
        folder.remove(3);
        assert_eq!((folder.groups[0].ids(), folder.active), (vec![1, 2], 1));
        folder.add(4);
        folder.show_group(0);
        folder.remove(4);
        assert_eq!((folder.groups.len(), folder.group, folder.active), (1, 0, 1));
        folder.add(5);
        folder.remove(1);
        folder.remove(2);
        assert_eq!((folder.group, folder.active), (0, 5));
        folder.remove(5);
        assert!(folder.groups.is_empty());
        folder.divide(6, true);
        assert_eq!((folder.groups[0].clone(), folder.active), (Split::One(6), 6));
    }
}
