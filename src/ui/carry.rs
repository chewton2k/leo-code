use super::sidebar::{SidebarList, arrange};
use super::*;
use egui::{DragAndDrop, Rect};

#[derive(Clone, Debug, PartialEq)]
pub(super) enum Held {
    Project(String),
    Thread(String),
}

impl Held {
    fn id(&self) -> &str {
        match self {
            Self::Project(id) | Self::Thread(id) => id,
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

impl App {
    pub(super) fn holding(ctx: &egui::Context, held: &Held) -> bool {
        DragAndDrop::payload::<Held>(ctx).is_some_and(|now| *now == *held)
    }

    pub(super) fn hold(&mut self, resp: &egui::Response, held: Held) {
        if resp.interact(Sense::drag()).drag_started_by(egui::PointerButton::Primary) {
            DragAndDrop::set_payload(&resp.ctx, held);
        }
    }

    pub(super) fn drop_held(&mut self, ui: &mut Ui, slots: Vec<Slot>, list: &SidebarList, collapsed: &mut HashSet<String>, bar: bool) {
        let Some(held) = DragAndDrop::payload::<Held>(ui.ctx()) else { return };
        let Some(at) = ui.input(|i| i.pointer.interact_pos()) else { return };
        let edge = if bar { ui.max_rect().right() + 6.0 } else { ui.max_rect().left() - 6.0 };
        if (at.x < edge) != bar {
            return;
        }
        let project = |id: &str| list.projects.iter().find(|p| p.id == id);
        let (joins, leaves) = match &*held {
            Held::Project(id) => {
                let st = self.core.lock();
                st.project(id).map_or((false, false), |p| (!p.holds_repos && p.parent.is_none(), st.may_leave(p)))
            }
            Held::Thread(_) => (false, false),
        };
        let clip = ui.clip_rect();
        let edge = 28.0;
        let pull = if at.y < clip.top() + edge { 1.0 } else if at.y > clip.bottom() - edge { -1.0 } else { 0.0 };
        if pull != 0.0 {
            ui.scroll_with_delta(egui::vec2(0.0, pull * 6.0));
            ui.ctx().request_repaint();
        }
        let found = (bar || clip.x_range().contains(at.x)).then(|| landing(&slots, &held, at.y, joins, leaves)).flatten();
        let mut hint = None;
        if let Some(Landing { slot, way }) = &found {
            let target = &slots[*slot];
            let painter = ui.painter().with_clip_rect(clip);
            match way {
                Way::Into => {
                    painter.rect_filled(target.head, 8, p().wash);
                    painter.rect_stroke(target.head, 8, Stroke::new(1.5, p().text), egui::StrokeKind::Inside);
                    hint = project(target.held.id()).map(|p| if p.holds_repos { format!("Add to {}", p.name) } else { "Make a project of both".into() });
                }
                _ => {
                    let y = if *way == Way::Before { target.rect.top() - 1.0 } else { target.rect.bottom() + 1.0 };
                    painter.hline(target.rect.x_range().shrink(8.0), y, Stroke::new(2.0, p().text));
                    let parent = project(held.id()).and_then(|p| p.parent.as_deref()).filter(|_| target.within.is_empty());
                    hint = parent.and_then(project).map(|main| format!("Take out of {}", main.name));
                }
            }
        }
        self.held_card(ui.ctx(), &held, list, at, hint);
        if !ui.input(|i| i.pointer.any_released()) {
            return;
        }
        DragAndDrop::clear_payload(ui.ctx());
        let Some(Landing { slot, way }) = found else { return };
        let target = &slots[slot];
        match &*held {
            Held::Thread(id) => self.place_thread(id, target.held.id(), way == Way::After, list),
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
    fn a_dragged_thread_stays_in_its_own_list() {
        let thread = |id: &str| Held::Thread(id.into());
        let slots = [slot(thread("one"), "p", 0.0, 50.0), slot(thread("two"), "p", 50.0, 100.0), slot(thread("other"), "q", 140.0, 190.0)];
        assert_eq!(at(&slots, &thread("one"), 90.0, false, false), Some(("two".into(), Way::After)));
        assert_eq!(at(&slots, &thread("two"), 10.0, false, false), Some(("one".into(), Way::Before)));
        assert_eq!(at(&slots, &thread("one"), 160.0, false, false), None);
    }
}
