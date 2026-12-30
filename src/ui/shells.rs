use super::*;
use crate::terminal::Terminal;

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

    pub(super) fn reap(&mut self, keep: impl Fn(&str) -> bool) -> Option<String> {
        let ready: Vec<(u64, Terminal)> = self.starting.iter()
            .filter_map(|(id, job)| job.lock().unwrap_or_else(|e| e.into_inner()).take().map(|t| (*id, t)))
            .collect();
        for (id, terminal) in ready {
            self.starting.remove(&id);
            self.live.insert(id, terminal);
        }
        let exited: Vec<u64> = self.live.iter_mut().filter_map(|(id, t)| t.exited().then_some(*id)).collect();
        let mut error = None;
        for id in exited {
            error = self.live.remove(&id).and_then(|t| t.startup_error().map(str::to_string)).or(error);
            self.folders.values_mut().for_each(|f| f.remove(id));
        }
        let gone: Vec<String> = self.folders.keys().filter(|path| !keep(path)).cloned().collect();
        for path in gone {
            for id in self.folders.remove(&path).into_iter().flat_map(|f| f.groups).flat_map(|g| g.ids()) {
                self.live.remove(&id);
                self.starting.remove(&id);
            }
        }
        error
    }

    pub(super) fn clear(&mut self) {
        *self = Self::default();
    }

    fn draw(&mut self, ui: &mut Ui, path: &str, split: &Split, rect: egui::Rect, allow_keyboard: bool, divided: bool) {
        match split {
            Split::Two(beside, first, second) => {
                let (a, b) = halves(rect, *beside);
                ui.painter().line_segment(
                    if *beside { [a.right_top(), a.right_bottom()] } else { [a.left_bottom(), a.right_bottom()] },
                    Stroke::new(1.0, p().line),
                );
                self.draw(ui, path, first, a, allow_keyboard, true);
                self.draw(ui, path, second, b, allow_keyboard, true);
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
                let inner = rect.shrink2(egui::vec2(8.0, 6.0));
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

impl App {
    pub(super) fn side_terminal_focused(&self) -> bool {
        !self.page_open() && self.show_changes && self.editor.tab == changes::RightTab::Terminal
            && self.shells.wants_focus && self.shells.shown.0 == self.thread && self.shells.has_shell()
    }

    pub(super) fn terminal_focused(&self) -> bool {
        (!self.page_open() && self.show_terminal && self.terminal.as_ref().is_some_and(|t| t.focused))
            || self.side_terminal_focused()
    }

    pub(super) fn reap_shells(&mut self) {
        if self.core.terminals.has_opened() {
            for terminal in self.core.terminals.take_opened() {
                self.shells.adopt(terminal);
            }
        }
        if self.shells.folders.is_empty() {
            return;
        }
        let error = {
            let st = self.core.lock();
            self.shells.reap(|path| st.projects.iter().any(|p| p.path == path) || st.threads.iter().any(|t| t.cwd.as_deref() == Some(path)) || std::env::var("HOME").is_ok_and(|home| home == path))
        };
        if let Some(error) = error {
            self.toast_as(Tone::Bad, &error);
        }
        if self.shells.wants_focus && !self.shells.has_shell() {
            self.shells.wants_focus = false;
            self.focus_composer = true;
        }
    }

    pub(super) fn terminals_content(&mut self, ui: &mut Ui) {
        if ui.input(|i| i.pointer.any_pressed()) {
            if ui.rect_contains_pointer(ui.max_rect()) {
                self.shells.grab = true;
            } else {
                self.shells.wants_focus = false;
            }
        }
        let Some(path) = self.terminal_path() else {
            self.shells.wants_focus = false;
            ui.vertical_centered(|ui| ui.label(RichText::new("Terminal unavailable until the worktree is ready.").color(p().faint)));
            return;
        };
        let ctx = ui.ctx().clone();
        let keyboard = ctx.memory(|m| m.focused());
        if self.shells.follow((self.thread.clone(), path.clone()), keyboard)
            && let Some(id) = keyboard
            && Some(id) != self.shells.focus_id
        {
            ctx.memory_mut(|m| m.surrender_focus(id));
        }
        if self.shells.wants_focus {
            self.terminal_wants_focus = false;
        }
        if !self.shells.folders.contains_key(&path) {
            let id = self.shells.start(&ctx, &path, &self.core.terminals);
            self.shells.folders.entry(path.clone()).or_default().add(id);
        }
        let (groups, group, active) = self.shells.folders.get(&path).map(|f| (f.groups.clone(), f.group, f.active)).unwrap_or_default();
        let (mut show, mut divide, mut add, mut trash) = (None, None, false, false);
        let shell = std::env::var("SHELL").ok().and_then(|path| path.rsplit('/').next().map(str::to_string)).unwrap_or_else(|| "shell".into());
        Frame::new().inner_margin(Margin::symmetric(12, 4)).show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let mut tool = |ui: &mut Ui, glyph: &str, label: &str, hot: &'static str| {
                        let response = toggle_button(ui, glyph, label, "", false);
                        self.hot.insert(hot, response.rect);
                        response.clicked()
                    };
                    ui.spacing_mut().item_spacing.x = 2.0;
                    if !groups.is_empty() {
                        trash = tool(ui, icon::TRASH, "Kill this terminal", "term-trash");
                        if tool(ui, icon::ROWS, "Split down", "term-split-down") {
                            divide = Some(false);
                        }
                        if tool(ui, icon::COLUMNS, "Split right", "term-split-right") {
                            divide = Some(true);
                        }
                    }
                    add = tool(ui, icon::PLUS, "New terminal", "term-new");
                    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                        egui::ScrollArea::horizontal().id_salt("term-tabs").show(ui, |ui| {
                            ui.horizontal(|ui| {
                                for at in 0..groups.len() {
                                    let name = if at == 0 { shell.clone() } else { format!("{shell} {}", at + 1) };
                                    let tab = ui.selectable_label(at == group, name);
                                    if at == 0 {
                                        self.hot.insert("term-first", tab.rect);
                                    }
                                    if tab.clicked() {
                                        show = Some(at);
                                    }
                                }
                            });
                        });
                    });
                });
            });
        });
        let rect = ui.available_rect_before_wrap();
        ui.painter().rect_filled(rect, 0, p().terminal_bg);
        ui.painter().hline(rect.x_range(), rect.top(), Stroke::new(1.0, p().line));
        let allow_keyboard = self.show_changes && self.palette.is_none() && !self.show_shortcuts;
        match groups.get(group) {
            Some(split) => {
                self.shells.draw(ui, &path, split, rect, allow_keyboard, false);
                ui.allocate_rect(rect, Sense::hover());
            }
            None => {
                ui.vertical_centered(|ui| {
                    ui.add_space((ui.available_height() * 0.3).max(24.0));
                    add |= ui.button("New terminal").clicked();
                });
            }
        }
        if add {
            self.shells.grab = true;
            let id = self.shells.start(&ctx, &path, &self.core.terminals);
            self.shells.folders.entry(path.clone()).or_default().add(id);
        }
        if let Some(beside) = divide {
            self.shells.grab = true;
            let id = self.shells.start(&ctx, &path, &self.core.terminals);
            self.shells.folders.entry(path.clone()).or_default().divide(id, beside);
        }
        if let Some(at) = show
            && let Some(folder) = self.shells.folders.get_mut(&path)
        {
            folder.show_group(at);
            self.shells.grab = true;
        }
        if trash {
            self.shells.kill(&path, active);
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
        assert!(shells.reap(|path| path == "/kept").is_none());
        assert_eq!(shells.starting.keys().collect::<Vec<_>>(), [&1]);
        assert_eq!(shells.folders.keys().collect::<Vec<_>>(), ["/kept"]);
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
