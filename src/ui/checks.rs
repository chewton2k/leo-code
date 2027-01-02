use super::*;
use crate::core::checks::{Act, Line, Mark, Row};
use crate::state::Look;

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Tone {
    Good,
    Bad,
    Warn,
    Running,
    Quiet,
}

impl Tone {
    pub(super) fn color(self) -> Color32 {
        match self {
            Tone::Good => p().good,
            Tone::Bad => p().bad,
            Tone::Warn => p().warn,
            Tone::Running => p().running,
            Tone::Quiet => p().muted,
        }
    }
}

const ROW_HEIGHT: f32 = 44.0;

pub(super) fn hairline(ui: &mut Ui) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 1.0), Sense::hover());
    ui.painter().hline(rect.x_range(), rect.center().y, Stroke::new(1.0, p().line));
}

pub(super) fn flat_row(ui: &mut Ui, right: impl FnOnce(&mut Ui), left: impl FnOnce(&mut Ui)) -> egui::Rect {
    let size = egui::vec2(ui.available_width(), ROW_HEIGHT);
    ui.allocate_ui_with_layout(size, Layout::right_to_left(Align::Center), |ui| {
        ui.set_min_size(size);
        ui.spacing_mut().item_spacing.x = 10.0;
        right(ui);
        ui.with_layout(Layout::left_to_right(Align::Center), left);
    })
    .response
    .rect
}

pub(super) fn row_mark(ui: &mut Ui, glyph: &str, color: Color32) {
    let (slot, _) = ui.allocate_exact_size(egui::vec2(28.0, 20.0), Sense::hover());
    ui.painter().text(slot.center(), egui::Align2::CENTER_CENTER, glyph, crate::theme::icon_font(18.0), color);
}

#[derive(Clone, Copy)]
pub(super) struct GoalSetup<'a> {
    command: &'a str,
    direction: &'a str,
    target: Option<f64>,
}

impl<'a> GoalSetup<'a> {
    fn parse(text: &'a str) -> Option<Self> {
        let (direction, body) = text.split_once(" `")?;
        if !matches!(direction, "lower" | "raise") {
            return None;
        }
        let (command, target) = body.rsplit_once('`')?;
        let target = match target {
            "" => None,
            target => Some(target.strip_prefix(" to ")?.parse().ok()?),
        };
        Some(Self { command, direction, target })
    }

    pub(super) fn observe(active: &mut Option<Self>, item: &'a Item) {
        if item.kind != Kind::Notice {
            return;
        }
        if let Some(text) = item.text.strip_prefix("Goal set: ") {
            *active = text.strip_suffix(". leo measures it after each turn").and_then(Self::parse);
        } else if item.text == "Goal off" {
            *active = None;
        }
    }
}

struct GoalRound<'a> {
    title: String,
    values: String,
    progress: String,
    mark: &'static str,
    tone: Tone,
    stopped: Option<&'a str>,
}

fn goal_round<'a>(text: &'a str, setup: Option<GoalSetup<'_>>) -> Option<GoalRound<'a>> {
    let (values, rest) = text.strip_prefix("Metric ")?.split_once(" · best ")?;
    let (best, iteration) = rest.split_once(" · iteration ")?;
    let (iteration, stopped) = iteration.split_once(". Stopped: ").map_or((iteration, None), |(n, why)| (n, Some(why)));
    let (n, total) = iteration.split_once('/')?;
    let n: usize = n.parse().ok()?;
    let total: usize = total.parse().ok()?;
    let (prev, current) = values.split_once(" -> ").map_or((None, values), |(a, b)| (Some(a), b));
    let value: f64 = current.parse().ok()?;
    let delta = prev.and_then(|v| v.parse::<f64>().ok()).map(|v| value - v).unwrap_or(0.0);
    let mark = if delta < 0.0 { icon::ARROW_DOWN } else if delta > 0.0 { icon::ARROW_UP } else { icon::MINUS };
    let tone = match (setup, delta) {
        (Some(setup), d) if d != 0.0 => {
            if (d > 0.0) == (setup.direction == "raise") { Tone::Good } else { Tone::Bad }
        }
        _ => Tone::Quiet,
    };
    let progress = match setup.and_then(|s| s.target.map(|target| if s.direction == "raise" { target - value } else { value - target })) {
        Some(left) if left <= 0.0 => "Target reached".into(),
        Some(left) if left < 0.000001 => format!("{left:.2e} to go"),
        Some(left) => format!("{} to go", format!("{left:.6}").trim_end_matches('0').trim_end_matches('.')),
        None => format!("best {best}"),
    };
    let title = if prev.is_some() { format!("Round {} of {total}", n.saturating_sub(1)) } else { "Baseline".into() };
    let values = prev.map_or_else(|| current.to_owned(), |before| format!("{before} → {current}"));
    Some(GoalRound { title, values, progress, mark, tone, stopped })
}

pub(super) fn goal_row(ui: &mut Ui, text: &str, active: Option<GoalSetup<'_>>) -> bool {
    let setup = text.strip_prefix("Goal set: ").and_then(|s| s.strip_suffix(". leo measures it after each turn")).and_then(GoalSetup::parse)
        .map(|setup| (setup, None))
        .or_else(|| {
            let status = text.strip_prefix("Goal: ")?;
            GoalSetup::parse(status).map(|setup| (setup, None)).or_else(|| {
                let (setup, reading) = status.rsplit_once(" · now ")?;
                Some((GoalSetup::parse(setup)?, Some(reading)))
            })
        });
    let row = if let Some((setup, reading)) = setup {
        let right = setup.target.map_or_else(|| setup.direction.to_owned(), |target| format!("{} to {target}", setup.direction));
        let command = reading.map_or_else(|| setup.command.to_owned(), |reading| format!("{} · now {reading}", setup.command));
        ("Goal".into(), command, right, icon::TARGET, Tone::Quiet, None)
    } else if let Some(round) = goal_round(text, active) {
        let right = if round.stopped.is_some_and(|why| why != "target reached") { "Stopped".into() } else { round.progress };
        (round.title, round.values, right, round.mark, round.tone, round.stopped)
    } else {
        return false;
    };
    let (title, values, progress, mark, tone, stopped) = row;
    ui.spacing_mut().item_spacing.y = 0.0;
    hairline(ui);
    flat_row(ui, |ui| {
        let width = ui.available_width() * 0.42;
        ui.scope(|ui| {
            ui.set_max_width(width);
            let label = ui.add(egui::Label::new(RichText::new(&progress).size(12.0).color(tone.color())).truncate().selectable(false));
            if let Some(why) = stopped {
                label.on_hover_text(format!("{progress} · {why}"));
            } else if label.rect.width() >= width {
                label.on_hover_text(progress);
            }
        });
    }, |ui| {
        row_mark(ui, mark, tone.color());
        ui.add(egui::Label::new(RichText::new(title).color(p().text)).selectable(false));
        ui.add(egui::Label::new(RichText::new(&values).font(code_mono(12.0)).color(p().faint)).truncate().selectable(false)).on_hover_text(values);
    });
    true
}

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Press {
    Row,
    Output(usize),
    Act(Act),
    Look(Look),
    Review,
}

fn look(mark: Mark) -> (&'static str, Color32) {
    match mark {
        Mark::Good => (icon::CHECK_CIRCLE, p().good),
        Mark::Bad => (icon::X_CIRCLE, p().bad),
        Mark::Warn => (icon::WARNING, p().warn),
        Mark::Checking => (icon::CIRCLE_NOTCH, p().orange),
        Mark::Fixing => (icon::CIRCLE_NOTCH, p().running),
        Mark::Quiet => (icon::MINUS_CIRCLE, p().muted),
    }
}

fn link(ui: &mut Ui, text: &str) -> bool {
    let response = ui.add(egui::Label::new(RichText::new(text).size(12.5).color(p().muted)).selectable(false).sense(Sense::click())).on_hover_cursor(egui::CursorIcon::PointingHand);
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, text));
    if response.hovered() || response.has_focus() {
        let y = response.rect.bottom() - 1.0;
        ui.painter().hline(response.rect.x_range(), y, Stroke::new(1.0, p().muted));
    }
    response.clicked()
}

const INDENT: f32 = 38.0;

fn detail_line(ui: &mut Ui, n: usize, line: &Line) -> Option<Press> {
    let mut pressed = None;
    let size = egui::vec2(ui.available_width(), 30.0);
    ui.allocate_ui_with_layout(size, Layout::right_to_left(Align::Center), |ui| {
        ui.set_min_size(size);
        ui.spacing_mut().item_spacing.x = 10.0;
        if line.review {
            if link(ui, "Open") {
                pressed = Some(Press::Review);
            }
        } else if !line.output.is_empty() && link(ui, "Output") {
            pressed = Some(Press::Output(n));
        }
        if !line.side.is_empty() && size.x > 520.0 {
            let side = crate::core::checks::first_line(&line.side);
            let width = ui.painter().layout_no_wrap(side.to_owned(), code_mono(12.0), p().faint).size().x.min(size.x * 0.4);
            ui.add_sized([width, 18.0], egui::Label::new(RichText::new(side).font(code_mono(12.0)).color(p().faint)).truncate().selectable(false)).on_hover_text(&line.side);
        }
        ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
            ui.add_space(INDENT - 10.0);
            let (glyph, color) = match line.mark {
                Mark::Good => (icon::CHECK, p().good),
                Mark::Bad => (icon::X, p().bad),
                mark => look(mark),
            };
            let (slot, _) = ui.allocate_exact_size(egui::vec2(12.0, 18.0), Sense::hover());
            ui.painter().text(slot.center(), egui::Align2::CENTER_CENTER, glyph, crate::theme::icon_font(12.0), color);
            let (slot, name) = ui.allocate_exact_size(egui::vec2(58.0, 18.0), Sense::hover());
            name.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Label, true, &line.name));
            ui.painter().text(slot.left_center(), egui::Align2::LEFT_CENTER, &line.name, egui::FontId::proportional(13.0), p().text);
            let note = RichText::new(&line.note).size(13.0).color(p().muted);
            let code = RichText::new(&line.code).font(code_mono(12.0)).color(p().text);
            let words = [(code, !line.code.is_empty()), (note, true)];
            let [first, second] = if line.review { words } else { let [code, note] = words; [note, code] };
            for (text, _) in [first, second].into_iter().filter(|(_, any)| *any) {
                ui.add(egui::Label::new(text).truncate().selectable(false));
            }
        });
    });
    pressed
}

pub(super) fn show(ui: &mut Ui, id: egui::Id, row: &Row, open: bool, shown: impl Fn(usize) -> bool) -> Option<Press> {
    let mut pressed = None;
    ui.scope(|ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        ui.set_width(ui.available_width());
        let opens = !row.lines.is_empty();
        let open = opens && open;
        let (glyph, color) = look(row.mark);
        let live = matches!(row.mark, Mark::Checking | Mark::Fixing);
        let rect = egui::Rect::from_min_size(ui.cursor().min, egui::vec2(ui.available_width(), ROW_HEIGHT));
        if opens {
            let head = ui.interact(rect, id.with("head"), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
            head.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::CollapsingHeader, true, open, format!("{} {}", row.title, row.note)));
            if head.has_focus() {
                ui.painter().rect_stroke(rect, 6, Stroke::new(2.0, p().text), egui::StrokeKind::Inside);
            }
            if head.clicked() {
                pressed = Some(Press::Row);
            }
        }
        let openness = disclosure_openness(ui.ctx(), id, open);
        flat_row(
            ui,
            |ui| {
                if opens {
                    let (caret, _) = ui.allocate_exact_size(egui::vec2(14.0, 18.0), Sense::hover());
                    disclosure_caret(ui, caret, openness, p().faint, 13.0);
                }
                if let Some(act) = row.act {
                    if ui.add(secondary_button(&row.label)).clicked() {
                        pressed = Some(Press::Act(act));
                    }
                }
            },
            |ui| {
                if live {
                    let (slot, _) = ui.allocate_exact_size(egui::vec2(28.0, 20.0), Sense::hover());
                    let at = egui::Rect::from_center_size(slot.center(), egui::Vec2::splat(16.0));
                    pr_helper::blockers::spin(&mut ui.new_child(egui::UiBuilder::new().max_rect(at)), 16.0, color);
                } else {
                    row_mark(ui, glyph, color);
                }
                ui.add(egui::Label::new(RichText::new(&row.title).color(p().text)).selectable(false));
                ui.add(egui::Label::new(RichText::new(&row.note).size(13.0).color(p().muted)).truncate().selectable(false));
            },
        );
        if opens {
            disclosure_body(ui, id, open, |ui| {
                for (n, line) in row.lines.iter().enumerate() {
                    pressed = detail_line(ui, n, line).or(pressed);
                    if !line.output.is_empty() && shown(n) {
                        ui.horizontal_top(|ui| {
                            ui.spacing_mut().item_spacing.x = 0.0;
                            ui.add_space(INDENT + 22.0);
                            ui.vertical(|ui| {
                                let lines: Vec<(&str, Color32, Option<Color32>)> = line.output.lines().map(|l| (l, p().muted, None)).collect();
                                code_box(ui, id.with(("output", n)), &lines);
                            });
                        });
                        ui.add_space(6.0);
                    }
                }
                if !row.links.is_empty() {
                    ui.add_space(4.0);
                    ui.with_layout(Layout::right_to_left(Align::Min), |ui| {
                        ui.spacing_mut().item_spacing.x = 16.0;
                        for &look in row.links.iter().rev() {
                            if link(ui, look.label()) {
                                pressed = Some(Press::Look(look));
                            }
                        }
                    });
                }
                ui.add_space(12.0);
            });
        }
    });
    pressed
}

impl App {
    pub(super) fn check_row(&mut self, ui: &mut Ui, key: &str, id: &str, row: &Row) -> Option<Press> {
        let (head, output) = (format!("{key}:{id}"), |n: usize| format!("{key}-output:{id}:{n}"));
        let failing = |n: usize| row.lines.get(n).is_some_and(|line| line.mark == Mark::Bad);
        let open = self.tool_open_default(&head, false);
        let pressed = show(ui, ui.make_persistent_id((key, id)), row, open, |n| self.tool_open_default(&output(n), failing(n)))?;
        match pressed {
            Press::Row => {
                self.toggle_tool_default(&head, false, true);
            }
            Press::Output(n) => {
                self.toggle_tool_default(&output(n), failing(n), true);
            }
            other => return Some(other),
        }
        None
    }

    pub(super) fn check_card(&mut self, ui: &mut Ui, t: &Thread, item: &Item) {
        let mut row = crate::core::checks::row(t, item, self.core.checking(&item.id));
        if self.in_side_chat {
            (row.act, row.links) = (None, vec![]);
        }
        match self.check_row(ui, "check", &item.id, &row) {
            Some(Press::Act(Act::Cancel)) => self.core.cancel_check(&t.id),
            Some(Press::Act(Act::Fix)) => {
                self.core.fix_check(&t.id, &item.id);
            }
            Some(Press::Look(look)) => {
                if !self.core.rerun_check(&t.id, &item.id, look) {
                    self.toast_as(super::toast::Tone::Warn, if look == Look::Again { "That check can't run right now" } else { "No other agent is free to review. Check Settings > Agents" });
                }
            }
            Some(Press::Review) => {
                if let Some(review) = crate::core::checks::review_of(&t.items, &item.id) {
                    self.open_review(t.id.clone(), review.id.clone());
                }
            }
            _ => {}
        }
    }

    pub(super) fn opened_pull_row(&mut self, ui: &mut Ui, item: &Item, url: &str) {
        let (opened, title) = item.text.split_once(" · ").unwrap_or((item.text.as_str(), ""));
        let mut open = false;
        ui.spacing_mut().item_spacing.y = 0.0;
        hairline(ui);
        flat_row(
            ui,
            |ui| open = !self.in_side_chat && link(ui, "Open"),
            |ui| {
                row_mark(ui, icon::GIT_PULL_REQUEST, p().good);
                ui.add(egui::Label::new(RichText::new(opened).color(p().text)).selectable(false));
                ui.add(egui::Label::new(RichText::new(title).size(13.0).color(p().muted)).truncate().selectable(false));
            },
        );
        hairline(ui);
        if open {
            self.open_pull(url.to_string());
        }
    }

    pub(super) fn changed_card(&mut self, ui: &mut Ui, t: &Thread) {
        let Some(changed) = t.harness.changed.filter(|c| c.turn == t.turn && !t.busy() && !self.in_side_chat) else { return };
        card(p().raised).shadow(lift()).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.set_min_height(28.0);
                ui.spacing_mut().item_spacing.x = 8.0;
                ui.label(ico(icon::GIT_DIFF).color(p().muted));
                let files = if changed.files == 1 { "1 file changed".into() } else { format!("{} files changed", changed.files) };
                ui.label(RichText::new(files).font(medium(13.5)).color(p().text));
                if changed.added + changed.removed > 0 {
                    ui.label(RichText::new(format!("+{}", changed.added)).font(mono(12.0)).color(p().added()));
                    ui.label(RichText::new(format!("−{}", changed.removed)).font(mono(12.0)).color(p().removed()));
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let review = ui.add(secondary_button("Review"));
                    self.hot.insert("turn-review", review.rect);
                    if review.clicked() {
                        self.editor.tab = super::changes::RightTab::Changes;
                        self.show_changes = true;
                    }
                });
            });
        });
    }

}

#[cfg(test)]
mod goal_tests {
    use super::*;

    #[test]
    fn stored_goal_notices_keep_the_command_and_show_each_round_against_its_goal() {
        let set = Item::new(Kind::Notice, "Goal set: lower `./bench.sh` to 40. leo measures it after each turn");
        let mut goal = None;
        GoalSetup::observe(&mut goal, &set);
        assert_eq!(goal.unwrap().command, "./bench.sh");
        let baseline = goal_round("Metric 61 · best 61 · iteration 1/10", goal).unwrap();
        assert_eq!(baseline.title, "Baseline");
        let better = goal_round("Metric 61 -> 52 · best 52 · iteration 2/10", goal).unwrap();
        assert_eq!((better.title.as_str(), better.values.as_str(), better.progress.as_str()), ("Round 1 of 10", "61 → 52", "12 to go"));
        assert_eq!(better.mark, icon::ARROW_DOWN);
        assert!(better.tone == Tone::Good);
        let worse = goal_round("Metric 52 -> 55 · best 52 · iteration 3/10", goal).unwrap();
        assert_eq!(worse.mark, icon::ARROW_UP);
        assert!(worse.tone == Tone::Bad);
        let raise = GoalSetup::parse("raise `echo `./bench.sh`` to 60").unwrap();
        assert_eq!(raise.command, "echo `./bench.sh`");
        let reached = goal_round("Metric 52 -> 61 · best 61 · iteration 2/10. Stopped: target reached", Some(raise)).unwrap();
        assert!(reached.tone == Tone::Good);
        assert_eq!(reached.progress, "Target reached");
        assert!(goal_round("Metric failed: no result", goal).is_none());
    }
}
