use super::*;
use crate::core::{Finding, ReviewData, ReviewFile, Severity};
use egui::{pos2, vec2};

const MAX_PAGE_WIDTH: f32 = 920.0;

type FindingKey = (String, usize, String);

pub(super) struct ReviewPage {
    pub(super) thread: String,
    pub(super) item: String,
    open_files: HashMap<String, bool>,
    open_notes: HashMap<String, bool>,
    sent: HashSet<FindingKey>,
    scroll_to: Option<String>,
}

impl ReviewPage {
    pub(super) fn new(thread: String, item: String) -> Self {
        Self {
            thread,
            item,
            open_files: HashMap::new(),
            open_notes: HashMap::new(),
            sent: HashSet::new(),
            scroll_to: None,
        }
    }
}

enum Action {
    Fix(Finding),
    Ask(Finding),
    Dismiss(Finding),
    Copy(String),
    JumpFile(String),
}

pub(super) fn severity_style(severity: Severity) -> (&'static str, &'static str, Color32, Color32) {
    match severity {
        Severity::Bug => ("Bug", "Bugs", p().bad, p().bad.gamma_multiply(0.12)),
        Severity::Risk => ("Risk", "Risks", p().warn, p().warn.gamma_multiply(0.12)),
        Severity::Note => ("Note", "Notes", p().link, p().link.gamma_multiply(0.12)),
    }
}

pub(super) fn severity_count_chip(ui: &mut Ui, severity: Severity, count: usize) {
    let (one, many, fg, bg) = severity_style(severity);
    let text = format!("{count} {}", if count == 1 { one } else { many });
    chip(ui, &text, fg, bg);
}

pub(super) fn muted_count_chip(ui: &mut Ui, severity: Severity, count: usize) {
    let (one, many, ..) = severity_style(severity);
    let text = format!("{count} {}", if count == 1 { one } else { many });
    chip(ui, &text, p().muted, p().tint);
}

fn plural(n: usize) -> &'static str {
    if n == 1 { "" } else { "s" }
}

fn finding_key(f: &Finding) -> FindingKey {
    (f.path.clone(), f.line, f.note.clone())
}

fn fix_message(f: &Finding) -> String {
    let mut msg = format!("Fix this review finding in `{}:{}`", f.path, f.line);
    if !f.title.is_empty() {
        msg.push_str(&format!(" — {}", f.title));
    }
    msg.push_str(":\n\n");
    if !f.text.is_empty() {
        msg.push_str(&format!("```\n{}\n```\n\n", f.text));
    }
    msg.push_str(&f.note);
    if let Some(suggestion) = f.suggestion.as_deref().filter(|s| !s.is_empty()) {
        msg.push_str(&format!("\n\nSuggested change:\n```\n{suggestion}\n```"));
    }
    msg
}

fn ask_quote(f: &Finding) -> String {
    let mut q = format!("`{}:{}`", f.path, f.line);
    if !f.title.is_empty() {
        q.push_str(&format!(" — {}", f.title));
    }
    if !f.text.is_empty() {
        q.push_str(&format!("\n`{}`", f.text));
    }
    if !f.note.is_empty() {
        q.push_str(&format!("\n{}", f.note));
    }
    q
}

fn effective_files(data: &ReviewData) -> Vec<ReviewFile> {
    let mut files = data.files.clone();
    for c in &data.comments {
        if !files.iter().any(|f| f.path == c.path) {
            files.push(ReviewFile { path: c.path.clone(), ..Default::default() });
        }
    }
    files
}

fn matches_line(c: &Finding, nums: (usize, usize)) -> bool {
    let target = if c.new_side { nums.1 } else { nums.0 };
    target > 0 && c.line == target
}

fn file_open_default(file: &ReviewFile, comments: &[&Finding], first: bool, has_any_primary: bool) -> bool {
    if comments.iter().any(|c| c.severity != Severity::Note) {
        return true;
    }
    if !has_any_primary && first && !file.lines.is_empty() {
        return true;
    }
    false
}

fn action_pill(ui: &mut Ui, glyph: &str, label: &str, fg: Color32, bg: Color32, border: Color32) -> egui::Response {
    let enabled = ui.is_enabled();
    let ink = if enabled { fg } else { fg.gamma_multiply(0.55) };
    let icon_g = ui.painter().layout_no_wrap(glyph.to_string(), icon_font(12.5), ink);
    let text_g = ui.painter().layout_no_wrap(label.to_string(), medium(12.0), ink);
    let gap = 5.0;
    let width = 9.0 + icon_g.size().x + gap + text_g.size().x + 9.0;
    let (rect, resp) = ui.allocate_exact_size(vec2(width, 26.0), if enabled { Sense::click() } else { Sense::hover() });
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, enabled, label));
    let hov = motion_linear(ui.ctx(), resp.id.with("hov"), enabled && resp.hovered(), MOTION_HOVER);
    let fill = if bg == Color32::TRANSPARENT {
        p().wash.gamma_multiply(hov)
    } else if enabled {
        bg
    } else {
        bg.gamma_multiply(0.55)
    };
    if fill != Color32::TRANSPARENT {
        ui.painter().rect_filled(rect, 7, fill);
    }
    let stroke = if enabled && resp.hovered() && bg != Color32::TRANSPARENT {
        Stroke::new(1.0, border)
    } else if resp.has_focus() {
        Stroke::new(2.0, p().text)
    } else {
        Stroke::NONE
    };
    if stroke != Stroke::NONE {
        ui.painter().rect_stroke(rect, 7, stroke, egui::StrokeKind::Inside);
    }
    let start_x = rect.center().x - (icon_g.size().x + gap + text_g.size().x) * 0.5;
    let icon_pos = pos2(start_x, rect.center().y - icon_g.mesh_bounds.center().y);
    let text_pos = pos2(start_x + icon_g.size().x + gap, rect.center().y - text_g.mesh_bounds.center().y);
    ui.painter().galley(icon_pos, icon_g, ink);
    ui.painter().galley(text_pos, text_g, ink);
    if enabled {
        resp.on_hover_cursor(egui::CursorIcon::PointingHand)
    } else {
        resp
    }
}

fn reviewer_pill(ui: &mut Ui, by: Provider) {
    Frame::new()
        .fill(p().tint)
        .corner_radius(6)
        .inner_margin(Margin::symmetric(8, 4))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 5.0;
                ui.add(provider_logo(by, 13.0));
                ui.label(RichText::new(by.short_label()).size(12.0).color(p().muted));
            });
        });
}

fn verdict_badge(ui: &mut Ui, bg: Color32, draw: impl FnOnce(&mut Ui)) {
    let (rect, _) = ui.allocate_exact_size(vec2(28.0, 28.0), Sense::hover());
    ui.painter().rect_filled(rect, 8, bg);
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(rect).layout(Layout::centered_and_justified(egui::Direction::LeftToRight)));
    draw(&mut child);
}

fn summary_card(
    ui: &mut Ui,
    by: Provider,
    state: Reviewed,
    running: bool,
    detail: &str,
    data: &ReviewData,
    files: &[ReviewFile],
    actions: &mut Vec<Action>,
) {
    let (bugs, risks, notes) = data.counts();
    let total_open = bugs + risks + notes;
    let file_count = files.len();
    let edge = if state == Reviewed::Failed {
        Stroke::new(1.0, p().bad.gamma_multiply(0.32))
    } else {
        Stroke::new(1.0, p().line.gamma_multiply(0.7))
    };

    card(p().raised)
        .shadow(lift())
        .stroke(edge)
        .inner_margin(Margin::symmetric(20, 18))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 14.0;

            ui.horizontal(|ui| {
                ui.with_layout(Layout::right_to_left(Align::Min), |ui| {
                    reviewer_pill(ui, by);
                    ui.with_layout(Layout::left_to_right(Align::Min), |ui| {
                        ui.vertical(|ui| {
                            ui.spacing_mut().item_spacing.y = 5.0;
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 10.0;
                                match state {
                                    Reviewed::Running if running => {
                                        verdict_badge(ui, p().agent.gamma_multiply(0.14), |ui| {
                                            let a = breathe(ui.ctx());
                                            let (dot, _) = ui.allocate_exact_size(vec2(10.0, 10.0), Sense::hover());
                                            ui.painter().circle_filled(dot.center(), 4.5, p().agent.gamma_multiply(a));
                                        });
                                        ui.add(egui::Label::new(RichText::new("Reviewing changes…").font(medium(15.5)).color(p().text)).wrap());
                                    }
                                    Reviewed::Running => {
                                        verdict_badge(ui, p().tint, |ui| {
                                            ui.label(ico(icon::MINUS_CIRCLE).size(15.0).color(p().muted));
                                        });
                                        ui.add(egui::Label::new(RichText::new("Review stopped").font(medium(15.5)).color(p().text)).wrap());
                                    }
                                    Reviewed::Failed => {
                                        verdict_badge(ui, p().bad.gamma_multiply(0.14), |ui| {
                                            ui.label(ico(icon::WARNING_CIRCLE).size(15.0).color(p().bad));
                                        });
                                        ui.add(egui::Label::new(RichText::new("Couldn’t finish review").font(medium(15.5)).color(p().text)).wrap());
                                    }
                                    Reviewed::Found(0) => {
                                        verdict_badge(ui, p().good.gamma_multiply(0.14), |ui| {
                                            ui.label(ico(icon::CHECK_CIRCLE).size(15.0).color(p().good));
                                        });
                                        ui.add(egui::Label::new(RichText::new("No issues found").font(medium(15.5)).color(p().text)).wrap());
                                    }
                                    Reviewed::Found(_) => {
                                        let (bg, fg, mark, title) = if bugs > 0 {
                                            (p().bad.gamma_multiply(0.14), p().bad, icon::WARNING_CIRCLE, "Needs attention")
                                        } else if risks > 0 {
                                            (p().warn.gamma_multiply(0.14), p().warn, icon::WARNING, "Worth a look")
                                        } else {
                                            (p().good.gamma_multiply(0.14), p().good, icon::CHECK_CIRCLE, "Looks good")
                                        };
                                        verdict_badge(ui, bg, |ui| {
                                            ui.label(ico(mark).size(15.0).color(fg));
                                        });
                                        ui.add(egui::Label::new(RichText::new(title).font(medium(15.5)).color(p().text)).wrap());
                                    }
                                }
                            });
                            let sub = match state {
                                Reviewed::Running if running && file_count > 0 => {
                                    format!("{} is reading {file_count} file{} · read only", by.short_label(), plural(file_count))
                                }
                                Reviewed::Running if running => format!("{} is reading the changes · read only", by.short_label()),
                                Reviewed::Running => "Stopped before finishing · read only".into(),
                                Reviewed::Failed => "Nothing was reviewed · diff unchanged".into(),
                                Reviewed::Found(_) if file_count > 0 => format!("{file_count} file{} · read only", plural(file_count)),
                                Reviewed::Found(_) => "read only".into(),
                            };
                            ui.add(egui::Label::new(RichText::new(sub).size(12.5).color(p().muted)).wrap());
                        });
                    });
                });
            });

            match state {
                Reviewed::Failed => {
                    if !detail.trim().is_empty() {
                        ui.add(egui::Label::new(RichText::new(detail.trim()).size(13.0).color(p().muted)).selectable(true).wrap());
                    }
                }
                Reviewed::Running if running => {
                    ui.painter().hline(ui.available_rect_before_wrap().x_range(), ui.cursor().min.y - 7.0, Stroke::new(1.0, p().line));
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 8.0;
                        if files.is_empty() {
                            ui.label(RichText::new("Waiting for reviewer to read the diff…").size(12.5).color(p().muted));
                        } else {
                            for file in files {
                                ui.horizontal(|ui| {
                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                        ui.label(RichText::new("reading").size(12.0).color(p().agent));
                                        ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                                            let a = breathe(ui.ctx());
                                            let (dot, _) = ui.allocate_exact_size(vec2(10.0, 12.0), Sense::hover());
                                            ui.painter().circle_filled(dot.center(), 3.0, p().agent.gamma_multiply(a));
                                            ui.add(egui::Label::new(RichText::new(&file.path).font(code_mono(12.0)).color(p().text)).truncate());
                                        });
                                    });
                                });
                            }
                        }
                    });
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 6.0;
                        ui.label(ico(icon::LOCK).size(12.0).color(p().faint));
                        ui.label(RichText::new("No writes, hooks, or network").size(11.5).color(p().faint));
                    });
                }
                Reviewed::Running => {}
                Reviewed::Found(0) => {
                    let body = if !data.summary.is_empty() {
                        data.summary.as_str()
                    } else {
                        "No issues were found in the reviewed lines."
                    };
                    ui.add(egui::Label::new(RichText::new(body).size(13.5).color(p().text)).wrap());
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
                        chip(ui, "0 Bugs", p().good, p().good.gamma_multiply(0.12));
                        muted_count_chip(ui, Severity::Risk, 0);
                        muted_count_chip(ui, Severity::Note, 0);
                    });
                }
                Reviewed::Found(_) => {
                    let body = if !data.summary.is_empty() {
                        data.summary.as_str()
                    } else if total_open == 0 {
                        "All flagged findings are dismissed."
                    } else {
                        ""
                    };
                    if !body.is_empty() {
                        ui.add(egui::Label::new(RichText::new(body).size(13.5).color(p().text)).wrap());
                    }
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
                        if bugs > 0 { severity_count_chip(ui, Severity::Bug, bugs); } else { muted_count_chip(ui, Severity::Bug, 0); }
                        if risks > 0 { severity_count_chip(ui, Severity::Risk, risks); } else { muted_count_chip(ui, Severity::Risk, 0); }
                        if notes > 0 { severity_count_chip(ui, Severity::Note, notes); } else { muted_count_chip(ui, Severity::Note, 0); }
                    });
                }
            }

            if matches!(state, Reviewed::Found(_)) && !files.is_empty() {
                ui.painter().hline(ui.available_rect_before_wrap().x_range(), ui.cursor().min.y - 7.0, Stroke::new(1.0, p().line));
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 2.0;
                    ui.label(RichText::new("WHAT CHANGED").font(medium(11.0)).color(p().faint));
                    ui.add_space(2.0);
                    let row_w = ui.available_width();
                    let show_desc = row_w >= 460.0;
                    for file in files {
                        let file_comments: Vec<&Finding> = data.comments.iter().filter(|c| c.path == file.path).collect();
                        let (rect, resp) = ui.allocate_exact_size(vec2(row_w, 30.0), Sense::click());
                        resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, &file.path));
                        let bg = row_fill(ui, &resp, false);
                        if bg != Color32::TRANSPARENT {
                            ui.painter().rect_filled(rect, 8, bg);
                        }
                        let inner = rect.shrink2(vec2(8.0, 0.0));
                        let mut rui = ui.new_child(egui::UiBuilder::new().max_rect(inner).layout(Layout::left_to_right(Align::Center)));
                        rui.spacing_mut().item_spacing.x = 12.0;
                        rui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            ui.spacing_mut().item_spacing.x = 10.0;
                            let (dots_r, _) = ui.allocate_exact_size(vec2(34.0, 16.0), Sense::hover());
                            if file_comments.is_empty() {
                                let g = ui.painter().layout_no_wrap(icon::CHECK.into(), icon_font(12.5), p().good);
                                let at = pos2(dots_r.right() - g.size().x, dots_r.center().y - g.mesh_bounds.center().y);
                                ui.painter().galley(at, g, p().good);
                            } else {
                                let mut x = dots_r.right() - 4.0;
                                for c in file_comments.iter().rev().take(4) {
                                    let (_, _, col, _) = severity_style(c.severity);
                                    ui.painter().circle_filled(pos2(x, dots_r.center().y), 3.5, col);
                                    x -= 9.0;
                                }
                            }
                            if file.added > 0 || file.removed > 0 {
                                ui.label(line_counts(file.added, file.removed));
                            }
                            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                                ui.spacing_mut().item_spacing.x = 12.0;
                                let path_w = if show_desc { (inner.width() * 0.34).clamp(110.0, 220.0) } else { ui.available_width() };
                                ui.allocate_ui_with_layout(vec2(path_w, inner.height()), Layout::left_to_right(Align::Center), |ui| {
                                    ui.set_max_width(path_w);
                                    ui.add(egui::Label::new(RichText::new(&file.path).font(code_mono(12.0)).color(p().text)).truncate().selectable(false));
                                });
                                if show_desc && !file.summary.is_empty() {
                                    ui.add(egui::Label::new(RichText::new(&file.summary).size(12.5).color(p().muted)).truncate().selectable(false));
                                }
                            });
                        });
                        if resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                            actions.push(Action::JumpFile(file.path.clone()));
                        }
                    }
                });
            }
        });
}

fn suggestion_box(ui: &mut Ui, id: egui::Id, before: &str, after: &str, actions: &mut Vec<Action>) {
    Frame::new()
        .fill(p().code_bg)
        .stroke(Stroke::new(1.0, p().line))
        .corner_radius(9)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 0.0;
            Frame::new().inner_margin(Margin::symmetric(10, 5)).show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Suggested change").font(medium(11.0)).color(p().faint));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let copy = action_pill(ui, icon::COPY, "Copy", p().muted, Color32::TRANSPARENT, Color32::TRANSPARENT);
                        if copy.on_hover_text("Copy suggested change").clicked() {
                            actions.push(Action::Copy(after.to_string()));
                        }
                    });
                });
            });
            ui.painter().hline(ui.available_rect_before_wrap().x_range(), ui.cursor().min.y, Stroke::new(1.0, p().line));
            egui::ScrollArea::horizontal().id_salt(id).auto_shrink([false, true]).show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                ui.spacing_mut().item_spacing.y = 0.0;
                if !before.is_empty() {
                    for line in before.lines() {
                        Frame::new().fill(p().bad.gamma_multiply(0.10)).inner_margin(Margin::symmetric(10, 2)).show(ui, |ui| {
                            ui.set_min_width(ui.available_width());
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 8.0;
                                ui.label(RichText::new("−").font(code_mono(11.5)).color(p().bad));
                                ui.add(egui::Label::new(RichText::new(line).font(code_mono(11.5)).color(p().text)).extend());
                            });
                        });
                    }
                }
                for line in after.lines() {
                    Frame::new().fill(p().good.gamma_multiply(0.10)).inner_margin(Margin::symmetric(10, 2)).show(ui, |ui| {
                        ui.set_min_width(ui.available_width());
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 8.0;
                            ui.label(RichText::new("+").font(code_mono(11.5)).color(p().good));
                            ui.add(egui::Label::new(RichText::new(line).font(code_mono(11.5)).color(p().text)).extend());
                        });
                    });
                }
            });
        });
}

fn finding_card(
    ui: &mut Ui,
    id: egui::Id,
    by: Provider,
    finding: &Finding,
    idle: bool,
    sent: bool,
    actions: &mut Vec<Action>,
) {
    let (sev_label, _, sev_fg, sev_bg) = severity_style(finding.severity);
    let stripe_color = if sent { p().good } else { sev_fg };
    let width = ui.available_width();
    let frame = Frame::new()
        .fill(p().raised)
        .stroke(Stroke::new(1.0, p().line.gamma_multiply(0.85)))
        .corner_radius(12)
        .inner_margin(Margin { left: 17, right: 15, top: 13, bottom: 13 });
    let drawn = frame.show(ui, |ui| {
        ui.set_width((width - 34.0).max(120.0));
        ui.spacing_mut().item_spacing.y = 9.0;

        ui.horizontal(|ui| {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.label(RichText::new(format!("{} · L{}", by.short_label(), finding.line)).font(mono(11.5)).color(p().faint));
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    ui.add(provider_logo(by, 14.0));
                    if sent {
                        chip(ui, "Sent to agent", p().good, p().good.gamma_multiply(0.14));
                    } else {
                        chip(ui, sev_label, sev_fg, sev_bg);
                    }
                    if !finding.title.is_empty() {
                        ui.add(egui::Label::new(RichText::new(&finding.title).font(medium(13.0)).color(p().text)).truncate());
                    }
                });
            });
        });

        ui.add(egui::Label::new(RichText::new(&finding.note).size(13.0).color(p().muted)).selectable(true).wrap());

        if let Some(suggestion) = finding.suggestion.as_deref().filter(|s| !s.is_empty()) {
            suggestion_box(ui, id.with("sugg"), &finding.text, suggestion, actions);
        }

        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
            if sent {
                let _ = action_pill(ui, icon::CHECK, "Fixing", p().good, p().good.gamma_multiply(0.14), p().good);
            } else {
                let fix = ui
                    .add_enabled_ui(idle, |ui| {
                        action_pill(ui, icon::LIGHTNING, "Fix", p().agent, p().agent.gamma_multiply(0.14), p().agent)
                    })
                    .inner
                    .on_disabled_hover_text("Wait for the agent to finish");
                if fix.clicked() {
                    actions.push(Action::Fix(finding.clone()));
                }
            }
            let ask = action_pill(ui, icon::CHAT_CIRCLE, "Ask", p().muted, Color32::TRANSPARENT, Color32::TRANSPARENT);
            if ask.clicked() {
                actions.push(Action::Ask(finding.clone()));
            }
            let dismiss = action_pill(ui, icon::X, "Dismiss", p().muted, Color32::TRANSPARENT, Color32::TRANSPARENT);
            if dismiss.clicked() {
                actions.push(Action::Dismiss(finding.clone()));
            }
        });
    });
    let card_rect = drawn.response.rect;
    let bar = egui::Rect::from_min_max(card_rect.left_top() + vec2(1.0, 6.0), pos2(card_rect.left() + 4.0, card_rect.bottom() - 6.0));
    ui.painter().rect_filled(bar, 2.0, stripe_color);
}

fn file_diff_card(
    ui: &mut Ui,
    id: egui::Id,
    by: Provider,
    file: &ReviewFile,
    comments: &[&Finding],
    open: bool,
    notes_open: bool,
    idle: bool,
    sent: &HashSet<FindingKey>,
    actions: &mut Vec<Action>,
) -> (bool, bool) {
    let mut next_open = open;
    let mut next_notes = notes_open;
    let primary: Vec<&Finding> = comments.iter().copied().filter(|c| c.severity != Severity::Note).collect();
    let notes: Vec<&Finding> = comments.iter().copied().filter(|c| c.severity == Severity::Note).collect();
    let openness = disclosure_openness(ui.ctx(), id, open);

    let card_frame = Frame::new()
        .fill(p().raised)
        .stroke(Stroke::new(1.0, p().line.gamma_multiply(0.8)))
        .corner_radius(14);
    card_frame.show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.spacing_mut().item_spacing.y = 0.0;

        let head_w = ui.available_width();
        let (head_rect, head_resp) = ui.allocate_exact_size(vec2(head_w, 42.0), Sense::click());
        head_resp.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::CollapsingHeader, true, open, &file.path));
        if head_resp.hovered() || head_resp.has_focus() {
            ui.painter().rect_filled(head_rect, CornerRadius { nw: 14, ne: 14, sw: if open { 0 } else { 14 }, se: if open { 0 } else { 14 } }, p().wash);
        }
        let inner = head_rect.shrink2(vec2(14.0, 0.0));
        let mut hui = ui.new_child(egui::UiBuilder::new().max_rect(inner).layout(Layout::left_to_right(Align::Center)));
        hui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = 10.0;
            if file.added > 0 || file.removed > 0 {
                ui.label(line_counts(file.added, file.removed));
            }
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                let (caret_r, _) = ui.allocate_exact_size(vec2(14.0, 18.0), Sense::hover());
                disclosure_caret(ui, caret_r, openness, p().faint, 12.0);
                ui.add(egui::Label::new(RichText::new(&file.path).font(code_mono(12.5)).color(p().text)).truncate().selectable(false));
                if !primary.is_empty() {
                    chip(ui, &primary.len().to_string(), p().muted, p().tint);
                }
            });
        });
        if head_resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
            next_open = !open;
        }

        disclosure_body(ui, id, open, |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            ui.painter().hline(ui.available_rect_before_wrap().x_range(), ui.cursor().min.y, Stroke::new(1.0, p().line));

            Frame::new().fill(p().page).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.spacing_mut().item_spacing.y = 0.0;
                let mut matched = vec![false; primary.len()];

                if !file.lines.is_empty() {
                    let line_count = file.lines.len().min(file.nums.len());
                    let gutter = diff::gutter_width(&file.nums[..line_count]);
                    let chunks = diff::chunks(&file.lines[..line_count]);
                    for (chunk_idx, range) in chunks.into_iter().enumerate() {
                        let header = file.lines[range.start].starts_with("@@");
                        if header {
                            Frame::new().fill(p().code_bg).inner_margin(Margin::symmetric(14, 5)).show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                ui.add(egui::Label::new(RichText::new(&file.lines[range.start]).font(code_mono(11.0)).color(p().faint)).truncate());
                            });
                            ui.painter().hline(ui.available_rect_before_wrap().x_range(), ui.cursor().min.y, Stroke::new(1.0, p().line));
                        }
                        let body = range.start + usize::from(header)..range.end;
                        let pairs = diff::pairs(&file.lines[..line_count], body.clone());
                        let marks = diff::highlights(&file.lines[..line_count], &pairs);
                        for idx in body {
                            let line = &file.lines[idx];
                            let nums = file.nums[idx];
                            let (fg, bg) = changes::diff_colors(line);
                            let mark = marks.get(&idx).map(|m| m.start + 1..m.end + 1);
                            let line_hits: Vec<usize> = primary
                                .iter()
                                .enumerate()
                                .filter(|(_, c)| matches_line(c, nums))
                                .map(|(i, _)| i)
                                .collect();
                            let stripe = line_hits.iter().find_map(|&i| {
                                (!sent.contains(&finding_key(primary[i]))).then(|| severity_style(primary[i].severity).2)
                            });
                            let row_rect = Frame::new()
                                .fill(bg)
                                .inner_margin(Margin { left: (gutter * 2.0 + 18.0).clamp(0.0, 127.0) as i8, right: 14, top: 2, bottom: 2 })
                                .show(ui, |ui| {
                                    ui.set_width(ui.available_width());
                                    egui::ScrollArea::horizontal().id_salt(id.with(("line", chunk_idx, idx))).scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden).show(ui, |ui| {
                                        ui.add(egui::Label::new(diff::code(line, fg, mark)).extend());
                                    });
                                })
                                .response
                                .rect;
                            if let Some(color) = stripe {
                                let mark_rect = egui::Rect::from_min_max(row_rect.left_top(), pos2(row_rect.left() + 3.0, row_rect.bottom()));
                                ui.painter().rect_filled(mark_rect, 0, color);
                            }
                            diff::number(ui, row_rect.left() + 6.0 + gutter, row_rect.center().y, nums.0);
                            diff::number(ui, row_rect.left() + 6.0 + gutter * 2.0, row_rect.center().y, nums.1);

                            for hit in line_hits {
                                matched[hit] = true;
                                let c = primary[hit];
                                let is_sent = sent.contains(&finding_key(c));
                                ui.painter().hline(ui.available_rect_before_wrap().x_range(), ui.cursor().min.y, Stroke::new(1.0, p().line));
                                Frame::new().fill(p().page).inner_margin(Margin::symmetric(14, 10)).show(ui, |ui| {
                                    ui.set_width(ui.available_width());
                                    finding_card(ui, id.with(("f", idx, hit)), by, c, idle, is_sent, actions);
                                });
                                ui.painter().hline(ui.available_rect_before_wrap().x_range(), ui.cursor().min.y, Stroke::new(1.0, p().line));
                            }
                        }
                    }
                }

                let unmatched: Vec<(usize, &Finding)> = primary
                    .iter()
                    .enumerate()
                    .filter(|(i, _)| !matched[*i])
                    .map(|(i, &c)| (i, c))
                    .collect();
                if !unmatched.is_empty() {
                    Frame::new().fill(p().page).inner_margin(Margin::symmetric(14, 12)).show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.spacing_mut().item_spacing.y = 10.0;
                        for (i, c) in unmatched {
                            let is_sent = sent.contains(&finding_key(c));
                            finding_card(ui, id.with(("u", i)), by, c, idle, is_sent, actions);
                        }
                    });
                }

                if !notes.is_empty() {
                    let note_id = id.with("notes");
                    let note_openness = disclosure_openness(ui.ctx(), note_id, notes_open);
                    ui.painter().hline(ui.available_rect_before_wrap().x_range(), ui.cursor().min.y, Stroke::new(1.0, p().line));
                    let (nrow, nresp) = ui.allocate_exact_size(vec2(ui.available_width(), 38.0), Sense::click());
                    let label = format!("Low-priority note{}", plural(notes.len()));
                    nresp.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::CollapsingHeader, true, notes_open, &label));
                    if nresp.hovered() || nresp.has_focus() {
                        ui.painter().rect_filled(nrow, 0, p().wash);
                    }
                    let ninner = nrow.shrink2(vec2(14.0, 0.0));
                    let mut nui = ui.new_child(egui::UiBuilder::new().max_rect(ninner).layout(Layout::left_to_right(Align::Center)));
                    nui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.label(RichText::new(if notes_open { "Hide" } else { "Show" }).size(11.5).color(p().faint));
                        ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                            ui.spacing_mut().item_spacing.x = 7.0;
                            let (caret_r, _) = ui.allocate_exact_size(vec2(14.0, 16.0), Sense::hover());
                            disclosure_caret(ui, caret_r, note_openness, p().faint, 12.0);
                            chip(ui, &notes.len().to_string(), p().link, p().link.gamma_multiply(0.12));
                            ui.label(RichText::new(label).size(12.0).color(p().muted));
                        });
                    });
                    if nresp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                        next_notes = !notes_open;
                    }
                    disclosure_body(ui, note_id, notes_open, |ui| {
                        Frame::new().fill(p().page).inner_margin(Margin::symmetric(14, 12)).show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.spacing_mut().item_spacing.y = 10.0;
                            for (i, c) in notes.iter().enumerate() {
                                let is_sent = sent.contains(&finding_key(c));
                                finding_card(ui, note_id.with(i), by, c, idle, is_sent, actions);
                            }
                        });
                    });
                } else if file.lines.is_empty() && primary.is_empty() {
                    Frame::new().fill(p().page).inner_margin(Margin::symmetric(14, 12)).show(ui, |ui| {
                        let text = if file.summary.is_empty() { "No diff saved for this file." } else { &file.summary };
                        ui.add(egui::Label::new(RichText::new(text).size(12.5).color(p().muted)).wrap());
                    });
                }
            });
        });
    });

    (next_open, next_notes)
}

impl App {
    pub(super) fn open_review(&mut self, thread: String, item: String) {
        self.show_agents = false;
        self.compare = None;
        self.captain_form = None;
        self.show_settings = false;
        self.find = None;
        self.review_page = Some(ReviewPage::new(thread, item));
    }

    pub(super) fn review_page(&mut self, ui: &mut Ui) {
        let Some((thread_id, item_id)) = self.review_page.as_ref().map(|r| (r.thread.clone(), r.item.clone())) else {
            return;
        };
        let snapshot = {
            let st = self.core.lock();
            st.thread(&thread_id).and_then(|t| {
                let item = t.items.iter().find(|i| i.id == item_id)?;
                let Kind::Review { by, state } = item.kind else { return None };
                let title = if t.title.is_empty() { "Thread".to_string() } else { t.title.clone() };
                let idle = !t.busy() && !self.in_side_chat;
                Some((title, t.provider, idle, by, state, item.detail.clone(), item.review()))
            })
        };
        let Some((thread_title, thread_provider, idle, by, state, detail, data)) = snapshot else {
            self.review_page = None;
            return;
        };
        let branch = self.poll_branch(ui.ctx()).unwrap_or_default().to_string();
        let running = state == Reviewed::Running && self.core.reviewing(&item_id);
        let files = effective_files(&data);

        let mut back = false;
        let header = Frame::new()
            .fill(p().page)
            .inner_margin(Margin::symmetric(20, 12))
            .show(ui, |ui| {
                ui.set_min_height(26.0);
                ui.horizontal(|ui| {
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if !branch.is_empty() && ui.available_width() > 260.0 {
                            Frame::new()
                                .fill(p().tint)
                                .corner_radius(6)
                                .inner_margin(Margin::symmetric(8, 3))
                                .show(ui, |ui| {
                                    ui.horizontal(|ui| {
                                        ui.spacing_mut().item_spacing.x = 5.0;
                                        ui.label(ico(icon::GIT_BRANCH).size(12.0).color(p().muted));
                                        ui.add(egui::Label::new(RichText::new(&branch).size(12.0).color(p().muted)).truncate());
                                    });
                                });
                        }
                        ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                            ui.spacing_mut().item_spacing.x = 8.0;
                            let btn = action_pill(ui, icon::CARET_LEFT, "Thread", p().muted, Color32::TRANSPARENT, Color32::TRANSPARENT);
                            if btn.on_hover_text("Back to thread (Esc)").clicked() {
                                back = true;
                            }
                            ui.label(RichText::new("/").color(p().line));
                            ui.add(egui::Label::new(RichText::new(&thread_title).font(medium(14.0)).color(p().text)).truncate());
                        });
                    });
                });
            });
        ui.painter().hline(header.response.rect.x_range(), header.response.rect.bottom(), Stroke::new(1.0, p().line));

        if back {
            self.review_page = None;
            return;
        }

        let mut actions = Vec::new();
        let has_any_primary = data.comments.iter().any(|c| c.severity != Severity::Note);
        let scroll_to = self.review_page.as_mut().and_then(|r| r.scroll_to.take());

        egui::ScrollArea::vertical()
            .id_salt(("review-page-scroll", &item_id))
            .auto_shrink([false, false])
            .show(ui, |ui| {
                let total_w = ui.available_width();
                let gutter = 24.0;
                let col_w = (total_w - gutter * 2.0).clamp(240.0, MAX_PAGE_WIDTH);
                let pad_x = ((total_w - col_w) * 0.5).max(gutter);
                ui.add_space(20.0);
                ui.horizontal_top(|ui| {
                    ui.spacing_mut().item_spacing.x = 0.0;
                    ui.add_space(pad_x);
                    ui.allocate_ui_with_layout(vec2(col_w, 0.0), Layout::top_down(Align::Min), |ui| {
                        ui.set_width(col_w);
                        ui.spacing_mut().item_spacing.y = 16.0;

                        summary_card(ui, by, state, running, &detail, &data, &files, &mut actions);

                        if state != Reviewed::Failed && !files.is_empty() {
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 6.0;
                                ui.label(RichText::new("Changed files").font(medium(12.0)).color(p().muted));
                                ui.label(RichText::new(files.len().to_string()).size(12.0).color(p().faint));
                            });

                            for (idx, file) in files.iter().enumerate() {
                                let file_comments: Vec<&Finding> = data.comments.iter().filter(|c| c.path == file.path).collect();
                                let default_open = file_open_default(file, &file_comments, idx == 0, has_any_primary);
                                let (open, notes_open, sent_snapshot) = {
                                    let Some(page) = self.review_page.as_ref() else { break };
                                    (
                                        page.open_files.get(&file.path).copied().unwrap_or(default_open),
                                        page.open_notes.get(&file.path).copied().unwrap_or(false),
                                        page.sent.clone(),
                                    )
                                };
                                let card_id = ui.make_persistent_id(("review-file", &item_id, &file.path));
                                let top_resp = ui.allocate_exact_size(vec2(0.0, 0.0), Sense::hover()).1;
                                if scroll_to.as_deref() == Some(file.path.as_str()) {
                                    top_resp.scroll_to_me(Some(Align::TOP));
                                }
                                let (next_open, next_notes) = file_diff_card(
                                    ui,
                                    card_id,
                                    by,
                                    file,
                                    &file_comments,
                                    open,
                                    notes_open,
                                    idle,
                                    &sent_snapshot,
                                    &mut actions,
                                );
                                if let Some(page) = self.review_page.as_mut() {
                                    if next_open != open {
                                        page.open_files.insert(file.path.clone(), next_open);
                                    }
                                    if next_notes != notes_open {
                                        page.open_notes.insert(file.path.clone(), next_notes);
                                    }
                                }
                            }
                        }
                    });
                });
                ui.add_space(28.0);
            });

        for action in actions {
            match action {
                Action::Fix(finding) => {
                    if idle {
                        let key = finding_key(&finding);
                        if let Some(page) = self.review_page.as_mut() {
                            page.sent.insert(key);
                        }
                        self.core.send(&thread_id, &fix_message(&finding));
                        self.toast_as(Tone::Good, format!("Sent fix to {}", thread_provider.short_label()));
                    }
                }
                Action::Ask(finding) => {
                    self.review_page = None;
                    self.quote(ui.ctx(), &ask_quote(&finding));
                }
                Action::Dismiss(finding) => {
                    self.core.drop_findings(&thread_id, &item_id, Some((&finding.path, finding.line, &finding.note)));
                }
                Action::Copy(text) => {
                    ui.ctx().copy_text(text);
                    self.toast_as(Tone::Good, "Copied suggestion");
                }
                Action::JumpFile(path) => {
                    if let Some(page) = self.review_page.as_mut() {
                        page.open_files.insert(path.clone(), true);
                        page.scroll_to = Some(path);
                    }
                }
            }
        }
    }
}
