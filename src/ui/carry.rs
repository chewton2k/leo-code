use super::sidebar::{SidebarList, arrange};
use super::*;
use egui::{DragAndDrop, Rect};
use std::path::Path;

#[derive(Clone, Debug, PartialEq)]
pub(super) enum Held {
    Project(String),
    Folder(String),
    Thread(String),
}

impl Held {
    fn id(&self) -> &str {
        match self {
            Self::Project(id) | Self::Folder(id) | Self::Thread(id) => id,
        }
    }
}

#[derive(Clone, Debug)]
pub(super) struct Slot {
    pub(super) held: Held,
    pub(super) within: String,
    pub(super) rect: Rect,
    pub(super) head: Rect,
}

#[derive(Clone, Debug, PartialEq)]
struct Landing {
    slot: usize,
    way: Way,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Way {
    Before,
    After,
    Into,
}

const JOIN: f32 = 0.25;
const REST: &str = "bar-rest";
const REST_FOR: f64 = 0.5;

#[derive(Clone)]
struct Rest {
    over: String,
    at: egui::Pos2,
    since: f64,
    done: bool,
}

#[derive(Default)]
pub(super) struct FolderDrag {
    paths: Vec<PathBuf>,
    folders: bool,
    check: Option<Job<bool>>,
}

pub(super) struct MoveAsk {
    thread: String,
    project: String,
    at: egui::Pos2,
    shown: bool,
}

fn rested(ctx: &egui::Context, over: Option<&str>, at: egui::Pos2) -> bool {
    let (id, now) = (egui::Id::new(REST), ctx.input(|i| i.time));
    let Some(over) = over else {
        ctx.data_mut(|d| d.remove::<Rest>(id));
        return false;
    };
    let mut rest = ctx.data(|d| d.get_temp::<Rest>(id)).filter(|r| r.over == over).unwrap_or(Rest { over: over.into(), at, since: now, done: false });
    if !rest.done && rest.at.distance(at) > 4.0 {
        (rest.at, rest.since) = (at, now);
    }
    rest.done |= now - rest.since >= REST_FOR;
    let done = rest.done;
    if !done {
        ctx.request_repaint_after(Duration::from_secs_f64(REST_FOR - (now - rest.since)));
    }
    ctx.data_mut(|d| d.insert_temp(id, rest));
    done
}

fn over(slots: &[Slot], at: egui::Pos2, bar: bool) -> Option<&Slot> {
    let projects = slots.iter().filter(|s| matches!(s.held, Held::Project(_)));
    projects.filter(|s| s.rect.y_range().contains(at.y) && (!bar || s.rect.contains(at))).min_by(|a, b| a.rect.height().total_cmp(&b.rect.height()))
}

fn level<'a>(slots: &'a [Slot], within: &'a str, project: bool) -> impl Iterator<Item = (usize, &'a Slot)> {
    slots.iter().enumerate().filter(move |(_, s)| s.within == within && matches!(s.held, Held::Project(_)) == project)
}

fn landing(slots: &[Slot], held: &Held, y: f32, joins: bool, leaves: bool) -> Option<Landing> {
    let from = slots.iter().find(|s| s.held == *held)?;
    let project = matches!(held, Held::Project(_));
    let beside = |slot: usize| Landing { slot, way: if y < slots[slot].rect.center().y { Way::Before } else { Way::After } };
    if project && joins
        && let Some((slot, _)) = level(slots, &from.within, project).find(|(_, s)| s.held != *held && s.head.shrink2(egui::vec2(0.0, s.head.height() * JOIN)).y_range().contains(y))
    {
        return Some(Landing { slot, way: Way::Into });
    }
    let near = |s: &Slot| (s.rect.top() - y).max(y - s.rect.bottom()).max(0.0);
    if let Some((slot, s)) = level(slots, &from.within, project).min_by(|a, b| near(a.1).total_cmp(&near(b.1)))
        && (from.within.is_empty() || !project || near(s) <= 4.0)
    {
        return (s.held != *held && (project || near(s) <= 8.0)).then(|| beside(slot));
    }
    let (slot, s) = level(slots, "", true).filter(|_| leaves).min_by(|a, b| near(a.1).total_cmp(&near(b.1)))?;
    let own = s.held.id() == from.within;
    (!own || near(s) > 0.0 || y < s.head.center().y).then(|| if own && y < s.head.center().y { Landing { slot, way: Way::Before } } else { beside(slot) })
}

struct Filing<'a> {
    folder: Option<&'a str>,
    head: Rect,
    hint: String,
}

fn filing<'a>(slots: &'a [Slot], list: &SidebarList, thread: &str, at: egui::Pos2) -> Option<Filing<'a>> {
    let t = list.get(thread).filter(|t| !t.pinned)?;
    let project = over(slots, at, false).filter(|s| s.held.id() == t.project)?;
    let own = list.home(t);
    let under = slots.iter().find(|s| matches!(s.held, Held::Folder(_)) && s.rect.y_range().expand(2.0).contains(at.y));
    if let Some(slot) = under {
        let folder = list.folders.iter().find(|f| f.id == slot.held.id() && own.is_none_or(|own| own.id != f.id))?;
        return Some(Filing { folder: Some(slot.held.id()), head: slot.head, hint: format!("Add to {}", folder.name) });
    }
    let pinned = format!("{}/true", t.project);
    let own = own.filter(|_| !slots.iter().any(|s| s.within == pinned && s.rect.y_range().contains(at.y)))?;
    Some(Filing { folder: None, head: project.head, hint: format!("Take out of {}", own.name) })
}

fn outline(painter: &egui::Painter, head: Rect) {
    painter.rect_filled(head, 8, p().wash);
    painter.rect_stroke(head, 8, Stroke::new(1.5, p().text), egui::StrokeKind::Inside);
}

fn folder_spot(slots: &[Slot], y: f32) -> Option<(usize, bool)> {
    let before = level(slots, "", true).find(|(_, s)| y < s.rect.top() + (s.rect.height() / 2.0).min(60.0));
    before.map(|(at, _)| (at, false)).or_else(|| level(slots, "", true).last().map(|(at, _)| (at, true)))
}

fn scroll_near_edge(ui: &Ui, clip: Rect, y: f32) {
    let edge = 28.0;
    let pull = if y < clip.top() + edge { 1.0 } else if y > clip.bottom() - edge { -1.0 } else { 0.0 };
    if pull != 0.0 {
        ui.scroll_with_delta(egui::vec2(0.0, pull * 6.0));
        ui.ctx().request_repaint();
    }
}

impl App {
    pub(super) fn drop_folders(&mut self, ui: &mut Ui, slots: &[Slot], list: &SidebarList, collapsed: &mut HashSet<String>) {
        let (hovered, dropped): (Vec<PathBuf>, Vec<PathBuf>) = ui.input(|i| {
            (i.raw.hovered_files.iter().filter_map(|f| f.path.clone()).collect(), i.raw.dropped_files.iter().filter_map(|f| f.path.clone()).collect())
        });
        if hovered.is_empty() && dropped.is_empty() {
            self.folder_drag = Default::default();
            return;
        }
        if !hovered.is_empty() {
            if self.folder_drag.paths != hovered {
                let paths = hovered.clone();
                let check = spawn_job(ui.ctx(), move || paths.iter().all(|path| path.is_dir()));
                self.folder_drag = FolderDrag { paths: hovered, folders: false, check: Some(check) };
            }
            ui.ctx().request_repaint_after(Duration::from_millis(50));
        }
        if let Some(folders) = self.folder_drag.check.as_ref().and_then(details::take) {
            (self.folder_drag.folders, self.folder_drag.check) = (folders, None);
        }
        let paths = &self.folder_drag.paths;
        if !self.folder_drag.folders || !dropped.is_empty() && dropped != *paths || ui.memory(|m| m.top_modal_layer().is_some()) {
            return;
        }
        let zoom = ui.ctx().zoom_factor();
        let mouse = crate::mac::mouse_in_window().map(|(x, y)| egui::pos2(x / zoom, y / zoom));
        let Some(at) = mouse.or_else(|| ui.input(|i| i.pointer.latest_pos())).filter(|at| at.x >= 0.0 && at.y >= 0.0 && at.x < ui.max_rect().right() + 8.0) else { return };
        let clip = ui.clip_rect();
        let listed = |path: &PathBuf| list.projects.iter().find(|p| !p.archived && Path::new(&p.path) == path.as_path());
        let own = match &paths[..] {
            [path] => listed(path).and_then(|p| slots.iter().find(|s| s.held == Held::Project(p.id.clone()))),
            _ => None,
        };
        let spot = folder_spot(slots, at.y);
        if let Some(own) = own {
            outline(ui.painter(), own.head);
        } else {
            let (x, y) = match spot {
                Some((at, after)) => (slots[at].rect.x_range(), if after { slots[at].rect.bottom() + 2.0 } else { slots[at].rect.top() - 2.0 }),
                None => (ui.max_rect().x_range(), ui.min_rect().bottom()),
            };
            let y = motion_to(ui.ctx(), egui::Id::new(("folder-line", paths)), y.clamp(clip.top() + 4.0, (clip.bottom() - 4.0).max(clip.top() + 4.0)), 30.0);
            ui.painter().hline(x.shrink(4.0), y, Stroke::new(2.0, p().text));
            ui.painter().circle_filled(egui::pos2(x.min + 4.0, y), 4.0, p().text);
        }
        scroll_near_edge(ui, clip, at.y);
        if dropped.is_empty() {
            ui.input_mut(|i| i.raw.hovered_files.clear());
            return;
        }
        ui.input_mut(|i| i.raw.dropped_files.clear());
        self.folder_drag = Default::default();
        if let Some(id) = self.open_dropped(&dropped, spot.map(|(at, after)| (slots[at].held.id().to_string(), after))) {
            collapsed.remove(list.main_of(&id));
            collapsed.remove(&id);
        }
    }

    pub(super) fn holding(ctx: &egui::Context, held: &Held) -> bool {
        DragAndDrop::payload::<Held>(ctx).is_some_and(|now| *now == *held)
    }

    pub(super) fn hold(&mut self, resp: &egui::Response, held: Held) {
        if resp.interact(Sense::drag()).drag_started_by(egui::PointerButton::Primary) {
            DragAndDrop::set_payload(&resp.ctx, held);
        }
    }

    pub(super) fn drop_held(&mut self, ui: &mut Ui, slots: &[Slot], list: &SidebarList, collapsed: &mut HashSet<String>, bar: bool) {
        let Some(held) = DragAndDrop::payload::<Held>(ui.ctx()) else { return };
        let Some(at) = ui.input(|i| i.pointer.interact_pos()) else { return };
        let edge = if bar { ui.max_rect().right() + 6.0 } else { ui.max_rect().left() - 6.0 };
        if (at.x < edge) != bar {
            if bar {
                ui.data_mut(|d| d.remove::<Rest>(egui::Id::new(REST)));
            }
            return;
        }
        let project = |id: &str| list.projects.iter().find(|p| p.id == id);
        let (joins, leaves) = match &*held {
            Held::Project(id) => {
                let st = self.core.lock();
                st.project(id).map_or((false, false), |p| (!p.holds_repos && p.parent.is_none(), st.may_leave(p)))
            }
            Held::Folder(_) | Held::Thread(_) => (false, false),
        };
        let clip = ui.clip_rect();
        scroll_near_edge(ui, clip, at.y);
        if let Held::Thread(id) = &*held
            && !bar && clip.contains(at)
            && let Some(Filing { folder, head, hint }) = filing(slots, list, id, at)
        {
            outline(ui.painter(), head);
            self.held_card(ui.ctx(), &held, list, at, Some(hint));
            if ui.input(|i| i.pointer.any_released()) {
                DragAndDrop::clear_payload(ui.ctx());
                if let Some(t) = list.get(id) {
                    self.file_thread(t, folder);
                }
            }
            return;
        }
        let home = match &*held {
            Held::Project(_) => None,
            Held::Folder(id) => list.folders.iter().find(|f| f.id == *id).map(|f| (&f.project, "Folders stay in their project", "")),
            Held::Thread(id) => list.get(id).map(|t| (&t.project, "Threads stay in their project", ". Right-click to move one.")),
        };
        if let Some((home, stays, how)) = home
            && (bar || clip.contains(at))
            && over(slots, at, bar).is_some_and(|target| target.held.id() != home)
        {
            self.held_card(ui.ctx(), &held, list, at, Some(stays.into()));
            if ui.input(|i| i.pointer.any_released()) {
                DragAndDrop::clear_payload(ui.ctx());
                self.toast(format!("{stays}{how}"));
            }
            return;
        }
        let mut found = (bar || clip.x_range().contains(at.x)).then(|| landing(slots, &held, at.y, joins, leaves)).flatten();
        let mut resting = false;
        if bar {
            let over = found.as_ref().filter(|l| l.way == Way::Into).map(|l| slots[l.slot].held.id());
            resting = over.is_some();
            if !rested(ui.ctx(), over, at) {
                found = landing(slots, &held, at.y, false, leaves);
            }
        }
        let grabbed = ui.input(|i| i.pointer.press_origin()).map(|o| (o.x.to_bits(), o.y.to_bits()));
        let mut hint = None;
        if let Some(Landing { slot, way }) = &found {
            let target = &slots[*slot];
            let mut painter = ui.painter().clone();
            painter.set_clip_rect(if bar { clip.expand2(egui::vec2(0.0, 4.0)) } else { clip });
            match way {
                Way::Into => {
                    outline(&painter, target.head);
                    hint = project(target.held.id()).map(|p| if p.holds_repos { format!("Add to {}", p.name) } else { "Make a project of both".into() });
                }
                _ => {
                    let (gap, inset, width) = if bar { (2.0, 0.0, 3.0) } else { (1.0, 8.0, 2.0) };
                    let y = if *way == Way::Before { target.rect.top() - gap } else { target.rect.bottom() + gap };
                    let y = if bar { motion_to(ui.ctx(), egui::Id::new(("bar-line", held.id(), grabbed)), y, 30.0) } else { y };
                    painter.hline(target.rect.x_range().shrink(inset), y, Stroke::new(width, p().text));
                    if resting {
                        hint = Some("Hold to combine".into());
                    }
                    let parent = project(held.id()).and_then(|p| p.parent.as_deref()).filter(|_| target.within.is_empty());
                    hint = hint.or_else(|| parent.and_then(project).map(|main| format!("Take out of {}", main.name)));
                }
            }
        }
        self.held_card(ui.ctx(), &held, list, at, hint);
        if !ui.input(|i| i.pointer.any_released()) {
            return;
        }
        DragAndDrop::clear_payload(ui.ctx());
        ui.data_mut(|d| d.remove::<Rest>(egui::Id::new(REST)));
        let Some(Landing { slot, way }) = found else { return };
        let target = &slots[slot];
        match &*held {
            Held::Thread(id) => self.place_thread(id, target.held.id(), way == Way::After, list),
            Held::Folder(id) => self.core.move_folder(id, target.held.id(), way == Way::After),
            Held::Project(id) if way == Way::Into => {
                let made = !project(target.held.id()).is_some_and(|p| p.holds_repos);
                match self.core.combine_projects(id, target.held.id()) {
                    Ok(main) => {
                        collapsed.remove(&main);
                        if self.bar.is_some() {
                            self.show_project(Some(main.clone()));
                        }
                        if made {
                            self.rename_project_row(ui.ctx(), &main);
                        }
                        self.toast_as(Tone::Good, "Combined. Agents in each can now work in the others.");
                    }
                    Err(error) => self.toast_as(Tone::Bad, error),
                }
            }
            Held::Project(id) => {
                if project(id).is_some_and(|p| p.parent.is_some()) && target.within.is_empty() {
                    self.take_out(std::slice::from_ref(id));
                }
                self.core.move_project(id, target.held.id(), way == Way::After);
            }
        }
    }

    fn ask_move(&mut self, ctx: &egui::Context, thread: &str, project: &str, at: egui::Pos2) {
        if self.move_job.is_some() {
            return;
        }
        if self.core.lock().thread(thread).is_some_and(|t| t.turn == 0 && t.imported.is_none() && t.items.is_empty()) {
            self.start_move(ctx, thread, project);
        } else {
            self.move_ask = Some(MoveAsk { thread: thread.into(), project: project.into(), at, shown: false });
        }
        ctx.request_repaint();
    }

    fn start_move(&mut self, ctx: &egui::Context, thread: &str, project: &str) {
        let (core, thread, project) = (self.core.clone(), thread.to_string(), project.to_string());
        self.move_job = Some(spawn_job(ctx, move || core.move_thread(&thread, &project)));
    }

    pub(super) fn take_move(&mut self) {
        let Some(result) = self.move_job.as_ref().and_then(details::take) else { return };
        self.move_job = None;
        match result {
            Ok(moved) => {
                self.follow_move(moved.thread(), moved.project());
                let list = self.sidebar_list();
                if let Some(t) = list.get(moved.thread()) {
                    self.uncover(&list, t);
                }
                let name = self.core.lock().project(moved.project()).map(|p| p.name.clone()).unwrap_or_default();
                self.toast_with_action(format!("Moved to {name}"), "Undo", ToastAction::UndoMove(Box::new(moved)));
            }
            Err(error) => self.toast_as(Tone::Bad, error),
        }
    }

    pub(super) fn undo_move(&mut self, moved: &crate::core::moves::Moved) {
        match self.core.undo_move(moved) {
            Ok(project) => self.follow_move(moved.thread(), &project),
            Err(error) => self.toast_as(Tone::Bad, error),
        }
    }

    fn follow_move(&mut self, thread: &str, project: &str) {
        if self.thread.as_deref() == Some(thread) {
            self.project = Some(project.to_string());
            self.refresh_side();
        }
    }

    pub(super) fn move_menu(&mut self, ui: &mut Ui, t: &Thread) {
        let others: Vec<(String, String)> = {
            let st = self.core.lock();
            if !st.movable(t) {
                return;
            }
            st.projects.iter().filter(|p| st.takes_threads(t, &p.id)).map(|p| (p.id.clone(), p.name.clone())).collect()
        };
        let at = ui.min_rect().left_bottom();
        let mut picked = None;
        match &others[..] {
            [] => return,
            [(id, name)] => {
                if menu_item(ui, icon::ARROW_RIGHT, &format!("Move to {name}"), "", p().text).clicked() {
                    picked = Some(id.clone());
                }
            }
            _ => {
                let more = submenu_button(icon::ARROW_RIGHT, if t.project.is_empty() { "Move to project" } else { "Move to" });
                more.ui(ui, |ui| {
                    menu_rows(ui);
                    ui.set_width(200.0);
                    egui::ScrollArea::vertical().max_height(300.0).show(ui, |ui| {
                        for (id, name) in &others {
                            if row_of(ui, 32.0, name, false, 0.0, |ui| {
                                ui.add(egui::Label::new(RichText::new(name).color(p().text)).truncate().selectable(false));
                            }).clicked() {
                                picked = Some(id.clone());
                            }
                        }
                    });
                });
            }
        }
        if let Some(project) = picked {
            egui::Popup::close_all(ui.ctx());
            self.ask_move(ui.ctx(), &t.id, &project, at);
        }
    }

    pub(super) fn move_card(&mut self, ui: &Ui) {
        let Some(ask) = &mut self.move_ask else { return };
        let (ctx, id) = (ui.ctx().clone(), egui::Id::new("move-thread"));
        if !std::mem::replace(&mut ask.shown, true) {
            egui::Popup::open_id(&ctx, id);
        }
        let (thread, project, at) = (ask.thread.clone(), ask.project.clone(), ask.at);
        let words = {
            let st = self.core.lock();
            st.thread(&thread).and_then(|t| {
                let to = &st.project(&project)?.name;
                let stay = match st.project(&t.project) {
                    Some(from) => format!("Files it changed stay in {}.", from.name),
                    None => "Files it made stay in its own folder.".into(),
                };
                Some((format!("Move to {to}?"), format!("{} continues there with a summary. {stay}", t.provider.spoken())))
            })
        };
        let Some((title, body)) = words else {
            self.move_ask = None;
            return;
        };
        let mut answer = None;
        let shown = egui::Popup::new(id, ctx.clone(), at, ui.layer_id())
            .open_memory(None)
            .frame(Frame::popup(&ctx.global_style()).inner_margin(16))
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
            .show(|ui| {
                ui.set_width(290.0);
                ui.spacing_mut().item_spacing.y = 6.0;
                ui.add(egui::Label::new(RichText::new(title).font(medium(15.0)).color(p().text)).truncate());
                ui.add(egui::Label::new(RichText::new(body).size(13.0).color(p().muted)).wrap());
                ui.add_space(6.0);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    let go = ui.add(primary_button("Move"));
                    self.hot.insert("move-confirm", go.rect);
                    if go.clicked() {
                        answer = Some(true);
                    }
                    if ui.add(secondary_button("Cancel")).clicked() {
                        answer = Some(false);
                    }
                });
            });
        if answer.is_some() {
            egui::Popup::close_id(&ctx, id);
        }
        if shown.is_none() || answer.is_some() {
            self.move_ask = None;
        }
        if answer == Some(true) {
            self.start_move(&ctx, &thread, &project);
        }
    }

    pub(super) fn take_out(&mut self, repos: &[String]) {
        for repo in repos {
            self.core.leave_project(repo);
        }
        let gone = self.project.as_deref().is_some_and(|id| self.core.lock().project(id).is_none());
        if gone && let Some(repo) = repos.first() {
            self.select_project(repo.clone());
        }
    }

    fn place_thread(&mut self, id: &str, beside: &str, after: bool, list: &SidebarList) {
        let sort = self.core.lock().settings.sidebar_sort;
        let leads = list.threads.iter().rev().filter(|t| t.parent.is_none() && !t.is_side_chat()).collect();
        let mut order: Vec<String> = arrange(leads, sort, |t| list.agents(&t.id).1 > 0, |t| self.thread_unread(t)).iter().map(|t| t.id.clone()).collect();
        order.retain(|x| x != id);
        let Some(at) = order.iter().position(|x| x == beside) else { return };
        order.insert(at + usize::from(after), id.to_string());
        self.core.place_threads(&order);
    }

    fn held_card(&mut self, ctx: &egui::Context, held: &Held, list: &SidebarList, at: egui::Pos2, hint: Option<String>) {
        let title = match held {
            Held::Project(id) => list.projects.iter().find(|p| p.id == *id).map(|p| p.name.clone()),
            Held::Folder(id) => list.folders.iter().find(|f| f.id == *id).map(|f| f.name.clone()),
            Held::Thread(id) => list.threads.iter().find(|t| t.id == *id).map(|t| t.title.clone()),
        };
        let Some(title) = title else { return };
        egui::Area::new(egui::Id::new("sidebar-held")).order(egui::Order::Tooltip).interactable(false).fixed_pos(at + egui::vec2(12.0, -16.0)).show(ctx, |ui| {
            Frame::new().fill(p().raised).stroke(Stroke::new(1.0, p().line)).corner_radius(8).shadow(pop()).inner_margin(Margin::symmetric(10, 7)).show(ui, |ui| {
                ui.set_max_width(220.0);
                ui.horizontal(|ui| {
                    match held {
                        Held::Project(id) => {
                            if let Some(project) = list.projects.iter().find(|p| p.id == *id) {
                                self.project_badge(ui, project, 16.0, Sense::hover());
                            }
                        }
                        Held::Folder(_) => {
                            ui.label(ico(icon::FOLDER_SIMPLE).color(p().muted));
                        }
                        Held::Thread(id) => {
                            if let Some(t) = list.threads.iter().find(|t| t.id == *id) {
                                agent_mark(ui, &face(t), t.provider, None);
                            }
                        }
                    }
                    ui.add(egui::Label::new(RichText::new(title).color(p().text)).truncate());
                });
                if let Some(hint) = hint {
                    ui.label(RichText::new(hint).size(12.0).color(p().muted));
                }
            });
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn slot(held: Held, within: &str, top: f32, bottom: f32) -> Slot {
        let rect = Rect::from_min_max(egui::pos2(0.0, top), egui::pos2(200.0, bottom));
        Slot { held, within: within.into(), rect, head: rect.with_max_y(top + 30.0) }
    }

    fn at(slots: &[Slot], held: &Held, y: f32, joins: bool, leaves: bool) -> Option<(String, Way)> {
        landing(slots, held, y, joins, leaves).map(|l| (slots[l.slot].held.id().to_string(), l.way))
    }

    #[test]
    fn a_dragged_project_lands_beside_into_or_out_of_another() {
        let project = |id: &str| Held::Project(id.into());
        let slots = [
            slot(project("a"), "", 0.0, 100.0),
            slot(project("api"), "a", 40.0, 70.0),
            slot(project("web"), "a", 70.0, 100.0),
            slot(project("b"), "", 100.0, 160.0),
            slot(project("c"), "", 160.0, 190.0),
        ];
        let to = |id: &str, way| Some((id.to_string(), way));
        let c = project("c");
        assert_eq!(at(&slots, &c, 115.0, true, false), to("b", Way::Into));
        assert_eq!(at(&slots, &c, 115.0, false, false), to("b", Way::Before));
        assert_eq!(at(&slots, &c, 102.0, true, false), to("b", Way::Before));
        assert_eq!(at(&slots, &c, 150.0, true, false), to("b", Way::After));
        assert_eq!(at(&slots, &c, 175.0, true, false), None, "dropping it on itself does nothing");
        assert_eq!(at(&slots, &project("a"), 900.0, true, false), to("c", Way::After));
        let api = project("api");
        assert_eq!(at(&slots, &api, 95.0, false, true), to("web", Way::After));
        assert_eq!(at(&slots, &api, 150.0, false, true), to("b", Way::After));
        assert_eq!(at(&slots, &api, 5.0, false, true), to("a", Way::Before));
        assert_eq!(at(&slots, &api, 150.0, false, false), None, "a repo in its project's folder stays there");
    }

    #[test]
    fn a_thread_held_over_a_project_picks_the_innermost_one() {
        let project = |id: &str| Held::Project(id.into());
        let slots = [
            slot(project("main"), "", 0.0, 200.0),
            slot(project("api"), "main", 40.0, 120.0),
            slot(Held::Thread("one".into()), "api", 70.0, 100.0),
            slot(project("notes"), "", 220.0, 300.0),
        ];
        let id = |x: f32, y: f32, bar: bool| over(&slots, egui::pos2(x, y), bar).map(|s| s.held.id());
        assert_eq!((id(50.0, 85.0, false), id(50.0, 20.0, false), id(50.0, 290.0, false)), (Some("api"), Some("main"), Some("notes")));
        assert_eq!((id(50.0, 210.0, false), id(400.0, 290.0, true), id(400.0, 290.0, false)), (None, None, Some("notes")));
    }

    #[test]
    fn a_thread_dropped_on_another_project_stays_and_the_menu_moves_it_with_undo() {
        let dir = crate::core::tests::TestDir::new();
        let store = crate::store::Store::open(dir.0.clone());
        let lock = store.lock().unwrap();
        let mut app = App::new(Core::new(store, || {}), lock, Default::default());
        let open = |app: &App, name: &str| {
            let path = dir.0.join(name);
            std::fs::create_dir_all(&path).unwrap();
            app.core.open_project(path.to_str().unwrap())
        };
        let (campus, notes) = (open(&app, "campus"), open(&app, "notes"));
        let id = app.core.new_thread(&campus, Provider::Codex, "default", None);
        app.core.edit(&id, |t| {
            (t.turn, t.title) = (1, "Open settings".into());
            t.items.push(crate::state::Item::new(crate::state::Kind::User, "Open settings"));
        });
        app.open_thread(campus.clone(), id.clone());
        let ctx = egui::Context::default();
        crate::theme::install(&ctx);
        let mut time = 0.0;
        let mut frame = |app: &mut App, events: Vec<egui::Event>| {
            time += 0.05;
            let screen = Some(Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(900.0, 900.0)));
            let _ = ctx.run_ui(egui::RawInput { screen_rect: screen, time: Some(time), events, ..Default::default() }, |ui| {
                ui.scope_builder(egui::UiBuilder::new().max_rect(Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(296.0, 900.0))), |ui| app.sidebar(ui));
            });
        };
        let button = |pos, pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
        for _ in 0..4 {
            frame(&mut app, vec![]);
        }
        let place = |app: &App, held: Held| app.slots.iter().find(|s| s.held == held).unwrap().head.center();
        let (from, onto) = (place(&app, Held::Thread(id.clone())), place(&app, Held::Project(notes.clone())));
        frame(&mut app, vec![egui::Event::PointerMoved(from), button(from, true)]);
        for step in 1..=8 {
            frame(&mut app, vec![egui::Event::PointerMoved(from.lerp(onto, step as f32 / 8.0))]);
        }
        frame(&mut app, vec![button(onto, false)]);
        frame(&mut app, vec![]);
        assert!(app.move_ask.is_none() && app.move_job.is_none());
        assert_eq!(app.toasts.remove(0).text, "Threads stay in their project. Right-click to move one.");
        assert_eq!(app.core.lock().thread(&id).unwrap().project, campus);

        app.ask_move(&ctx, &id, &notes, onto);
        frame(&mut app, vec![]);
        frame(&mut app, vec![]);
        assert!(app.move_ask.is_some());
        assert_eq!(app.core.lock().thread(&id).unwrap().project, campus, "nothing moves before the answer");
        let yes = app.hot["move-confirm"].center();
        frame(&mut app, vec![egui::Event::PointerMoved(yes), button(yes, true)]);
        frame(&mut app, vec![button(yes, false)]);
        let until = Instant::now() + Duration::from_secs(20);
        while app.toasts.is_empty() && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(10));
            frame(&mut app, vec![]);
        }
        assert_eq!(app.core.lock().thread(&id).unwrap().project, notes);
        assert_eq!((app.project.as_ref(), app.thread.as_ref()), (Some(&notes), Some(&id)), "the open thread stays open");
        let Some((_, ToastAction::UndoMove(moved))) = app.toasts.remove(0).action else { panic!("no undo") };
        app.undo_move(&moved);
        assert_eq!((app.core.lock().thread(&id).unwrap().project.clone(), app.project.clone()), (campus.clone(), Some(campus)));
    }

    #[test]
    fn a_dropped_folder_becomes_a_project_where_the_line_shows_and_files_go_to_the_message() {
        let dir = crate::core::tests::TestDir::new();
        let store = crate::store::Store::open(dir.0.join("data"));
        let lock = store.lock().unwrap();
        let mut app = App::new(Core::new(store, || {}), lock, Default::default());
        let root = std::fs::canonicalize(&dir.0).unwrap();
        let folder = |name: &str| {
            std::fs::create_dir_all(root.join(name)).unwrap();
            root.join(name)
        };
        for name in ["campus", "notes"] {
            app.core.open_project(folder(name).to_str().unwrap());
        }
        std::fs::write(root.join("map.png"), "x").unwrap();
        let ctx = egui::Context::default();
        crate::theme::install(&ctx);
        let mut time = 0.0;
        let mut frame = |app: &mut App, at: egui::Pos2, hovered: &[PathBuf], dropped: &[PathBuf]| {
            time += 0.05;
            let hovered_files = hovered.iter().map(|path| egui::HoveredFile { path: Some(path.clone()), ..Default::default() }).collect();
            let dropped_files = dropped.iter().map(|path| egui::DroppedFile { path: Some(path.clone()), ..Default::default() }).collect();
            let screen_rect = Some(Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(900.0, 900.0)));
            let input = egui::RawInput { screen_rect, time: Some(time), events: vec![egui::Event::PointerMoved(at)], hovered_files, dropped_files, ..Default::default() };
            let mut left = (0, 0);
            let _ = ctx.run_ui(input, |ui| {
                ui.scope_builder(egui::UiBuilder::new().max_rect(Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(296.0, 900.0))), |ui| app.sidebar(ui));
                left = ui.input(|i| (i.raw.hovered_files.len(), i.raw.dropped_files.len()));
            });
            left
        };
        let mut drag = |app: &mut App, at: egui::Pos2, paths: &[PathBuf]| {
            for _ in 0..3 {
                frame(app, at, &[], &[]);
            }
            frame(app, at, paths, &[]);
            let until = Instant::now() + Duration::from_secs(20);
            while app.folder_drag.check.is_some() && Instant::now() < until {
                std::thread::sleep(Duration::from_millis(5));
                frame(app, at, paths, &[]);
            }
            (frame(app, at, paths, &[]).0, frame(app, at, &[], paths).1)
        };
        drag(&mut app, egui::pos2(600.0, 100.0), &[]);
        let names = |app: &App| app.core.lock().projects.iter().map(|p| p.name.clone()).collect::<Vec<_>>();
        let notes = app.core.lock().projects.iter().find(|p| p.name == "notes").unwrap().id.clone();
        let top = app.slots.iter().find(|s| s.held == Held::Project(notes.clone())).unwrap().head.left_top() + egui::vec2(40.0, 2.0);

        assert_eq!(drag(&mut app, egui::pos2(600.0, 300.0), &[folder("docs")]), (1, 1), "the message keeps a folder dropped on it");
        assert_eq!(drag(&mut app, top, &[root.join("map.png")]), (1, 1), "a picture goes to the message");
        assert_eq!(drag(&mut app, top, &[folder("docs"), root.join("map.png")]), (2, 2));
        assert_eq!(names(&app), ["campus", "notes"]);

        assert_eq!(drag(&mut app, top, &[folder("docs")]), (0, 0));
        assert_eq!(names(&app), ["campus", "docs", "notes"]);
        assert_eq!(app.toasts.last().map(|t| t.text.as_str()), Some("Added docs"));
        let docs = app.core.lock().projects[1].id.clone();
        assert_eq!(app.project.as_ref(), Some(&docs));

        let shown = app.toasts.len();
        assert_eq!(drag(&mut app, top, &[folder("campus")]), (0, 0));
        assert_eq!(names(&app), ["campus", "docs", "notes"], "a listed folder is opened, not added again");
        assert_eq!((app.toasts.len(), app.project == Some(docs)), (shown, false));

        assert_eq!(drag(&mut app, top, &[root.join("data")]), (0, 0));
        assert_eq!(app.toasts.last().map(|t| t.text.as_str()), Some("Could not open data"), "leo's own folder is refused");
        assert_eq!(names(&app).len(), 3);
    }

    #[test]
    fn a_thread_is_dragged_into_a_folder_and_out_and_keeps_its_sort() {
        let dir = crate::core::tests::TestDir::new();
        let store = crate::store::Store::open(dir.0.join("data"));
        let lock = store.lock().unwrap();
        let mut app = App::new(Core::new(store, || {}), lock, Default::default());
        let open = |app: &App, name: &str| {
            let path = dir.0.join(name);
            std::fs::create_dir_all(&path).unwrap();
            app.core.open_project(path.to_str().unwrap())
        };
        let (campus, notes) = (open(&app, "campus"), open(&app, "notes"));
        let id = app.core.new_thread(&campus, Provider::Codex, "default", None);
        let folders = ["Later", "Bugs"].map(|name| {
            let folder = app.core.new_folder(&campus, None).unwrap();
            app.core.rename_folder(&folder, name);
            folder
        });
        let ctx = egui::Context::default();
        crate::theme::install(&ctx);
        let mut time = 0.0;
        let mut frame = |app: &mut App, events: Vec<egui::Event>| {
            time += 0.4;
            let screen = Some(Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(900.0, 900.0)));
            let _ = ctx.run_ui(egui::RawInput { screen_rect: screen, time: Some(time), events, ..Default::default() }, |ui| {
                ui.scope_builder(egui::UiBuilder::new().max_rect(Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(296.0, 900.0))), |ui| app.sidebar(ui));
            });
        };
        let mut drag = |app: &mut App, held: Held, onto: Held, down: f32| {
            for _ in 0..4 {
                frame(app, vec![]);
            }
            let place = |held: &Held| app.slots.iter().find(|s| s.held == *held).unwrap().head.center();
            let (from, onto) = (place(&held), place(&onto) + egui::vec2(0.0, down));
            let button = |pos, pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
            frame(app, vec![egui::Event::PointerMoved(from), button(from, true)]);
            for step in 1..=4 {
                frame(app, vec![egui::Event::PointerMoved(from.lerp(onto, step as f32 / 4.0))]);
            }
            frame(app, vec![button(onto, false)]);
            frame(app, vec![]);
            app.toasts.pop().map(|t| t.text)
        };
        let label = |app: &App| app.core.lock().thread(&id).unwrap().folder.clone();
        let [later, bugs] = folders.clone().map(Held::Folder);
        let (thread, project) = (Held::Thread(id.clone()), Held::Project(campus.clone()));
        assert_eq!(drag(&mut app, thread.clone(), later.clone(), 0.0).as_deref(), Some("Added to Later"));
        assert_eq!(label(&app).as_ref(), Some(&folders[0]));
        assert_eq!(drag(&mut app, thread.clone(), bugs.clone(), 0.0).as_deref(), Some("Added to Bugs"));
        assert_eq!(drag(&mut app, thread.clone(), project, 0.0).as_deref(), Some("Took out of Bugs"));
        assert_eq!(label(&app), None);
        assert_eq!(app.core.lock().settings.sidebar_sort, SidebarSort::Created);

        assert_eq!(drag(&mut app, later.clone(), bugs, 24.0), None);
        let order = |app: &App| app.core.lock().folders.iter().map(|f| f.name.clone()).collect::<Vec<_>>();
        assert_eq!(order(&app), ["Bugs", "Later"]);
        assert_eq!(drag(&mut app, later, Held::Project(notes), 0.0).as_deref(), Some("Folders stay in their project"));
        assert_eq!(order(&app), ["Bugs", "Later"]);
    }

    #[test]
    fn a_dragged_thread_stays_in_its_own_list() {
        let thread = |id: &str| Held::Thread(id.into());
        let slots = [slot(thread("one"), "p", 0.0, 50.0), slot(thread("two"), "p", 50.0, 100.0), slot(thread("other"), "q", 140.0, 190.0)];
        assert_eq!(at(&slots, &thread("one"), 90.0, false, false), Some(("two".into(), Way::After)));
        assert_eq!(at(&slots, &thread("two"), 10.0, false, false), Some(("one".into(), Way::Before)));
        assert_eq!(at(&slots, &thread("one"), 160.0, false, false), None);
    }
}
