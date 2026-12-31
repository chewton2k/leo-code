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

pub(super) enum CardAction {
    Fix(usize),
    Ask(usize),
    Dismiss(usize),
    Copy(String),
    JumpFile(String),
}

pub(super) type FindingStatus = Option<(&'static str, Color32, Option<String>)>;

pub(super) struct CommentItem<'a> {
    pub(super) id: usize,
    pub(super) finding: &'a Finding,
    pub(super) status: FindingStatus,
    pub(super) fix_enabled: bool,
    pub(super) fix_tip: &'a str,
    pub(super) sent: bool,
}

pub(super) struct FileCardState {
    pub(super) open: bool,
    pub(super) notes_open: bool,
}

pub(super) struct SummaryView<'a> {
    pub(super) by: Provider,
    pub(super) state: Reviewed,
    pub(super) running: bool,
    pub(super) verdict: Option<(Color32, Color32, &'static str, &'static str)>,
    pub(super) detail: &'a str,
    pub(super) summary: &'a str,
    pub(super) files: &'a [ReviewFile],
    pub(super) comments: &'a [Finding],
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

pub(super) fn plural(n: usize) -> &'static str {
    if n == 1 { "" } else { "s" }
}

fn finding_key(f: &Finding) -> FindingKey {
    (f.path.clone(), f.line, f.note.clone())
}

fn fix_message(f: &Finding) -> String {
    let mut msg = format!("{} in `{}:{}`", super::task::REVIEW_FIX, f.path, f.line);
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

pub(super) fn file_open_default(file: &ReviewFile, comments: &[&Finding], first: bool, has_any_primary: bool) -> bool {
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
    let hov = motion_linear(ui.ctx(), resp.id.with("hov"), enabled && resp.hovered(), FAST);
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

pub(super) fn summary_card(ui: &mut Ui, view: &SummaryView<'_>, jump: &mut Option<String>) {
    let mut counts = (0usize, 0usize, 0usize);
    for c in view.comments {
        match c.severity {
            Severity::Bug => counts.0 += 1,
            Severity::Risk => counts.1 += 1,
            Severity::Note => counts.2 += 1,
        }
    }
    let (bugs, risks, notes) = counts;
    let total_open = bugs + risks + notes;
    let file_count = view.files.len();
    let added: usize = view.files.iter().map(|f| f.added).sum();
    let removed: usize = view.files.iter().map(|f| f.removed).sum();
    let title_size = if ui.available_width() < 460.0 { 20.0 } else { 22.0 };

    ui.vertical(|ui| {
        ui.set_width(ui.available_width());
        ui.spacing_mut().item_spacing.y = 8.0;
        let show_counts = matches!(view.state, Reviewed::Found(_)) && total_open > 0;
        let draw_counts = |ui: &mut Ui, rev: bool| {
            ui.spacing_mut().item_spacing = vec2(8.0, 4.0);
            let mut order = [(Severity::Bug, bugs), (Severity::Risk, risks), (Severity::Note, notes)];
            if rev {
                order.reverse();
            }
            let mut first = true;
            for (severity, count) in order {
                if count == 0 {
                    continue;
                }
                if !first {
                    ui.label(RichText::new("·").size(13.0).color(p().faint));
                }
                first = false;
                let (one, many, fg, _) = severity_style(severity);
                ui.label(RichText::new(format!("{count} {}", if count == 1 { one } else { many })).size(13.0).color(fg));
            }
        };
        let draw_verdict = |ui: &mut Ui| {
            ui.spacing_mut().item_spacing.x = 10.0;
            if let Some((_, fg, mark, title)) = view.verdict {
                ui.label(ico(mark).size(22.0).color(fg));
                ui.add(egui::Label::new(RichText::new(title).font(medium(title_size)).color(p().text)).wrap());
                return;
            }
            match view.state {
                Reviewed::Running if view.running => {
                    let a = breathe(ui.ctx());
                    let (dot, _) = ui.allocate_exact_size(vec2(14.0, 14.0), Sense::hover());
                    ui.painter().circle_filled(dot.center(), 5.0, p().agent.gamma_multiply(a));
                    ui.add(egui::Label::new(RichText::new("Reviewing changes…").font(medium(title_size)).color(p().text)).wrap());
                }
                Reviewed::Running => {
                    ui.label(ico(icon::MINUS_CIRCLE).size(22.0).color(p().muted));
                    ui.add(egui::Label::new(RichText::new("Review stopped").font(medium(title_size)).color(p().text)).wrap());
                }
                Reviewed::Failed => {
                    ui.label(ico(icon::WARNING_CIRCLE).size(22.0).color(p().bad));
                    ui.add(egui::Label::new(RichText::new("Couldn’t finish review").font(medium(title_size)).color(p().text)).wrap());
                }
                Reviewed::Found(0) => {
                    ui.label(ico(icon::CHECK_CIRCLE).size(22.0).color(p().good));
                    ui.add(egui::Label::new(RichText::new("No issues found").font(medium(title_size)).color(p().text)).wrap());
                }
                Reviewed::Found(_) => {
                    let (fg, mark, title) = if bugs > 0 {
                        (p().bad, icon::WARNING_CIRCLE, "Needs attention")
                    } else if risks > 0 {
                        (p().warn, icon::WARNING, "Worth a look")
                    } else {
                        (p().good, icon::CHECK_CIRCLE, "Looks good")
                    };
                    ui.label(ico(mark).size(22.0).color(fg));
                    ui.add(egui::Label::new(RichText::new(title).font(medium(title_size)).color(p().text)).wrap());
                }
            }
        };

        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 6.0;
            if ui.available_width() >= 420.0 {
                ui.horizontal(|ui| {
                    draw_verdict(ui);
                    if show_counts {
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            draw_counts(ui, true);
                        });
                    }
                });
            } else {
                ui.horizontal(|ui| {
                    draw_verdict(ui);
                });
                if show_counts {
                    ui.horizontal_wrapped(|ui| draw_counts(ui, false));
                }
            }
            let mut sub = format!("{} · read only", view.by.short_label());
            if matches!(view.state, Reviewed::Found(_)) && file_count > 0 {
                sub.push_str(&format!(" · {file_count} file{}", plural(file_count)));
            }
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                ui.add(provider_logo(view.by, 13.0));
                ui.label(RichText::new(sub).size(12.5).color(p().faint));
                if matches!(view.state, Reviewed::Found(_)) && file_count > 0 {
                    ui.label(RichText::new("·").size(12.5).color(p().faint));
                    ui.label(line_counts(added, removed));
                }
            });
        });

        match view.state {
            Reviewed::Failed => {
                if !view.detail.trim().is_empty() {
                    ui.add_space(4.0);
                    ui.add(egui::Label::new(RichText::new(view.detail.trim()).size(13.0).color(p().muted)).selectable(true).wrap());
                }
            }
            Reviewed::Running if view.running => {
                ui.add_space(4.0);
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 8.0;
                    for file in view.files {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 8.0;
                            let a = breathe(ui.ctx());
                            let (dot, _) = ui.allocate_exact_size(vec2(10.0, 12.0), Sense::hover());
                            ui.painter().circle_filled(dot.center(), 3.0, p().running.gamma_multiply(a));
                            ui.add(egui::Label::new(RichText::new(&file.path).font(code_mono(12.0)).color(p().text)).truncate());
                        });
                    }
                });
            }
            Reviewed::Running => {}
            Reviewed::Found(_) => {
                let body = if !view.summary.is_empty() {
                    view.summary
                } else if total_open == 0 && view.state != Reviewed::Found(0) && view.verdict.is_none() {
                    "All flagged findings are dismissed."
                } else {
                    ""
                };
                if !body.is_empty() {
                    ui.add_space(4.0);
                    ui.add(egui::Label::new(RichText::new(body).size(14.0).color(p().text)).wrap());
                }
            }
        }

        let show_overview = matches!(view.state, Reviewed::Found(_))
            && (view.files.len() > 1 || view.files.iter().any(|f| f.lines.is_empty() && view.comments.iter().all(|c| c.path != f.path)));
        if matches!(view.state, Reviewed::Found(_))
            && !show_overview
            && let [file] = view.files
            && !file.summary.is_empty()
        {
            ui.add(egui::Label::new(RichText::new(&file.summary).size(12.5).color(p().muted)).wrap());
        }
        if show_overview {
            ui.add_space(4.0);
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                let row_w = ui.available_width();
                let show_desc_inline = row_w >= 460.0;
                let show_dots = row_w >= 230.0;
                for (row_idx, file) in view.files.iter().enumerate() {
                    if row_idx > 0 {
                        let line = ui.cursor();
                        ui.painter().hline(line.x_range(), line.min.y, Stroke::new(1.0, p().line));
                    }
                    let file_comments: Vec<&Finding> = view.comments.iter().filter(|c| c.path == file.path).collect();
                    let has_card = !file.lines.is_empty() || !file_comments.is_empty();
                    if !show_desc_inline && !file.summary.is_empty() {
                        let row_id = ui.id().with(("review-sum-row", &file.path));
                        let hovered = ui
                            .data(|d| d.get_temp::<egui::Rect>(row_id))
                            .is_some_and(|r| ui.rect_contains_pointer(r));
                        let drawn = Frame::new()
                            .fill(if has_card && hovered { p().wash } else { Color32::TRANSPARENT })
                            .corner_radius(8)
                            .inner_margin(Margin::symmetric(6, 7))
                            .show(ui, |ui| {
                                ui.set_width((row_w - 12.0).max(40.0));
                                ui.spacing_mut().item_spacing.y = 2.0;
                                ui.horizontal(|ui| {
                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                        ui.spacing_mut().item_spacing.x = 8.0;
                                        if show_dots {
                                            let dots_w = if file_comments.is_empty() { 14.0 } else { (file_comments.len().min(4) as f32) * 9.0 };
                                            let (dots_r, _) = ui.allocate_exact_size(vec2(dots_w, 16.0), Sense::hover());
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
                                        }
                                        if file.added > 0 || file.removed > 0 {
                                            ui.label(line_counts(file.added, file.removed));
                                        }
                                        ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                                            ui.add(egui::Label::new(RichText::new(&file.path).font(code_mono(12.0)).color(p().text)).truncate().selectable(false));
                                        });
                                    });
                                });
                                ui.add(egui::Label::new(RichText::new(&file.summary).size(12.0).color(p().muted)).wrap().selectable(false));
                            });
                        ui.data_mut(|d| d.insert_temp(row_id, drawn.response.rect));
                        if has_card {
                            let resp = ui.interact(drawn.response.rect, row_id, Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
                            resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, &file.path));
                            if resp.clicked() {
                                *jump = Some(file.path.clone());
                            }
                        }
                        continue;
                    }
                    let (rect, resp) = ui.allocate_exact_size(vec2(row_w, 34.0), if has_card { Sense::click() } else { Sense::hover() });
                    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, &file.path));
                    let bg = row_fill(ui, &resp, false);
                    if bg != Color32::TRANSPARENT {
                        ui.painter().rect_filled(rect, 8, bg);
                    }
                    let inner = rect.shrink2(vec2(4.0, 0.0));
                    let mut rui = ui.new_child(egui::UiBuilder::new().max_rect(inner).layout(Layout::left_to_right(Align::Center)));
                    rui.spacing_mut().item_spacing.x = 12.0;
                    rui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = 10.0;
                        if show_dots {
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
                        }
                        if file.added > 0 || file.removed > 0 {
                            ui.label(line_counts(file.added, file.removed));
                        }
                        ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                            ui.spacing_mut().item_spacing.x = 12.0;
                            let path_w = if show_desc_inline { (inner.width() * 0.34).clamp(110.0, 220.0) } else { ui.available_width() };
                            ui.allocate_ui_with_layout(vec2(path_w, inner.height()), Layout::left_to_right(Align::Center), |ui| {
                                ui.set_max_width(path_w);
                                ui.add(egui::Label::new(RichText::new(&file.path).font(code_mono(12.0)).color(p().text)).truncate().selectable(false));
                            });
                            if show_desc_inline && !file.summary.is_empty() {
                                ui.add(egui::Label::new(RichText::new(&file.summary).size(12.5).color(p().muted)).truncate().selectable(false));
                            }
                        });
                    });
                    if has_card && resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                        *jump = Some(file.path.clone());
                    }
                }
            });
        }
    });
}

fn suggestion_box(ui: &mut Ui, id: egui::Id, before: &str, after: &str, actions: &mut Vec<CardAction>) {
    Frame::new()
        .fill(p().code_bg)
        .corner_radius(8)
        .inner_margin(Margin::symmetric(10, 8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 0.0;
            ui.horizontal(|ui| {
                ui.label(RichText::new("Suggested change").size(12.0).color(p().faint));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let copy = action_pill(ui, icon::COPY, "Copy", p().muted, Color32::TRANSPARENT, Color32::TRANSPARENT);
                    if copy.on_hover_text("Copy suggested change").clicked() {
                        actions.push(CardAction::Copy(after.to_string()));
                    }
                });
            });
            ui.add_space(6.0);
            egui::ScrollArea::horizontal().id_salt(id).auto_shrink([false, true]).show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                ui.spacing_mut().item_spacing.y = 0.0;
                ui.spacing_mut().interact_size.y = 0.0;
                if !before.is_empty() {
                    for line in before.lines() {
                        Frame::new().fill(p().bad.gamma_multiply(0.10)).inner_margin(Margin::symmetric(6, 2)).show(ui, |ui| {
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
                    Frame::new().fill(p().good.gamma_multiply(0.10)).inner_margin(Margin::symmetric(6, 2)).show(ui, |ui| {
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
    _by: Provider,
    item: &CommentItem<'_>,
    actions: &mut Vec<CardAction>,
) {
    let finding = item.finding;
    let (sev_label, _, sev_fg, _) = severity_style(finding.severity);
    let stripe_color = if item.sent { p().good } else { sev_fg };
    let width = ui.available_width();
    let frame = Frame::new()
        .outer_margin(Margin::symmetric(0, 8))
        .inner_margin(Margin { left: 16, right: 0, top: 4, bottom: 4 });
    let drawn = frame.show(ui, |ui| {
        ui.set_width((width - 16.0).max(40.0));
        ui.spacing_mut().item_spacing.y = 8.0;

        let draw_badges = |ui: &mut Ui| {
            if item.sent {
                ui.label(RichText::new("Sent to agent").font(medium(13.0)).color(p().good));
            } else {
                ui.label(RichText::new(sev_label).font(medium(13.0)).color(sev_fg));
            }
            if let Some((status_label, status_color, ref tip)) = item.status {
                let r = ui.scope(|ui| chip(ui, status_label, status_color, status_color.gamma_multiply(0.12))).response;
                if let Some(tip) = tip {
                    r.on_hover_text(tip);
                }
            }
        };

        if ui.available_width() >= 360.0 {
            ui.horizontal(|ui| {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.label(RichText::new(format!("L{}", finding.line)).font(mono(12.0)).color(p().faint));
                    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = 8.0;
                        draw_badges(ui);
                        if !finding.title.is_empty() {
                            ui.add(egui::Label::new(RichText::new(&finding.title).font(medium(13.0)).color(p().text)).truncate());
                        }
                    });
                });
            });
        } else {
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 4.0;
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = vec2(8.0, 4.0);
                    draw_badges(ui);
                    ui.label(RichText::new(format!("L{}", finding.line)).font(mono(12.0)).color(p().faint));
                });
                if !finding.title.is_empty() {
                    ui.add(egui::Label::new(RichText::new(&finding.title).font(medium(13.0)).color(p().text)).wrap());
                }
            });
        }

        ui.add(egui::Label::new(RichText::new(&finding.note).size(13.0).color(p().muted)).selectable(true).wrap());

        if let Some(suggestion) = finding.suggestion.as_deref().filter(|s| !s.is_empty()) {
            suggestion_box(ui, id.with("sugg"), &finding.text, suggestion, actions);
        }

        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
            if item.sent {
                let _ = action_pill(ui, icon::CHECK, "Fixing", p().good, p().good.gamma_multiply(0.14), p().good);
            } else {
                let fix = ui
                    .add_enabled_ui(item.fix_enabled, |ui| {
                        action_pill(ui, icon::LIGHTNING, "Fix", p().text, p().tint, p().line)
                    })
                    .inner
                    .on_hover_text(item.fix_tip)
                    .on_disabled_hover_text(item.fix_tip);
                if fix.clicked() {
                    actions.push(CardAction::Fix(item.id));
                }
            }
            let ask = action_pill(ui, icon::CHAT_CIRCLE, "Ask", p().muted, Color32::TRANSPARENT, Color32::TRANSPARENT);
            if ask.clicked() {
                actions.push(CardAction::Ask(item.id));
            }
            let dismiss = action_pill(ui, icon::X, "Dismiss", p().muted, Color32::TRANSPARENT, Color32::TRANSPARENT);
            if dismiss.clicked() {
                actions.push(CardAction::Dismiss(item.id));
            }
        });
    });
    let card_rect = drawn.response.rect;
    let bar = egui::Rect::from_min_max(card_rect.left_top(), pos2(card_rect.left() + 3.0, card_rect.bottom()));
    ui.painter().rect_filled(bar, 0.0, stripe_color);
}

pub(super) fn file_diff_card(
    ui: &mut Ui,
    id: egui::Id,
    by: Provider,
    file: &ReviewFile,
    comments: &[CommentItem<'_>],
    state: &mut FileCardState,
    actions: &mut Vec<CardAction>,
) {
    let open = state.open;
    let notes_open = state.notes_open;
    let primary: Vec<&CommentItem<'_>> = comments.iter().filter(|c| c.finding.severity != Severity::Note).collect();
    let notes: Vec<&CommentItem<'_>> = comments.iter().filter(|c| c.finding.severity == Severity::Note).collect();
    let openness = disclosure_openness(ui.ctx(), id, open);

    ui.vertical(|ui| {
        ui.set_width(ui.available_width());
        ui.spacing_mut().item_spacing.y = 0.0;

        let head_w = ui.available_width();
        let (head_rect, head_resp) = ui.allocate_exact_size(vec2(head_w, 40.0), Sense::click());
        head_resp.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::CollapsingHeader, true, open, &file.path));
        if head_resp.hovered() || head_resp.has_focus() {
            ui.painter().rect_filled(head_rect, 8, p().wash);
        }
        let inner = head_rect.shrink2(vec2(4.0, 0.0));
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
                ui.add(egui::Label::new(RichText::new(&file.path).font(code_mono(13.0)).color(p().text)).truncate().selectable(false));
                if !primary.is_empty() {
                    chip(ui, &primary.len().to_string(), p().muted, p().tint);
                }
            });
        });
        ui.painter().hline(head_rect.x_range(), head_rect.bottom(), Stroke::new(1.0, p().line));
        if head_resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
            state.open = !open;
        }

        disclosure_body(ui, id, open, |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            ui.add_space(6.0);
            let mut matched = vec![false; primary.len()];

            if !file.lines.is_empty() {
                let all_id = id.with("all-lines");
                let limit = if ui.data(|d| d.get_temp::<bool>(all_id)).unwrap_or(false) {
                    usize::MAX
                } else {
                    diff::LINE_LIMIT
                };
                let line_count = file.lines.len().min(file.nums.len());
                let shown = line_count.min(limit);
                let gutter = diff::gutter_width(&file.nums[..shown]);
                let chunks = diff::chunks(&file.lines[..shown]);
                for (chunk_idx, range) in chunks.into_iter().enumerate() {
                    let header = file.lines[range.start].starts_with("@@");
                    if header {
                        Frame::new().fill(p().code_bg).inner_margin(Margin::symmetric(8, 5)).show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.add(egui::Label::new(RichText::new(&file.lines[range.start]).font(code_mono(11.0)).color(p().faint)).truncate());
                        });
                    }
                    let body = range.start + usize::from(header)..range.end;
                    let pairs = diff::pairs(&file.lines[..shown], body.clone());
                    let marks = diff::highlights(&file.lines[..shown], &pairs);
                    for idx in body {
                        let line = &file.lines[idx];
                        let nums = file.nums[idx];
                        let (fg, bg) = changes::diff_colors(line);
                        let mark = marks.get(&idx).map(|m| m.start + 1..m.end + 1);
                        let line_hits: Vec<usize> = primary
                            .iter()
                            .enumerate()
                            .filter(|(_, c)| matches_line(c.finding, nums))
                            .map(|(i, _)| i)
                            .collect();
                        let stripe = line_hits
                            .iter()
                            .filter(|&&i| !primary[i].sent)
                            .map(|&i| severity_style(primary[i].finding.severity).2)
                            .next();
                        let row_rect = Frame::new()
                            .fill(bg)
                            .inner_margin(Margin { left: (gutter * 2.0 + 18.0).clamp(0.0, 127.0) as i8, right: 8, top: 2, bottom: 2 })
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
                            finding_card(ui, id.with(("f", idx, hit)), by, c, actions);
                        }
                    }
                }
                if line_count > shown {
                    let more = line_count - shown;
                    let label = format!("Show {more} more line{}", plural(more));
                    Frame::new().inner_margin(Margin::symmetric(0, 8)).show(ui, |ui| {
                        let btn = egui::Button::new(RichText::new(label).size(12.0).color(p().text))
                            .fill(p().tint)
                            .corner_radius(8)
                            .min_size(vec2(0.0, 24.0));
                        if ui.add(btn).clicked() {
                            ui.data_mut(|d| d.insert_temp(all_id, true));
                        }
                    });
                }
            }

            let unmatched: Vec<(usize, &CommentItem<'_>)> = primary
                .iter()
                .enumerate()
                .filter(|(i, _)| !matched[*i])
                .map(|(i, &c)| (i, c))
                .collect();
            if !unmatched.is_empty() {
                ui.add_space(4.0);
                for (i, c) in unmatched {
                    finding_card(ui, id.with(("u", i)), by, c, actions);
                }
            }

            if !notes.is_empty() {
                let note_id = id.with("notes");
                let note_openness = disclosure_openness(ui.ctx(), note_id, notes_open);
                ui.add_space(4.0);
                ui.painter().hline(ui.available_rect_before_wrap().x_range(), ui.cursor().min.y, Stroke::new(1.0, p().line));
                let (nrow, nresp) = ui.allocate_exact_size(vec2(ui.available_width(), 38.0), Sense::click());
                let label = format!("Low-priority note{}", plural(notes.len()));
                nresp.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::CollapsingHeader, true, notes_open, &label));
                if nresp.hovered() || nresp.has_focus() {
                    ui.painter().rect_filled(nrow, 8, p().wash);
                }
                let ninner = nrow.shrink2(vec2(4.0, 0.0));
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
                    state.notes_open = !notes_open;
                }
                disclosure_body(ui, note_id, notes_open, |ui| {
                    ui.add_space(4.0);
                    for (i, c) in notes.iter().enumerate() {
                        finding_card(ui, note_id.with(i), by, c, actions);
                    }
                });
            }
            ui.add_space(8.0);
        });
    });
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
        let running = state == Reviewed::Running && self.core.reviewing(&item_id);
        let files = effective_files(&data);

        let mut back = false;
        let header = Frame::new()
            .fill(p().page)
            .inner_margin(Margin::symmetric(20, 12))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.set_min_height(26.0);
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    if self.sidebar_hidden {
                        ui.add_space((super::sidebar::toggle_x(ui) - ui.cursor().left()).max(0.0));
                        self.sidebar_toggle(ui);
                    }
                    if icon_button(ui, icon::CARET_LEFT, "Back to thread", false, true).on_hover_text("Back to thread (Esc)").clicked() {
                        back = true;
                    }
                    ui.label(RichText::new("Review").font(medium(14.0)).color(p().text));
                    ui.add(egui::Label::new(RichText::new(&thread_title).size(13.0).color(p().muted)).truncate());
                });
            });
        ui.painter().hline(header.response.rect.x_range(), header.response.rect.bottom(), Stroke::new(1.0, p().line));

        if back {
            self.review_page = None;
            return;
        }

        let mut actions = Vec::new();
        let mut jump = None;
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
                        ui.spacing_mut().item_spacing.y = 0.0;

                        summary_card(
                            ui,
                            &SummaryView {
                                by,
                                state,
                                running,
                                verdict: None,
                                detail: &detail,
                                summary: &data.summary,
                                files: &files,
                                comments: &data.comments,
                            },
                            &mut jump,
                        );
                        ui.add_space(18.0);

                        if state != Reviewed::Failed && !files.is_empty() {
                            for (idx, file) in files.iter().enumerate() {
                                let indexed: Vec<(usize, &Finding)> = data
                                    .comments
                                    .iter()
                                    .enumerate()
                                    .filter(|(_, c)| c.path == file.path)
                                    .collect();
                                if file.lines.is_empty() && indexed.is_empty() {
                                    continue;
                                }
                                let file_findings: Vec<&Finding> = indexed.iter().map(|(_, c)| *c).collect();
                                let default_open = file_open_default(file, &file_findings, idx == 0, has_any_primary);
                                let (open, notes_open, sent_snapshot) = {
                                    let Some(page) = self.review_page.as_ref() else { break };
                                    (
                                        page.open_files.get(&file.path).copied().unwrap_or(default_open),
                                        page.open_notes.get(&file.path).copied().unwrap_or(false),
                                        page.sent.clone(),
                                    )
                                };
                                let items: Vec<CommentItem<'_>> = indexed
                                    .iter()
                                    .map(|&(cid, finding)| CommentItem {
                                        id: cid,
                                        finding,
                                        status: None,
                                        fix_enabled: idle,
                                        fix_tip: if idle { "Send this finding to the agent" } else { "Wait for the agent to finish" },
                                        sent: sent_snapshot.contains(&finding_key(finding)),
                                    })
                                    .collect();
                                let card_id = ui.make_persistent_id(("review-file", &item_id, &file.path));
                                if scroll_to.as_deref() == Some(file.path.as_str()) {
                                    ui.scroll_to_rect(egui::Rect::from_min_size(ui.cursor().min, vec2(0.0, 0.0)), Some(Align::TOP));
                                }
                                let mut card_state = FileCardState { open, notes_open };
                                file_diff_card(ui, card_id, by, file, &items, &mut card_state, &mut actions);
                                if let Some(page) = self.review_page.as_mut() {
                                    if card_state.open != open {
                                        page.open_files.insert(file.path.clone(), card_state.open);
                                    }
                                    if card_state.notes_open != notes_open {
                                        page.open_notes.insert(file.path.clone(), card_state.notes_open);
                                    }
                                }
                            }
                        }
                    });
                });
                ui.add_space(28.0);
            });

        if let Some(path) = jump {
            actions.push(CardAction::JumpFile(path));
        }

        for action in actions {
            match action {
                CardAction::Fix(idx) => {
                    if idle
                        && let Some(finding) = data.comments.get(idx)
                    {
                        let key = finding_key(finding);
                        if let Some(page) = self.review_page.as_mut() {
                            page.sent.insert(key);
                        }
                        self.core.send(&thread_id, &fix_message(finding));
                        self.toast_as(Tone::Good, format!("Sent fix to {}", thread_provider.short_label()));
                    }
                }
                CardAction::Ask(idx) => {
                    if let Some(finding) = data.comments.get(idx) {
                        self.review_page = None;
                        self.quote(ui.ctx(), &ask_quote(finding));
                    }
                }
                CardAction::Dismiss(idx) => {
                    if let Some(finding) = data.comments.get(idx) {
                        self.core.drop_findings(&thread_id, &item_id, Some((&finding.path, finding.line, &finding.note)));
                    }
                }
                CardAction::Copy(text) => {
                    ui.ctx().copy_text(text);
                    self.toast_as(Tone::Good, "Copied suggestion");
                }
                CardAction::JumpFile(path) => {
                    if let Some(page) = self.review_page.as_mut() {
                        page.open_files.insert(path.clone(), true);
                        page.scroll_to = Some(path);
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn large_review_diff_caps_at_line_limit_and_keeps_late_findings_visible() {
        let mut lines = vec!["@@ -1,700 +1,700 @@".to_string()];
        let mut nums = vec![(0, 0)];
        for n in 1..=700 {
            lines.push(format!("+line-{n}"));
            nums.push((0, n));
        }
        let file = ReviewFile {
            path: "big.rs".into(),
            summary: String::new(),
            added: 700,
            removed: 0,
            lines,
            nums,
        };
        let finding = Finding {
            path: "big.rs".into(),
            line: 650,
            new_side: true,
            text: "line-650".into(),
            note: "Late finding on line 650".into(),
            severity: Severity::Bug,
            title: "Late bug".into(),
            suggestion: None,
        };
        let items = vec![CommentItem {
            id: 0,
            finding: &finding,
            status: None,
            fix_enabled: false,
            fix_tip: "",
            sent: false,
        }];
        let ctx = egui::Context::default();
        crate::theme::install(&ctx);
        ctx.all_styles_mut(|s| s.animation_time = 0.0);
        let id = egui::Id::new("big-review-card");
        let draw = |ctx: &egui::Context| {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, vec2(480.0, 20000.0))),
                ..Default::default()
            };
            let mut state = FileCardState { open: true, notes_open: false };
            let mut actions = Vec::new();
            let out = ctx.run_ui(input, |ui| {
                file_diff_card(ui, id, Provider::Codex, &file, &items, &mut state, &mut actions);
            });
            out.shapes
                .iter()
                .filter_map(|s| match &s.shape {
                    egui::Shape::Text(t) => Some(t.galley.text().to_string()),
                    _ => None,
                })
                .collect::<Vec<_>>()
                .join("\n")
        };

        let capped = draw(&ctx);
        assert!(capped.contains("Show 101 more lines"), "missing expand button in capped diff");
        assert!(capped.contains("Late finding on line 650"), "late finding should stay visible");
        assert!(!capped.contains("+line-650"), "lines past limit should stay hidden until expanded");

        ctx.data_mut(|d| d.insert_temp(id.with("all-lines"), true));
        let expanded = draw(&ctx);
        assert!(!expanded.contains("Show 101 more lines"));
        assert!(expanded.contains("+line-650"));
        assert!(expanded.contains("Late finding on line 650"));
    }
}
