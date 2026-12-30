use super::*;
use super::settings::quiet;
use crate::core::checks::{fix_request, ran_follow_up, shown_ran_checks};
use crate::state::{Checked, ReviewBy};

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

pub(super) struct Line<'a> {
    pub tone: Tone,
    pub command: &'a str,
    pub meta: String,
    pub log: &'a str,
}

pub(super) struct Verdict<'a> {
    pub by: Provider,
    pub tone: Tone,
    pub meta: String,
    pub note: &'a str,
    pub openable: bool,
}

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Press {
    Rerun,
    Send,
    Cancel,
    OpenReview,
}

pub(super) fn check_state(item: &Item, running: bool) -> (Line<'_>, Tone, Option<Provider>) {
    let Kind::Check { state, ms, then } = item.kind else {
        return (Line { tone: Tone::Quiet, command: &item.text, meta: String::new(), log: "" }, Tone::Quiet, None);
    };
    let (tone, meta, log) = match state {
        Checked::Running if running => (Tone::Running, "running".into(), ""),
        Checked::Running | Checked::Stopped => (Tone::Quiet, "stopped".into(), item.detail.as_str()),
        Checked::Passed => (Tone::Good, took(ms), item.detail.as_str()),
        Checked::Failed => {
            let (why, out) = item.detail.split_once('\n').unwrap_or((item.detail.as_str(), ""));
            (Tone::Bad, why.to_string(), out)
        }
    };
    (Line { tone, command: &item.text, meta, log }, tone, then)
}

fn took(ms: u64) -> String {
    match ms / 1000 {
        s if s < 60 => format!("{}.{}s", s, ms % 1000 / 100),
        s => format!("{}m {:02}s", s / 60, s % 60),
    }
}

pub(super) fn verdict<'a>(by: Provider, state: Reviewed, running: bool, note: &'a str, data: Option<&crate::core::ReviewData>) -> Verdict<'a> {
    let (tone, meta) = match state {
        Reviewed::Running if running => (Tone::Running, "Reviewing".into()),
        Reviewed::Running => (Tone::Quiet, "Stopped".into()),
        Reviewed::Found(0) => (Tone::Good, "No issues".into()),
        Reviewed::Found(n) => {
            let label = data.map(|d| {
                let (bugs, risks, notes) = d.counts();
                if bugs + risks + notes == 0 {
                    return "No issues".into();
                }
                let parts: Vec<String> = [
                    (bugs, "bug", "bugs"),
                    (risks, "risk", "risks"),
                    (notes, "note", "notes"),
                ]
                .into_iter()
                .filter(|&(count, ..)| count > 0)
                .map(|(count, one, many)| format!("{count} {}", if count == 1 { one } else { many }))
                .collect();
                parts.join(" · ")
            }).unwrap_or_else(|| if n == 1 { "1 comment".into() } else { format!("{n} comments") });
            let tone = if label == "No issues" { Tone::Good } else { Tone::Warn };
            (tone, label)
        }
        Reviewed::Failed => (Tone::Bad, "Failed".into()),
    };
    Verdict { by, tone, meta, note: if state == Reviewed::Failed { note } else { "" }, openable: data.is_some() }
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

pub(super) fn show(
    ui: &mut Ui,
    id: egui::Id,
    lines: &[Line],
    review: Option<Verdict>,
    rerun: bool,
    buttons: &[(Press, String)],
) -> Option<Press> {
    let mut pressed = None;
    ui.scope(|ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        ui.set_width(ui.available_width());
        for (n, line) in lines.iter().enumerate() {
            if row(ui, id.with(n), line, rerun && n == 0) {
                pressed = Some(Press::Rerun);
            }
        }
        if let Some(review) = review {
            hairline(ui);
            let rect = flat_row(
                ui,
                |ui| {
                    if review.openable {
                        ui.label(ico(icon::ARROW_RIGHT).size(12.0).color(p().link));
                        ui.label(RichText::new("Open review").font(medium(12.0)).color(p().link));
                    }
                    ui.label(RichText::new(&review.meta).size(12.0).color(review.tone.color()));
                },
                |ui| {
                    ui.allocate_ui_with_layout(egui::vec2(28.0, 20.0), Layout::centered_and_justified(egui::Direction::LeftToRight), |ui| {
                        ui.add(provider_logo(review.by, 16.0));
                    });
                    ui.add(egui::Label::new(RichText::new(format!("{} review", review.by.short_label())).color(p().text)).truncate().selectable(false));
                },
            );
            if review.openable {
                let hit = ui.interact(rect, id.with("open-review"), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
                hit.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, "Open review"));
                if hit.hovered() || hit.has_focus() {
                    ui.painter().rect_filled(rect, 6, p().wash);
                }
                if hit.clicked() {
                    pressed = Some(Press::OpenReview);
                }
            }
            if !review.note.is_empty() {
                ui.add(egui::Label::new(RichText::new(review.note).size(12.0).color(p().muted)).wrap());
                ui.add_space(10.0);
            }
        }
        if !buttons.is_empty() {
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    for (press, label) in buttons.iter().rev() {
                        let button = if matches!(press, Press::Send) { primary_button(label) } else { secondary_button(label) };
                        if ui.add(button).clicked() {
                            pressed = Some(*press);
                        }
                    }
                });
            });
            ui.add_space(10.0);
        }
    });
    pressed
}

fn row(ui: &mut Ui, id: egui::Id, line: &Line, rerun: bool) -> bool {
    let log = line.log.trim_end();
    let fail = line.tone == Tone::Bad;
    let open = !log.is_empty() && ui.data_mut(|d| *d.get_temp_mut_or(id, fail));
    let openness = disclosure_openness(ui.ctx(), id, open);
    let color = if line.tone == Tone::Running { p().orange } else { line.tone.color() };
    let (title, mark) = match line.tone {
        Tone::Good => ("Checks passed", icon::CHECK_CIRCLE),
        Tone::Bad => ("Checks failed", icon::X_CIRCLE),
        Tone::Warn => ("Checks", icon::WARNING_CIRCLE),
        Tone::Running => ("Checks", icon::CIRCLE_NOTCH),
        Tone::Quiet => ("Checks stopped", icon::MINUS_CIRCLE),
    };
    let mut again: Option<egui::Response> = None;
    let rect = flat_row(
        ui,
        |ui| {
            let (caret, _) = ui.allocate_exact_size(egui::vec2(14.0, 18.0), Sense::hover());
            if !log.is_empty() {
                disclosure_caret(ui, caret, openness, p().faint, 13.0);
            }
            if rerun {
                again = Some(icon_button(ui, icon::ARROWS_CLOCKWISE, "Run again", false, true).on_hover_text("Run again"));
            }
            if line.tone == Tone::Running {
                ui.add(egui::Label::new(RichText::new(&line.meta).size(12.0).color(color)).selectable(false));
                blot(ui, 12.0, color);
            } else if line.tone != Tone::Quiet {
                let ink = if fail { color } else { p().faint };
                ui.add(egui::Label::new(RichText::new(&line.meta).size(12.0).color(ink)).selectable(false));
            }
        },
        |ui| {
            row_mark(ui, mark, color);
            ui.add(egui::Label::new(RichText::new(title).color(p().text)).selectable(false));
            ui.add(egui::Label::new(RichText::new(line.command).font(code_mono(12.0)).color(p().faint)).truncate().selectable(false));
        },
    );
    let mut pressed = again.as_ref().is_some_and(|r| r.clicked());
    if !log.is_empty() {
        let response = ui.interact(rect, id.with("head"), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
        response.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::CollapsingHeader, true, open, line.command));
        if response.has_focus() {
            ui.painter().rect_stroke(rect, 6, Stroke::new(2.0, p().text), egui::StrokeKind::Inside);
        }
        let over = |at: Option<egui::Pos2>| at.zip(again.as_ref()).is_some_and(|(at, button)| button.rect.contains(at));
        if response.clicked() {
            if over(response.interact_pointer_pos()) {
                pressed = true;
            } else {
                ui.data_mut(|d| d.insert_temp(id, !open));
            }
        }
        if !over(response.hover_pos()) {
            response.on_hover_text(line.command);
        }
        disclosure_body(ui, id, open, |ui| {
            let lines: Vec<(&str, Color32, Option<Color32>)> = log.lines().map(|l| (l, p().muted, None)).collect();
            code_box(ui, id.with("log"), &lines);
            ui.add_space(10.0);
        });
    }
    pressed
}

impl App {
    pub(super) fn check_card(&mut self, ui: &mut Ui, t: &Thread, run: &[&Item]) {
        let item = run[0];
        let running = self.core.checking(&item.id);
        let (line, tone, then) = check_state(item, running);
        let review_item = run.get(1).copied().filter(|r| matches!(r.kind, Kind::Review { .. }));
        let review_id = review_item.map(|r| r.id.clone());
        let review_data = review_item.map(|r| r.review());
        let review = review_item.and_then(|r| match r.kind {
            Kind::Review { by, state } => Some(verdict(by, state, self.core.reviewing(&r.id), &r.detail, review_data.as_ref())),
            _ => None,
        }).or_else(|| then.filter(|_| tone != Tone::Good).map(|by| Verdict { by, tone: Tone::Quiet, meta: "Waiting for the check".into(), note: "", openable: false }));
        let idle = !t.busy() && !self.in_side_chat;
        let mut buttons = Vec::new();
        if running {
            buttons.push((Press::Cancel, "Cancel".to_string()));
        } else if idle && tone == Tone::Bad {
            buttons.push((Press::Rerun, "Re-run".to_string()));
            buttons.push((Press::Send, format!("Send to {}", t.provider.short_label())));
        }
        let rerun = idle && !running && tone != Tone::Bad;
        match show(ui, ui.make_persistent_id(("check", &item.id)), &[line], review, rerun, &buttons) {
            Some(Press::Rerun) => self.core.rerun_check(&t.id, &item.id),
            Some(Press::Cancel) => self.core.cancel_check(&t.id),
            Some(Press::Send) => {
                let (line, ..) = check_state(item, false);
                self.core.send(&t.id, &fix_request(&item.text, line.log));
            }
            Some(Press::OpenReview) => {
                if let Some(id) = review_id {
                    self.open_review(t.id.clone(), id);
                }
            }
            _ => {}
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
                    ui.label(RichText::new(format!("+{}", changed.added)).font(mono(12.0)).color(p().good));
                    ui.label(RichText::new(format!("−{}", changed.removed)).font(mono(12.0)).color(p().bad));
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

    pub(super) fn ran_card(&mut self, ui: &mut Ui, t: &Thread) {
        if self.in_side_chat {
            return;
        }
        let ran = shown_ran_checks(t);
        if ran.is_empty() {
            return;
        }
        let lines: Vec<Line> = ran.iter().map(|r| match (r.stale, r.failed) {
            (true, _) => Line { tone: Tone::Warn, command: r.command, meta: "files changed since".into(), log: r.output },
            (false, true) => Line { tone: Tone::Bad, command: r.command, meta: "failed".into(), log: r.output },
            (false, false) => Line { tone: Tone::Good, command: r.command, meta: "passed".into(), log: r.output },
        }).collect();
        let failed = ran.iter().any(|r| r.failed && !r.stale);
        let stale = ran.iter().any(|r| r.stale);
        let buttons: Vec<(Press, String)> = if failed {
            vec![(Press::Send, format!("Send to {}", t.provider.short_label()))]
        } else if stale {
            vec![(Press::Send, "Run them again".to_string())]
        } else {
            vec![]
        };
        hairline(ui);
        if show(ui, ui.make_persistent_id(("ran", &t.id, t.turn)), &lines, None, false, &buttons).is_some()
            && let Some(message) = ran_follow_up(&ran)
        {
            self.core.send(&t.id, &message);
        }
    }

    pub(super) fn checks_chip(&mut self, ui: &mut Ui, t: &Thread) {
        if t.is_worker() || t.scout || t.walled || t.is_side_chat() || self.in_side_chat || ui.available_width() < 80.0 {
            return;
        }
        let Some(default) = self.core.lock().project(&t.project).map(|p| p.checks.clone()) else { return };
        let current = t.harness.once.clone().unwrap_or_else(|| default.clone());
        let button = toggle_button(ui, icon::CHECK_CIRCLE, "Checks after this message", "Checks", !current.is_off());
        self.hot.insert("checks-chip", button.rect);
        egui::Popup::menu(&button).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside).show(|ui| {
            ui.set_width(320.0);
            Frame::new().inner_margin(Margin::same(10)).show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 8.0;
                let mut next = current.clone();
                let id = egui::Id::new(("checks-once", &t.id));
                let mut command = ui.data(|d| d.get_temp::<String>(id)).unwrap_or_else(|| {
                    if current.command.is_empty() { default.command.clone() } else { current.command.clone() }
                });
                let mut on = !current.command.is_empty();
                let mut focus = false;
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Check").font(medium(13.0)).color(p().text));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if switch(ui, "Run a check", &mut on) {
                            next.command = if on { command.trim().to_string() } else { String::new() };
                            focus = on && next.command.is_empty();
                        }
                    });
                });
                let edit = egui::TextEdit::singleline(&mut command).id(id.with("field")).font(mono(12.5)).hint_text("npm test");
                let response = ui.add(text_field(edit).desired_width(f32::INFINITY));
                if focus {
                    response.request_focus();
                }
                if response.changed() {
                    next.command = command.trim().to_string();
                }
                ui.data_mut(|d| d.insert_temp(id, command));
                ui.label(RichText::new("Review").font(medium(13.0)).color(p().text));
                choice(ui, &mut next.review, &ReviewBy::ALL.map(|by| (by, by.label())));
                quiet(ui, "This message only. Set the default in project settings.", p().muted);
                if next != current {
                    self.core.set_checks_once(&t.id, (next != default).then_some(next));
                }
            });
        });
    }
}
