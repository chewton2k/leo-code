use super::*;
use egui::AtomExt as _;

/// A pending undo: the file count being computed, and when it arrived (the confirm expires from then).
type UndoAsk = (Job<Result<usize, String>>, Option<f64>);

pub(super) enum RuleState {
    Offer,
    Secret,
    Saved { project: String, previous: Option<crate::memory::Entry> },
    Conflict { existing: String },
    Dismissed,
}

pub(super) struct RuleOffer {
    pub(super) state: RuleState,
    pub(super) editing: bool,
    pub(super) namespace: String,
    pub(super) key: String,
    pub(super) rule: String,
}

#[derive(Default)]
pub(super) struct ChildLine {
    line: String,
    rev: Option<u64>,
    last_request: Option<Instant>,
    job: Option<(u64, Job<String>)>,
}

/// The find-in-thread bar: the query, the current match, and whether its field has taken focus yet.
#[derive(Default)]
pub(super) struct Find {
    pub(super) query: String,
    pub(super) at: usize,
    pub(super) focused: bool,
    current: Option<(String, usize)>,
    wanted: Option<String>,
}

const FIND_EDIT: &str = "thread-find-edit";
/// Temp data: (item id, frames spent scrolling) while a match is being scrolled to.
pub(super) const FIND_JUMP: &str = "thread-find-jump";
const READING: &str = "thread-reading";
pub(super) const SCROLL_SHIFT: &str = "transcript-scroll-shift";
/// Temp data: true from opening a thread until its first frame has settled.
const SETTLING: &str = "transcript-settling";
const OPEN_AT_LAST: &str = "transcript-open-at-last";
pub(super) const SCROLL_STUCK: &str = "transcript-stuck-to-end";
/// Temp data: (item id, time) of the match to flash.
pub(super) const FIND_HIT: &str = "thread-find-hit";
pub(super) const FIND_FLASH: f64 = 1.5;
const HIGHLIGHT_CAP: usize = 20_000;
#[cfg(test)]
const QUOTE_LINES: usize = 12;
pub(super) const PROMPT_SLACK: f32 = 24.0;

pub(super) fn transcript_area(
    ui: &mut Ui,
    salt: impl egui::AsIdSalt,
    from_end: bool,
    draw: impl FnOnce(&mut Ui),
) -> (egui::scroll_area::ScrollAreaOutput<()>, bool) {
    use egui::emath::GuiRounding as _;
    let size_id = ui.make_persistent_id(("transcript-size", &salt));
    let height = ui.data(|d| d.get_temp::<f32>(size_id));
    let bounds = ui.available_rect_before_wrap();
    let wheel = ui.input(|i| i.smooth_scroll_delta().y);
    let area = egui::ScrollArea::vertical().id_salt(salt).min_scrolled_height(0.0).auto_shrink(false).stick_to_bottom(from_end);
    let scroll = area.show_viewport(ui, |ui, view| {
        let rect = ui.available_rect_before_wrap();
        // egui applies the wheel after layout. Draw at that offset now without changing the measured height.
        let mut shift = egui::Vec2::ZERO;
        if wheel != 0.0 && ui.is_enabled() && ui.rect_contains_pointer(bounds) && ui.ctx().dragged_id().is_none()
            && let Some(height) = height
        {
            let offset = (view.top() - wheel).clamp(0.0, (height - view.height()).max(0.0));
            shift.y = (bounds.top() - offset).round_to_pixels(ui.pixels_per_point()) - rect.top();
        }
        let mut content = ui.new_child(egui::UiBuilder::new().max_rect(rect.translate(shift)));
        draw(&mut content);
        ui.advance_cursor_after_rect(content.min_rect().translate(-shift));
    });
    // Stick-to-bottom and clamping move the offset after this frame was drawn at the old one; when the content
    // changed size, draw once more, or a shrink leaves the view blank until the next input.
    let resized = height != Some(scroll.content_size.y);
    if resized {
        ui.data_mut(|d| d.insert_temp(size_id, scroll.content_size.y));
        repaint_in(ui.ctx(), Duration::from_millis(1));
    }
    (scroll, resized)
}

fn jump_to_latest_id(thread: Option<&str>) -> egui::Id {
    egui::Id::new(("jump-to-latest", thread))
}

fn quoted_lines(text: &str, max: Option<usize>) -> String {
    let mut lines = text.trim().lines();
    let mut out: Vec<String> = match max {
        Some(n) => {
            let mut v: Vec<String> = lines.by_ref().take(n).map(|line| format!("> {line}")).collect();
            if lines.next().is_some() {
                v.push("> …".into());
            }
            v
        }
        None => lines.map(|line| format!("> {line}")).collect(),
    };
    if out.is_empty() {
        return String::new();
    }
    out.shrink_to_fit();
    out.join("\n")
}

pub(super) fn quoted_all(text: &str) -> String {
    quoted_lines(text, None)
}

#[cfg(test)]
fn quoted(text: &str) -> String {
    quoted_lines(text, Some(QUOTE_LINES))
}

fn find_matches<'a>(texts: impl Iterator<Item = &'a str>, query: &str) -> Vec<(usize, usize)> {
    let query = query.to_lowercase();
    if query.is_empty() {
        return vec![];
    }
    texts.enumerate().flat_map(|(i, text)| (0..text.to_lowercase().matches(&query).count()).map(move |n| (i, n))).collect()
}

fn find_ranges(text: &str, query: &str) -> Vec<std::ops::Range<usize>> {
    if query.is_empty() {
        return vec![];
    }
    let lower = text.to_lowercase();
    let mut matches = lower.match_indices(query).peekable();
    if matches.peek().is_none() {
        return vec![];
    }
    let mut byte = 0;
    let offsets: Vec<usize> = text.chars().map(|ch| {
        let start = byte;
        byte += ch.to_lowercase().map(char::len_utf8).sum::<usize>();
        start
    }).collect();
    matches.map(|(start, word)| {
        let left = offsets.partition_point(|&at| at <= start).saturating_sub(1);
        let right = offsets.partition_point(|&at| at < start + word.len());
        left..right
    }).collect()
}

pub(super) struct FindPaint {
    query: String,
    current: Option<(String, usize)>,
}

impl FindPaint {
    pub(super) fn mark<'a>(&self, ui: &Ui, start: egui::layers::ShapeIdx, items: impl Iterator<Item = &'a Item>) -> Option<egui::Rect> {
        let current = self.current.as_ref().and_then(|(id, occurrence)| {
            let mut prior = 0;
            for item in items {
                if &item.id == id {
                    return Some(prior + occurrence);
                }
                prior += item.text.to_lowercase().matches(self.query.as_str()).count();
            }
            None
        });
        let mut occurrence = 0;
        let mut active = None;
        let marks = ui.ctx().graphics(|layers| {
            let mut marks = Vec::new();
            if let Some(list) = layers.get(ui.layer_id()) {
                for clipped in list.all_entries().skip(start.0 + 1) {
                    let egui::Shape::Text(text) = &clipped.shape else { continue };
                    let mut ranges = find_ranges(text.galley.text(), &self.query).into_iter().peekable();
                    if ranges.peek().is_none() {
                        continue;
                    }
                    let mut row_start = 0;
                    for row in &text.galley.rows {
                        let row_end = row_start + row.glyphs.len();
                        while let Some(range) = ranges.peek().filter(|range| range.start < row_end) {
                            let start = range.start.saturating_sub(row_start);
                            let end = range.end.min(row_end) - row_start;
                            let rect = row.glyphs[start..end].iter().fold(egui::Rect::NOTHING, |rect, glyph| rect.union(glyph.logical_rect()))
                                .translate(text.pos.to_vec2() + row.pos.to_vec2()).expand2(egui::vec2(1.0, 0.0));
                            let selected = current == Some(occurrence);
                            if selected {
                                active.get_or_insert(rect);
                            }
                            let rect = rect.intersect(clipped.clip_rect);
                            if rect.is_positive() {
                                let (fill, stroke) = p().find_highlight(selected);
                                marks.push(egui::Shape::rect_filled(rect, 3, fill));
                                if selected {
                                    marks.push(egui::Shape::rect_stroke(rect, 3, stroke, egui::StrokeKind::Inside));
                                }
                            }
                            if range.end > row_end + usize::from(row.ends_with_newline) {
                                break;
                            }
                            ranges.next();
                            occurrence += 1;
                        }
                        row_start = row_end + usize::from(row.ends_with_newline);
                    }
                }
            }
            marks
        });
        ui.painter().extend(marks);
        active
    }
}

impl Find {
    pub(super) fn paint(&self) -> Option<FindPaint> {
        (!self.query.is_empty()).then(|| FindPaint { query: self.query.to_lowercase(), current: self.current.clone() })
    }

    pub(super) fn bar(&mut self, ui: &mut Ui, shown: &[&Item], edit_id: &'static str) -> (bool, Option<String>) {
        let mut close = false;
        let mut jump = None;
        Frame::new().inner_margin(Margin::symmetric(20, 4)).show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.label(ico(icon::MAGNIFYING_GLASS).color(p().muted));
                let width = (ui.available_width() - 160.0).clamp(40.0, 220.0);
                let edit = ui.add(text_field(egui::TextEdit::singleline(&mut self.query)).id(egui::Id::new(edit_id)).hint_text("Find in thread").desired_width(width));
                if !self.focused {
                    edit.request_focus();
                    self.focused = true;
                }
                let hits = find_matches(shown.iter().map(|i| i.text.as_str()), &self.query);
                let (enter, up, down) = ui.input(|i| (i.key_pressed(Key::Enter), i.key_pressed(Key::ArrowUp), i.key_pressed(Key::ArrowDown)));
                let mut step = None;
                let settling = ui.data(|d| d.get_temp(egui::Id::new(SETTLING)).unwrap_or(false));
                if edit.changed() {
                    self.wanted = None;
                } else if self.wanted.is_some() && !shown.is_empty() {
                    ui.ctx().request_repaint();
                }
                if let Some(id) = self.wanted.take_if(|_| !shown.is_empty() && !settling) {
                    step = hits.iter().rposition(|&(hit, _)| shown[hit].id == id);
                } else if edit.changed() {
                    step = Some(0);
                } else if edit.lost_focus() && enter {
                    edit.request_focus();
                    step = Some(find_step(self.at, hits.len(), ui.input(|i| i.modifiers.shift)));
                } else if edit.has_focus() && (up || down) {
                    step = Some(find_step(self.at, hits.len(), up));
                }
                self.at = step.unwrap_or(self.at).min(hits.len().saturating_sub(1));
                let label = match (self.query.is_empty(), hits.len()) {
                    (true, _) => String::new(),
                    (false, 0) => "No matches".into(),
                    (false, n) => format!("{}/{n}", self.at + 1),
                };
                ui.label(tag(&label));
                for (back, icon, name) in [(true, icon::CARET_UP, "Previous match"), (false, icon::CARET_DOWN, "Next match")] {
                    if icon_button(ui, icon, name, false, !hits.is_empty()).on_hover_text(name).clicked() {
                        edit.request_focus();
                        step = Some(find_step(self.at, hits.len(), back));
                    }
                }
                if close_button(ui, "Close", false, 24.0).clicked() {
                    close = true;
                }
                if let Some(at) = step {
                    if at != self.at {
                        ui.ctx().request_repaint();
                    }
                    self.at = at;
                }
                self.current = hits.get(self.at).map(|&(hit, occurrence)| (shown[hit].id.clone(), occurrence));
                if step.is_some() {
                    jump = self.current.as_ref().map(|(id, _)| id.clone());
                }
            });
        });
        if ui.input(|i| i.events.iter().any(first_escape)) && !egui::Popup::is_any_open(ui.ctx()) {
            ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::Escape));
            close = true;
        }
        (close, jump)
    }
}

/// The match after `at` (before it when `back`) among `len`, wrapping at both ends.
pub(super) fn find_step(at: usize, len: usize, back: bool) -> usize {
    let at = at.min(len.saturating_sub(1));
    match (len, back) {
        (0, _) => 0,
        (_, true) => (at + len - 1) % len,
        (_, false) => (at + 1) % len,
    }
}

pub(super) fn resume_notice(item: &Item) -> bool {
    item.kind == Kind::Notice && item.text.starts_with("Resumes at ")
}

pub(super) fn approval_frame(waiting: bool) -> Frame {
    if waiting { card(p().raised).stroke(Stroke::new(1.0, p().warn.gamma_multiply(0.45))) } else { card(p().tint) }
}

const TRANSCRIPT_SPACING: f32 = 16.0;
const PROMPT_MARGIN: Margin = Margin::symmetric(12, 8);
const PROMPT_RADIUS: u8 = 14;
const USER_ACTION_HEIGHT: f32 = 18.0;

pub(super) fn prompt_width(ui: &Ui) -> f32 {
    (ui.available_width() * 0.86 - f32::from(PROMPT_MARGIN.left + PROMPT_MARGIN.right)).max(0.0)
}

pub(super) fn prompt_bubble() -> Frame {
    Frame::new().fill(p().prompt).corner_radius(PROMPT_RADIUS).inner_margin(PROMPT_MARGIN)
}

pub(super) fn transcript_loading(ui: &mut Ui, id: egui::Id, actions: bool) {
    let skeleton = Skeleton::new(ui, id);
    ui.scope(|ui| {
        ui.spacing_mut().item_spacing.y = TRANSCRIPT_SPACING;
        let width = ui.available_width();
        let prompt = prompt_width(ui) * 0.7;
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 4.0;
            ui.with_layout(Layout::right_to_left(Align::Min), |ui| {
                let height = ui.fonts_mut(|f| f.row_height(&writing(14.0))) + f32::from(PROMPT_MARGIN.top + PROMPT_MARGIN.bottom);
                skeleton.block(ui, prompt + f32::from(PROMPT_MARGIN.left + PROMPT_MARGIN.right), height, f32::from(PROMPT_RADIUS));
            });
            if actions {
                ui.allocate_space(egui::vec2(0.0, USER_ACTION_HEIGHT));
            }
        });
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            for fraction in [0.86, 0.69, 0.48] {
                skeleton.label(ui, width * fraction, voice(15.5));
            }
        });
        ui.horizontal(|ui| {
            ui.add_space(ui.spacing().button_padding.x);
            skeleton.block(ui, 9.0, 9.0, 2.0);
            skeleton.block(ui, 14.0, 14.0, 3.0);
            skeleton.label(ui, 32.0, medium(14.0));
            skeleton.label(ui, width * 0.36, mono(13.5));
        });
    });
}

fn toggles_id() -> egui::Id {
    egui::Id::new("window-toggles")
}

/// How much of this bar's right end the window toggles cover, with a gap beside them.
pub(super) fn under_toggles(ui: &Ui) -> f32 {
    let toggles = ui.ctx().memory(|m| m.area_rect(toggles_id()));
    // A sliding side panel reaches past the window; counting that would widen its header and stall the slide.
    let right = ui.max_rect().right().min(ui.ctx().content_rect().right());
    toggles.filter(|t| t.y_range().intersects(ui.max_rect().y_range())).map_or(0.0, |t| (right - t.left() + 8.0).max(0.0))
}

/// Takes back a click on an issue or pull request link, so it opens in Leo.
pub(super) fn take_repo_link(ctx: &egui::Context, start: usize, homes: &[String]) -> Option<crate::github::Entry> {
    ctx.output_mut(|out| {
        let idx = out.commands.iter().enumerate().skip(start).find_map(|(i, cmd)| {
            let egui::OutputCommand::OpenUrl(open) = cmd else { return None };
            homes.iter().find_map(|home| match crate::github::pasted(&open.url, home) {
                Some(Ok(entry)) if crate::github::same_repo(&entry.url, home) => Some((i, entry)),
                _ => None,
            })
        })?;
        out.commands.remove(idx.0);
        Some(idx.1)
    })
}

impl App {
    pub(super) fn transcript_unloaded(&self, id: &str) -> bool {
        self.core.lock().thread(id).is_some_and(|t| !t.loaded)
    }

    pub(super) fn load_transcript(&mut self, ctx: &egui::Context, id: &str) {
        if self.transcript_loads.get(id).is_some_and(|slot| slot.lock().unwrap().is_some()) {
            self.transcript_loads.remove(id);
        }
        if self.transcript_unloaded(id) && !self.transcript_loads.contains_key(id) {
            let core = self.core.clone();
            let thread = id.to_owned();
            self.transcript_loads.insert(id.to_owned(), spawn_job(ctx, move || core.ensure_loaded(&thread)));
        }
    }

    pub(super) fn cached_child_line(&mut self, ctx: &egui::Context, child: &str, rev: u64) -> &str {
        let entry = self.child_lines.entry(child.to_owned()).or_default();
        if let Some((loaded_rev, line)) = entry.job.as_ref().and_then(|(rev, slot)| slot.lock().unwrap().take().map(|line| (*rev, line))) {
            entry.rev = Some(loaded_rev);
            entry.line = line;
            entry.job = None;
        }
        if entry.rev != Some(rev) && entry.job.is_none() {
            let delay = entry.last_request.map_or(Duration::ZERO, |at| Duration::from_millis(200).saturating_sub(at.elapsed()));
            if delay.is_zero() {
                let core = self.core.clone();
                let child = child.to_owned();
                entry.last_request = Some(Instant::now());
                entry.job = Some((rev, spawn_job(ctx, move || core.child_line(&child))));
            } else {
                ctx.request_repaint_after(delay);
            }
        }
        &entry.line
    }

    pub(super) fn main(&mut self, ui: &mut Ui, stop_shortcut: bool) {
        let notice = self.core.lock().notice.clone();
        if let Some(text) = notice {
            let right = under_toggles(ui).max(12.0) as i8;
            card(p().raised).shadow(lift()).outer_margin(Margin { left: 12, right, top: 12, bottom: 12 }).show(
                ui,
                |ui| {
                    ui.horizontal(|ui| {
                        ui.label(ico(icon::WARNING).color(p().muted));
                        ui.add(egui::Label::new(RichText::new(&text).color(p().text)).wrap());
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if icon_button(ui, icon::X, "Dismiss", false, true).on_hover_text("Dismiss").clicked() {
                                self.core.update(|st| st.notice = None);
                            }
                        });
                    });
                },
            );
        }
        if self.show_agents {
            self.agents_page(ui);
            return;
        }
        if self.compare.is_some() {
            self.compare_page(ui);
            return;
        }
        if self.captain_form.is_some() {
            self.captain_page(ui);
            return;
        }
        if self.review_page.is_some() {
            self.review_page(ui);
            return;
        }
        let Some(_) = &self.project else {
            self.first_run(ui);
            return;
        };
        if self.thread.is_some() {
            self.composing = false;
        }
        self.watch_visit(ui.input(|i| i.viewport().focused.unwrap_or(true)));
        if self.shown != self.thread {
            // A different transcript: drop caches that belonged to the old one.
            self.md = Default::default();
            self.child_lines.clear();
            self.find = None;
            self.shown = self.thread.clone();
            if let Some(id) = &self.thread {
                self.clear_unread(id);
            }
            let at_last = self.core.lock().settings.open_at_last;
            // Items already on screen when a thread opens do not fade in.
            let now = ui.input(|i| i.time);
            ui.data_mut(|d| {
                d.insert_temp(egui::Id::new("arrive-open"), now);
                d.insert_temp(egui::Id::new(SETTLING), true);
                let fresh = d.get_temp::<egui::Vec2>(egui::Id::new(("transcript-scroll-offset", self.thread.as_deref().unwrap_or_default()))).is_none();
                let found = d.get_temp::<(String, u8)>(egui::Id::new(FIND_JUMP)).is_some();
                d.insert_temp(egui::Id::new(OPEN_AT_LAST), at_last && fresh && !found);
            });
            self.core.set_focus(self.thread.as_deref());
        }
        if let Some((_, query, item)) = self.find_next.take_if(|next| self.thread.as_ref() == Some(&next.0)) {
            self.find = Some(Find { query, wanted: Some(item), ..Default::default() });
        }
        self.transcript_loads.retain(|_, slot| slot.lock().unwrap().is_none());
        if let Some(id) = self.thread.clone() {
            self.load_transcript(ui.ctx(), &id);
        }
        {
            let mut st = self.core.lock();
            // Not `thread_mut`: copying must not bump the revision it is keyed on.
            match self.thread.as_ref().and_then(|id| st.threads.iter_mut().find(|t| &t.id == id)) {
                Some(t) if !matches!(&self.focused, Some((rev, f)) if f.id == t.id && *rev == t.rev && f.loaded == t.loaded) => {
                    match &mut self.focused {
                        Some((rev, f)) => {
                            t.copy_into(f);
                            *rev = t.rev;
                        }
                        None => self.focused = Some((t.rev, t.clone())),
                    }
                }
                None => self.focused = None,
                _ => {}
            }
        }
        self.begin_visit();
        if let Some((_, t)) = self.focused.as_ref().filter(|(_, t)| t.loaded)
            && ui.data_mut(|d| d.remove_temp::<bool>(egui::Id::new(OPEN_AT_LAST))) == Some(true)
            && let Some(id) = super::visit::opening_message(&self.core.lock(), t)
        {
            ui.data_mut(|d| d.insert_temp(egui::Id::new(FIND_JUMP), (id.to_owned(), 0u8)));
        }
        // Taken for the frame so drawing can borrow `self` mutably; put back below.
        let mut focused = self.focused.take();
        let thread = focused.as_ref().map(|(_, t)| t);
        self.overlaps = thread.map_or_else(Vec::new, |t| overlaps(&self.core.lock(), &t.id));
        self.header(ui, thread);
        self.find_bar(ui, thread);
        self.focused = focused;
        let right = ui.available_rect_before_wrap().right();
        self.overview_card(ui);
        focused = self.focused.take();
        let thread = focused.as_ref().map(|(_, t)| t);
        let available = ui.available_rect_before_wrap();
        let covered = right - available.right();
        if let Some(t) = thread.filter(|t| (t.settled || t.snooze.is_some()) && !t.archived) {
            let (glyph, text, verb) = match t.snooze {
                Some(snooze) => (icon::CLOCK, format!("Snoozed until {}", crate::core::snooze::long_label(crate::core::unix_now(), snooze.until)), "Wake"),
                None => (icon::CHECK, "Settled · Sending a message also brings this thread back.".to_string(), "Unsettle"),
            };
            ui.add_space(24.0);
            column_beside(ui, covered, |ui| {
                card(p().tint).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        ui.label(ico(glyph).color(p().muted));
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            let button = ui.add(primary_button(verb).min_size(egui::vec2(78.0, 32.0)));
                            self.hot.insert("unsettle", button.rect);
                            if button.clicked() {
                                if t.snooze.is_some() {
                                    self.wake_thread(&t.id);
                                } else {
                                    self.core.set_settled(&t.id, false);
                                }
                            }
                            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                                ui.add(egui::Label::new(RichText::new(&text).font(medium(14.0)).color(p().muted)).wrap());
                            });
                        });
                    });
                });
            });
            ui.add_space(12.0);
        }
        let available = ui.available_rect_before_wrap();
        let mut written = egui::Rangef::NOTHING;
        let composer = egui::Panel::bottom("composer").frame(Frame::NONE).show_separator_line(false).show(ui, |ui| {
            ui.set_max_height(available.height());
            column_beside(ui, covered, |ui| {
                written = ui.max_rect().x_range();
                self.rule_offer_card(ui, thread);
                self.composer(ui, thread, stop_shortcut);
            });
        });
        self.hot.insert("composer", egui::Rect::from_x_y_ranges(written, composer.response.rect.y_range()));
        if (composer.response.rect.bottom() - available.bottom()).abs() > 0.5 {
            ui.ctx().request_discard("composer height changed");
        }
        let thread_id = thread.map(|t| t.id.as_str());
        let jump_id = jump_to_latest_id(thread_id);
        if ui.input(|i| i.smooth_scroll_delta().y != 0.0) {
            ui.data_mut(|d| d.remove::<bool>(jump_id));
        }
        let jump = ui.data(|d| d.get_temp::<bool>(jump_id)).unwrap_or(false);
        let mut start_action = None;
        let homes: Vec<String> = {
            let ctx = ui.ctx().clone();
            self.poll_repo_url(&ctx);
            self.home_repo().into_iter().chain(self.repo_urls()).collect()
        };
        let mut clicked_link = None;
        let started = thread.is_some_and(|t| !t.loaded || !t.items.is_empty() || t.busy());
        let (scroll, resized) = transcript_area(ui, ("transcript", thread_id, started), started, |ui| {
            column_beside(ui, covered, |ui| {
                ui.add_space(24.0);
                let cmd_start = ui.ctx().output(|o| o.commands.len());
                match thread {
                    Some(t) if !t.loaded => transcript_loading(ui, ui.id().with(("transcript-loading", &t.id)), !t.is_worker() && !t.is_side_chat()),
                    Some(t) if !t.items.is_empty() || t.busy() => self.transcript(ui, t),
                    _ => start_action = self.empty_state(ui),
                }
                clicked_link = take_repo_link(ui.ctx(), cmd_start, &homes);
                ui.add_space(16.0);
                if jump {
                    // Scroll to the real end of this frame's layout; rows measured on the way grow it, so the
                    // flag stays until the bottom holds (checked below).
                    ui.scroll_to_cursor_animation(Some(egui::Align::BOTTOM), egui::style::ScrollAnimation::duration(0.35));
                }
            });
        });
        match clicked_link {
            Some(entry) if entry.pull => self.open_pull(entry.url),
            Some(entry) => self.open_issue(entry.url),
            None => {}
        }
        self.prompt_step = None;
        // Set directly: egui drops a queued scroll when the wheel moves in the same frame.
        if let Some(t) = thread
            && let Some((shift, shifted)) = ui.data_mut(|d| d.remove_temp::<(f32, bool)>(egui::Id::new((SCROLL_SHIFT, &t.id))))
        {
            let mut state = scroll.state;
            state.offset.y += shift;
            state.store(ui.ctx(), scroll.id);
            if shifted {
                ui.ctx().request_discard("rows above the view changed height");
            }
            ui.ctx().request_repaint();
        }
        if let Some(t) = thread {
            ui.data_mut(|d| d.insert_temp(egui::Id::new(("transcript-scroll-offset", &t.id)), scroll.state.offset));
            if self.selection_bar.as_ref().is_some_and(|b| b.thread == t.id && (scroll.state.offset - b.scroll).length() > 0.5) {
                self.selection_bar = None;
            }
        }
        let viewport = scroll.inner_rect;
        if let Some(t) = thread.filter(|t| t.loaded && !self.in_side_chat) {
            self.turn_map(ui, t, &scroll, written.min);
        }
        let stuck = !started || scroll.content_size.y - viewport.height() - scroll.state.offset.y <= 0.5;
        if let Some(t) = thread {
            ui.data_mut(|d| d.insert_temp(egui::Id::new((SCROLL_STUCK, &t.id)), stuck));
        }
        if jump {
            if scroll.content_size.y - viewport.height() - scroll.state.offset.y <= 2.0 {
                ui.data_mut(|d| d.remove::<bool>(jump_id));
            } else {
                ui.ctx().request_repaint();
            }
        }
        // The first frame of a thread is drawn again until its end holds still, so it is never seen on its way there.
        if thread.is_some_and(|t| t.loaded) && ui.data(|d| d.get_temp(egui::Id::new(SETTLING)).unwrap_or(false)) {
            if resized || ui.data(|d| d.get_temp::<(String, u8)>(egui::Id::new(FIND_JUMP))).is_some() {
                ui.ctx().request_discard("a thread opens where it will stay");
            }
            if !ui.ctx().will_discard() {
                ui.data_mut(|d| d.remove::<bool>(egui::Id::new(SETTLING)));
            }
        }
        if started && viewport.height() >= 36.0 && scroll.content_size.y - viewport.height() - scroll.state.offset.y > 2.0 {
            let size = egui::vec2(viewport.width().min(126.0), 26.0);
            let (min, max) = column_span(viewport.x_range(), covered);
            let rect = egui::Rect::from_center_size(egui::pos2((min + max) / 2.0, viewport.bottom() - 22.0), size);
            let button = egui::Button::new(RichText::new("Jump to latest").color(p().text))
                .fill(p().raised)
                .stroke(Stroke::new(1.0, p().line))
                .corner_radius(13);
            if ui.place(rect, button).clicked() {
                ui.data_mut(|d| d.insert_temp(jump_id, true));
                ui.ctx().request_repaint();
            }
        }
        if let Some(t) = thread.filter(|t| t.loaded) {
            self.lineage_popover(ui, t);
        }
        if let Some(t) = thread.filter(|t| t.loaded && !t.busy() && self.thread.as_ref() == Some(&t.id))
            && ui.input(|i| i.focused)
            && self.seen_turn.get(&t.id) != Some(&t.turn)
        {
            self.seen_turn.insert(t.id.clone(), t.turn);
            self.clear_unread(&t.id);
            ui.ctx().request_repaint();
        }
        if self.focused.is_none() {
            self.focused = focused;
        }
        match start_action {
            Some(StartAction::Thread(project, id)) => self.open_thread(project, id),
            Some(StartAction::Issues(project, dir)) => self.open_issues(ui.ctx(), project, dir),
            Some(StartAction::Changes) => {
                self.editor.tab = super::changes::RightTab::Changes;
                self.set_panel(true);
            }
            Some(StartAction::Schedules) => self.open_schedules(),
            None => {}
        }
    }

    /// The ⇧⌘F bar under the header: the match count, and Enter or ↓ / ↑ to step. A step asks `transcript` to scroll there.
    fn find_bar(&mut self, ui: &mut Ui, t: Option<&Thread>) {
        let (Some(find), Some(t)) = (self.find.as_mut(), t) else { return };
        let docked = composer::pending_approval(t).map(|i| i.id.as_str());
        let failure = composer::shown_failure(ui, t).map(|i| i.id.as_str());
        let hide = self.tools_hidden && !self.details;
        let shown: Vec<&Item> = t.items.iter().filter(|i| {
            (self.details || i.kind != Kind::Thinking) && !(hide && i.kind == Kind::Tool && !i.failed(t.provider)) && docked != Some(i.id.as_str())
                && failure != Some(i.id.as_str()) && !resume_notice(i)
        }).collect();
        let (close, jump) = find.bar(ui, &shown, FIND_EDIT);
        if let Some(id) = jump {
            let now = ui.input(|i| i.time);
            ui.data_mut(|d| {
                d.insert_temp(egui::Id::new(FIND_JUMP), (id.clone(), 0u8));
                d.insert_temp(egui::Id::new(FIND_HIT), (id, now));
            });
            ui.ctx().request_repaint();
        }
        if close {
            self.find = None;
            ui.data_mut(|d| {
                d.remove_temp::<(String, u8)>(egui::Id::new(FIND_JUMP));
                d.remove_temp::<(String, f64)>(egui::Id::new(FIND_HIT));
            });
        }
    }

    fn focused_captain(&self) -> Option<crate::state::Captain> {
        let id = self.thread.as_deref()?;
        self.core.lock().thread(id)?.captain.clone()
    }

    fn follow_first_run(&mut self, ctx: &egui::Context) {
        self.signed_in();
        let fresh = self.providers.as_ref().and_then(|slot| slot.lock().unwrap_or_else(|e| e.into_inner()).clone());
        let checking = fresh.is_none();
        if let Some(info) = fresh {
            self.turn_on_found(&info);
            self.first_run.known = Some(info);
        }
        let terminal_open = self.terminal_cmd.is_some() || !self.auth_shells.is_empty();
        let run = &mut self.first_run;
        if let Some(github) = finished(&mut run.github_job) {
            run.github = Some(github);
        }
        if let Some(folders) = finished(&mut run.folders_job) {
            run.folders = folders;
        }
        let _ = finished(&mut run.provider_job);
        let closed = run.waiting.is_some() && !terminal_open;
        if closed {
            run.waiting = None;
        }
        if cfg!(test) {
            return;
        }
        let (returned, focused) = ctx.input(|i| (i.events.contains(&egui::Event::WindowFocused(true)), i.viewport().focused != Some(false)));
        let first = run.checked.is_none();
        let rested = run.checked.is_none_or(|at| at.elapsed() >= FIRST_RUN_EVERY);
        let waiting = run.waiting;
        if waiting.is_some() {
            ctx.request_repaint_after(FIRST_RUN_EVERY);
        }
        let all = first || closed || (returned && rested);
        if !all && !(waiting.is_some() && focused && rested) {
            return;
        }
        run.checked = Some(Instant::now());
        if (all || waiting == Some(FirstRunEffect::GitHubSignIn)) && run.github_job.is_none() {
            run.github_job = Some(spawn_job(ctx, check_github));
        }
        if first {
            self.first_run.folders_job = Some(self.past_folders(ctx));
        } else if returned && !checking {
            self.recheck_providers(ctx);
        } else if !checking
            && let Some(FirstRunEffect::SignIn(provider) | FirstRunEffect::Install(provider)) = waiting
            && self.first_run.provider_job.is_none()
        {
            self.first_run.provider_job = self.recheck_provider(ctx, provider);
        }
    }

    fn first_run(&mut self, ui: &mut Ui) {
        self.follow_first_run(ui.ctx());
        let steps = first_run_steps(self.first_run.known.as_ref(), self.first_run.github, self.first_run.waiting);
        if !steps.iter().any(|step| matches!(step.action, StepAction::Waiting(_))) {
            self.first_run.waiting = None;
        }
        let folders = self.first_run.folders.clone();
        let mut clicked = None;
        let mut opened = None;
        egui::ScrollArea::vertical().id_salt("first-run").auto_shrink([false, true]).show(ui, |ui| {
            let width = (ui.available_width() - 40.0).clamp(240.0, 520.0);
            ui.add_space((ui.available_height() * 0.1).max(24.0));
            ui.vertical_centered(|ui| {
                app_mark(ui, 48.0);
                ui.add_space(10.0);
                ui.label(RichText::new("Welcome to Leo").font(medium(20.0)).color(p().text));
                ui.add_space(6.0);
                ui.label(RichText::new("Set up any one agent to start.").color(p().muted));
                ui.add_space(20.0);
                ui.allocate_ui_with_layout(egui::vec2(width, 0.0), Layout::top_down(Align::Min), |ui| {
                    ui.set_width(width);
                    ui.spacing_mut().item_spacing.y = 0.0;
                    for step in &steps {
                        checks::hairline(ui);
                        if let Some(effect) = self.first_run_row(ui, step) {
                            clicked = Some(effect);
                        }
                    }
                    checks::hairline(ui);
                    if !folders.is_empty() {
                        ui.add_space(24.0);
                        ui.label(RichText::new("Projects found on this Mac").color(p().muted));
                        ui.add_space(10.0);
                        for (at, folder) in folders.iter().enumerate() {
                            checks::hairline(ui);
                            if self.found_folder_row(ui, at, folder) {
                                opened = Some(folder.0.clone());
                            }
                        }
                        checks::hairline(ui);
                    }
                });
                ui.add_space(24.0);
                let label = if folders.is_empty() { "Open a project" } else { "Open another project" };
                let content = (ico(icon::FOLDER).color(p().on_accent), RichText::new(label).font(medium(13.0)).color(p().on_accent));
                let button = egui::Button::new(content).fill(p().accent).corner_radius(8).min_size(egui::vec2(0.0, 38.0));
                let resp = ui.add(button).on_hover_cursor(egui::CursorIcon::PointingHand);
                resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, label));
                if resp.has_focus() {
                    ui.painter().rect_stroke(resp.rect.expand(3.0), 10, Stroke::new(2.0, p().text), egui::StrokeKind::Inside);
                }
                if resp.gained_focus() {
                    resp.scroll_to_me(None);
                }
                self.hot.insert("first-run-open", resp.rect);
                if resp.clicked() {
                    clicked = Some(FirstRunEffect::OpenProject);
                }
                ui.add_space(8.0);
                let ask = ui.add(egui::Button::new(RichText::new("Ask without a project").color(p().muted)).frame_when_inactive(false).corner_radius(8).min_size(egui::vec2(0.0, 30.0)));
                if ask.gained_focus() {
                    ask.scroll_to_me(None);
                }
                self.hot.insert("first-run-ask", ask.rect);
                if ask.clicked() {
                    clicked = Some(FirstRunEffect::Ask);
                }
                ui.add_space(8.0);
                ui.label(RichText::new("A folder, a Git URL or a past terminal chat").size(12.0).color(p().faint));
                ui.add_space(24.0);
            });
        });
        if let Some(folder) = opened {
            self.open_past_folder(&folder);
        }
        if let Some(effect) = clicked {
            self.run_first_run(ui.ctx(), effect);
        }
    }

    fn close_sign_in(&mut self) {
        let shells = std::mem::take(&mut self.auth_shells);
        self.drawer_shells.discard(&shells);
    }

    pub(super) fn stop_sign_in(&mut self) {
        self.terminal_cmd = None;
        self.recheck_on_terminal_exit = false;
        self.close_sign_in();
        self.hide_terminal_drawer();
    }

    fn run_first_run(&mut self, ctx: &egui::Context, effect: FirstRunEffect) {
        if effect.uses_terminal() {
            self.close_sign_in();
            self.first_run.waiting = Some(effect);
            self.first_run.checked = Some(Instant::now());
        }
        match effect {
            FirstRunEffect::SignIn(provider) => {
                let at = Provider::ALL.iter().position(|p| *p == provider);
                let info = at.and_then(|at| self.first_run.known.as_ref().map(|all| all[at].clone())).unwrap_or_default();
                self.start_provider_sign_in(provider, info.binary.as_deref(), &info.path);
            }
            FirstRunEffect::Install(provider) => self.start_provider_install(provider),
            FirstRunEffect::GitHubSignIn => {
                self.recheck_on_terminal_exit = true;
                self.launch_terminal_command("gh auth login".into());
            }
            FirstRunEffect::GitHubInstall => ctx.open_url(egui::OpenUrl::new_tab("https://cli.github.com")),
            FirstRunEffect::Stop => {
                self.first_run.waiting = None;
                self.stop_sign_in();
            }
            FirstRunEffect::Settings => self.open_providers(),
            FirstRunEffect::OpenProject => self.open_project(),
            FirstRunEffect::Ask => self.ask_without_project(),
        }
    }

    fn first_run_row(&mut self, ui: &mut Ui, step: &FirstRunStep) -> Option<FirstRunEffect> {
        let busy = self.first_run.waiting.is_some();
        let mut clicked = None;
        let mut hot = None;
        let mut set_up = None;
        first_run_line(
            ui,
            |ui| match &step.action {
                StepAction::Ready => {
                    ui.label(RichText::new("Ready").color(p().faint));
                    ui.label(ico(icon::CHECK).color(p().good));
                }
                StepAction::Checking => {
                    ui.label(RichText::new("Checking…").color(p().faint));
                }
                StepAction::Waiting(label) => {
                    let stop = tip_icon_button(ui, icon::X, "Stop and close the terminal", true);
                    hot = Some(("first-run-stop", stop.rect));
                    if stop.clicked() {
                        clicked = Some(FirstRunEffect::Stop);
                    }
                    ui.label(RichText::new(*label).color(p().faint));
                    loading_spinner(ui, 14.0);
                }
                StepAction::Button { label, accessible, effect } => {
                    let enabled = !(busy && effect.uses_terminal());
                    let resp = ui.add_enabled(enabled, secondary_button(label));
                    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, enabled, *accessible));
                    if resp.gained_focus() {
                        resp.scroll_to_me(None);
                    }
                    hot = Some((step.hot_key, resp.rect));
                    let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand).on_disabled_hover_text("Finish the one in the terminal first");
                    let resp = match effect {
                        FirstRunEffect::Install(provider) => resp.on_hover_text(format!("Runs in the terminal: {}", install_command(*provider))),
                        FirstRunEffect::GitHubInstall => resp.on_hover_text("Opens cli.github.com"),
                        FirstRunEffect::Settings => resp.on_hover_text("Could not run the configured CLI"),
                        _ => resp.on_hover_text("Not signed in. Runs its own sign-in in the terminal"),
                    };
                    if resp.clicked() {
                        clicked = Some(*effect);
                    }
                    if let (FirstRunEffect::Install(_), Some(label)) = (effect, step.settings) {
                        let settings = tip_icon_button(ui, icon::GEAR_SIX, label, true);
                        if settings.gained_focus() {
                            settings.scroll_to_me(None);
                        }
                        if settings.clicked() {
                            clicked = Some(FirstRunEffect::Settings);
                        }
                        set_up = Some(settings.rect);
                    }
                }
            },
            |ui| {
                ui.allocate_ui_with_layout(egui::vec2(24.0, 24.0), Layout::centered_and_justified(egui::Direction::LeftToRight), |ui| {
                    match step.provider {
                        Some(provider) => ui.add(provider_logo(provider, 19.0)),
                        None => ui.label(ico(icon::GITHUB_LOGO).size(19.0).color(p().text)),
                    }
                });
                ui.add(egui::Label::new(RichText::new(step.title).font(medium(14.0)).color(p().text)).truncate());
                if !step.detail.is_empty() {
                    ui.add(egui::Label::new(RichText::new(step.detail).color(p().faint)).truncate());
                }
            },
        );
        if let Some((key, rect)) = hot {
            self.hot.insert(key, rect);
        }
        if let Some(rect) = set_up {
            self.hot.insert("first-run-settings", rect);
        }
        clicked
    }

    fn found_folder_row(&mut self, ui: &mut Ui, at: usize, (folder, chats): &(std::path::PathBuf, usize)) -> bool {
        let name = import::short_name(folder);
        let path = tilde(&folder.to_string_lossy(), &std::env::var("HOME").unwrap_or_default());
        let mut open = None;
        first_run_line(
            ui,
            |ui| {
                let resp = ui.add(secondary_button("Open")).on_hover_cursor(egui::CursorIcon::PointingHand);
                resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, format!("Open {name}")));
                if resp.gained_focus() {
                    resp.scroll_to_me(None);
                }
                open = Some((resp.rect, resp.clicked()));
                ui.label(RichText::new(format!("{chats} past chat{}", if *chats == 1 { "" } else { "s" })).color(p().faint));
            },
            |ui| {
                ui.allocate_ui_with_layout(egui::vec2(24.0, 24.0), Layout::centered_and_justified(egui::Direction::LeftToRight), |ui| {
                    ui.label(ico(icon::FOLDER).size(18.0).color(p().muted));
                });
                ui.add(egui::Label::new(RichText::new(&name).font(medium(14.0)).color(p().text)).truncate()).on_hover_text(path);
            },
        );
        let Some((rect, clicked)) = open else { return false };
        if at == 0 {
            self.hot.insert("first-run-folder", rect);
        }
        clicked
    }

    fn empty_state(&mut self, ui: &mut Ui) -> Option<StartAction> {
        let (project_id, project_name, full_path, attention, running_line) = match &self.project {
            Some(id) => {
                let now = crate::core::unix_now();
                let st = self.core.lock();
                let (name, path) = st.project(id).map(|pr| (pr.name.clone(), pr.path.clone())).unwrap_or_default();
                let attention = if self.thread.is_none() { attention_threads(&st, id, now) } else { Vec::new() };
                let running_line = (self.thread.is_none() && !self.composing).then(|| {
                    let busy = st.threads.iter().filter(|t| !t.archived && !t.is_side_chat() && t.busy());
                    let (running, needs) = busy.fold((0, 0), |(r, n), t| (r + 1, n + usize::from(t.status == Status::WaitingApproval)));
                    (running > 0).then(|| home_summary(running, needs))
                }).flatten();
                (Some(id.clone()), name, path, attention, running_line)
            }
            None => (None, String::new(), String::new(), Vec::new(), None),
        };
        let home = std::env::var("HOME").unwrap_or_default();
        let shown = tilde(&full_path, &home);
        let captain = self.focused_captain();
        let outside = self.no_project();
        let is_new_thread = self.thread.is_none();
        let continues = self.thread.as_deref().is_some_and(|id| self.core.lock().thread(id).is_some_and(|t| t.inherited.is_some()));
        let uncommitted = if is_new_thread && !full_path.is_empty() {
            self.uncommitted.count(ui.ctx(), &full_path).filter(|&n| n > 0)
        } else {
            None
        };
        let mut action = None;
        ui.add_space((ui.available_height() * if is_new_thread { 0.14 } else { 0.22 }).max(24.0));
        ui.vertical_centered(|ui| {
            match &captain {
                Some(c) => {
                    sprites::sprite(ui, &c.sprite, 64.0, sprites::Pose::Still);
                }
                None => {
                    app_mark(ui, 48.0);
                }
            }
            ui.add_space(12.0);
            if let Some(c) = &captain {
                ui.label(RichText::new(format!("What should {} do?", c.name)).font(medium(22.0)).color(p().text));
                let role = [&c.role, &c.job].into_iter().filter(|s| !s.trim().is_empty()).map(String::as_str).collect::<Vec<_>>().join(" · ");
                if !role.is_empty() {
                    ui.add_space(4.0);
                    ui.add(egui::Label::new(RichText::new(role.lines().collect::<Vec<_>>().join(" ")).size(13.0).color(p().muted)).truncate())
                        .on_hover_text(role);
                }
                if !project_name.is_empty() {
                    ui.add_space(4.0);
                    ui.add(egui::Label::new(RichText::new(&project_name).color(p().muted)).truncate())
                        .on_hover_text(&shown);
                }
                ui.add_space(24.0);
                self.captain_starters(ui);
                return;
            }
            if continues {
                ui.label(RichText::new("What next?").font(medium(22.0)).color(p().text));
                ui.add_space(4.0);
                ui.label(RichText::new("The agent already knows the earlier chat this continues from.").color(p().muted));
                return;
            }
            if outside {
                ui.label(RichText::new("What do you want to know?").font(medium(22.0)).color(p().text));
                return;
            }
            if is_new_thread && !project_name.is_empty() {
                let mut job = egui::text::LayoutJob::default();
                job.append("What should we build in ", 0.0, egui::TextFormat::simple(medium(22.0), p().text));
                job.append(&project_name, 0.0, egui::TextFormat::simple(medium(22.0), p().link));
                job.append("?", 0.0, egui::TextFormat::simple(medium(22.0), p().text));
                ui.add(egui::Label::new(job).wrap()).on_hover_text(&shown);
                if let Some(line) = &running_line {
                    ui.add_space(4.0);
                    ui.label(RichText::new(line).size(12.0).color(p().faint));
                }
            } else {
                ui.label(RichText::new("What should we build?").font(medium(22.0)).color(p().text));
                if !project_name.is_empty() {
                    ui.add_space(4.0);
                    ui.add(egui::Label::new(RichText::new(&project_name).color(p().muted)).truncate())
                        .on_hover_text(&shown);
                } else if !shown.is_empty() {
                    ui.add_space(4.0);
                    ui.add(egui::Label::new(RichText::new(&shown).color(p().muted)).truncate());
                }
            }
            if !is_new_thread {
                return;
            }
            let width = ui.available_width().min(480.0);
            ui.allocate_ui_with_layout(egui::vec2(width, 0.0), Layout::top_down(Align::Min), |ui| {
                ui.set_width(width);
                ui.spacing_mut().item_spacing.y = 0.0;
                if !attention.is_empty() {
                    ui.add_space(22.0);
                    ui.label(RichText::new("Pick up where you left off").font(medium(11.5)).color(p().faint));
                    ui.add_space(8.0);
                    for item in &attention {
                        let (glyph, color) = if item.waiting { (icon::WARNING, p().warn) } else { (icon::X_CIRCLE, p().bad) };
                        let label = format!("{}: {}", item.title, item.subtitle);
                        if start_row(ui, glyph, color, &item.title, &item.subtitle, &label).clicked() {
                            action = Some(StartAction::Thread(item.project.clone(), item.id.clone()));
                        }
                    }
                }
                ui.add_space(22.0);
                ui.label(RichText::new("Start from").font(medium(11.5)).color(p().faint));
                ui.add_space(8.0);
                if let Some(id) = &project_id && !full_path.is_empty() {
                    let resp = start_row(ui, icon::GITHUB_LOGO, p().muted, "An issue or pull request", "", "Start from a GitHub issue or pull request");
                    self.hot.insert("start-issues", resp.rect);
                    if resp.clicked() {
                        action = Some(StartAction::Issues(id.clone(), full_path.clone()));
                    }
                }
                if let Some(count) = uncommitted {
                    let label = format!("Review {count} uncommitted file{}", if count == 1 { "" } else { "s" });
                    let resp = start_row(ui, icon::GIT_DIFF, p().muted, &label, "", &label);
                    self.hot.insert("start-review", resp.rect);
                    if resp.clicked() {
                        action = Some(StartAction::Changes);
                    }
                }
                let resp = start_row(ui, icon::CLOCK, p().muted, "A scheduled task", "", "Open scheduled tasks");
                self.hot.insert("start-schedules", resp.rect);
                if resp.clicked() {
                    action = Some(StartAction::Schedules);
                }
            });
        });
        action
    }

    fn captain_starters(&mut self, ui: &mut Ui) {
        let width = ui.available_width().min(600.0);
        let columns = if width >= 400.0 { 3 } else { 1 };
        let gap = 12.0;
        let tile_width = (width - gap * (columns - 1) as f32) / columns as f32;
        ui.allocate_ui_with_layout(egui::vec2(width, 0.0), Layout::top_down(Align::Min), |ui| {
            ui.spacing_mut().item_spacing.y = gap;
            for tiles in CAPTAIN_STARTERS.chunks(columns) {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = gap;
                    for &(glyph, title, subtitle, prompt) in tiles {
                        let (rect, response) = ui.allocate_exact_size(egui::vec2(tile_width, 110.0), Sense::click());
                        response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, title));
                        ui.painter().rect_filled(rect, 12, row_fill(ui, &response, false));
                        let stroke = if response.has_focus() { Stroke::new(2.0, p().text) } else { Stroke::new(1.0, p().line) };
                        ui.painter().rect_stroke(rect, 12, stroke, egui::StrokeKind::Inside);
                        let mut tile = ui.new_child(egui::UiBuilder::new().max_rect(rect.shrink(12.0)).layout(Layout::top_down(Align::Min)));
                        tile.style_mut().interaction.selectable_labels = false;
                        tile.label(ico(glyph).size(17.0).color(p().muted));
                        tile.add_space(4.0);
                        tile.add(egui::Label::new(RichText::new(title).font(medium(14.0)).color(p().text)).wrap());
                        tile.add(egui::Label::new(RichText::new(subtitle).size(12.0).color(p().faint)).wrap());
                        if response.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                            self.recall(prompt);
                            ui.ctx().request_repaint();
                        }
                    }
                });
            }
        });
    }

    /// Drawn at the window's top right by whichever bar is there, so they never move when toggled.
    /// Drawn once, anchored to the window's top right, so they stay still while panels slide.
    pub(super) fn window_toggles(&mut self, ctx: &egui::Context) {
        egui::Area::new(toggles_id()).anchor(egui::Align2::RIGHT_TOP, egui::vec2(-16.0, 8.0)).show(ctx, |ui| {
            Frame::new()
                .fill(p().page)
                .stroke(Stroke::new(1.0, p().line))
                .corner_radius(CornerRadius::same(10))
                .inner_margin(Margin::symmetric(4, 2))
                .show(ui, |ui| {
                    ui.allocate_ui_with_layout(egui::vec2(72.0, 30.0), Layout::left_to_right(Align::Center), |ui| {
                        if toggle_button(ui, icon::TERMINAL_WINDOW, "Terminal", "", self.show_terminal).clicked() {
                            self.toggle_terminal();
                        }
                        let panel = toggle_button(ui, icon::SQUARE_HALF, "Side panel", "", self.show_changes);
                        self.hot.insert("panel-toggle", panel.rect);
                        if panel.clicked() {
                            self.set_panel(!self.panel_showing());
                        }
                    });
                });
        });
    }

    pub(super) fn rule_offer_card(&mut self, ui: &mut Ui, thread: Option<&Thread>) {
        let Some(t) = thread else { return };
        if t.is_worker() || t.walled || t.fixing() || t.project.is_empty() {
            return;
        }
        let thread_id = t.id.clone();
        let Some(mut offer) = self.rule_offers.remove(&thread_id) else { return };
        let mut try_save: Option<bool> = None;
        let mut undo = false;
        let mut dismiss = false;
        let mut reopen = false;
        let label = |ui: &mut Ui, text: &str| {
            ui.allocate_ui_with_layout(egui::vec2(52.0, 32.0), Layout::left_to_right(Align::Center), |ui| {
                ui.set_min_width(52.0);
                ui.label(RichText::new(text).font(medium(12.0)).color(p().faint));
            });
        };
        let ghost = |ui: &mut Ui, label: &str| {
            ui.add(egui::Button::new(RichText::new(label).font(medium(12.5)).color(p().muted)).frame(false)).clicked()
        };
        let pair = |ui: &mut Ui, left_label: &str, right_label: &str, right_enabled: bool| -> (bool, bool) {
            let gap = 8.0;
            let col = ((ui.available_width() - gap) / 2.0).max(80.0);
            let mut left = false;
            let mut right = false;
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = gap;
                left = ui.add(secondary_button(left_label).min_size(egui::vec2(col, 34.0))).clicked();
                right = ui.add_enabled(right_enabled, primary_button(right_label).min_size(egui::vec2(col, 34.0))).clicked();
            });
            (left, right)
        };
        let field = |ui: &mut Ui, text: &mut String, font: egui::FontId, bad: bool| {
            ui.scope(|ui| {
                let stroke = if bad { Stroke::new(1.0, p().bad) } else { Stroke::new(1.0, p().line) };
                ui.visuals_mut().widgets.inactive.bg_stroke = stroke;
                ui.visuals_mut().widgets.hovered.bg_stroke = stroke;
                ui.visuals_mut().widgets.active.bg_stroke = if bad { Stroke::new(1.5, p().bad) } else { Stroke::new(1.0, p().link) };
                ui.add(
                    egui::TextEdit::singleline(text)
                        .font(font)
                        .margin(egui::Margin::symmetric(10, 7))
                        .background_color(p().page)
                        .desired_width(f32::INFINITY),
                );
            });
        };
        let valid_fields = !offer.rule.trim().is_empty() && !offer.key.trim().is_empty();
        let has_secret = crate::memory::looks_secret(&offer.rule) || crate::memory::looks_secret(&offer.key);

        match &offer.state {
            RuleState::Dismissed => {
                egui::Frame::new()
                    .fill(p().page)
                    .stroke(Stroke::new(1.0, p().line))
                    .corner_radius(10)
                    .inner_margin(egui::Margin::symmetric(12, 8))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.label(RichText::new("Nothing saved.").font(writing(12.5)).color(p().faint));
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                reopen = ghost(ui, "Show again");
                            });
                        });
                    });
            }
            RuleState::Saved { .. } => {
                egui::Frame::new()
                    .fill(p().raised)
                    .stroke(Stroke::new(1.0, p().good))
                    .corner_radius(14)
                    .inner_margin(egui::Margin::symmetric(16, 12))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(icon::CHECK_CIRCLE).font(icon_font(15.0)).color(p().good));
                            ui.label(RichText::new("Rule saved").font(medium(13.5)).color(p().text));
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                undo = ghost(ui, "Undo");
                            });
                        });
                    });
            }
            RuleState::Secret => {
                egui::Frame::new()
                    .fill(p().raised)
                    .stroke(Stroke::new(1.0, p().bad))
                    .corner_radius(14)
                    .inner_margin(egui::Margin::symmetric(16, 12))
                    .show(ui, |ui| {
                        ui.spacing_mut().item_spacing.y = 10.0;
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(icon::SHIELD_WARNING).font(icon_font(15.0)).color(p().bad));
                            ui.label(RichText::new("Looks like a secret").font(medium(13.5)).color(p().text));
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                chip(ui, "Blocked", p().bad, p().danger_wash());
                            });
                        });
                        ui.add(egui::Label::new(RichText::new("Remove the token before saving this rule.").font(writing(12.5)).color(p().muted)).wrap());
                        field(ui, &mut offer.rule, mono(12.0), has_secret);
                        let (left, right) = pair(ui, "Not now", "Save rule", valid_fields && !has_secret);
                        dismiss = left;
                        if right {
                            try_save = Some(false);
                        }
                    });
            }
            RuleState::Conflict { existing } => {
                let existing_text = existing.clone();
                egui::Frame::new()
                    .fill(p().raised)
                    .stroke(Stroke::new(1.0, p().warn))
                    .corner_radius(14)
                    .inner_margin(egui::Margin::symmetric(16, 12))
                    .show(ui, |ui| {
                        ui.spacing_mut().item_spacing.y = 10.0;
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(icon::WARNING).font(icon_font(15.0)).color(p().warn));
                            ui.label(RichText::new("Replaces an existing rule").font(medium(13.5)).color(p().text));
                        });
                        ui.add(egui::Label::new(RichText::new(format!("Saved: \u{201c}{existing_text}\u{201d}")).font(writing(12.5)).color(p().muted)).wrap());
                        let (left, right) = pair(ui, "Keep existing", "Replace", valid_fields && !has_secret);
                        dismiss = left;
                        if right {
                            try_save = Some(true);
                        }
                    });
            }
            RuleState::Offer => {
                egui::Frame::new()
                    .fill(p().raised)
                    .stroke(Stroke::new(1.0, p().line))
                    .corner_radius(14)
                    .inner_margin(egui::Margin::symmetric(16, 12))
                    .show(ui, |ui| {
                        ui.spacing_mut().item_spacing.y = 10.0;
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(icon::BOOKMARK_SIMPLE).font(icon_font(15.0)).color(p().muted));
                            ui.label(RichText::new("Remember this?").font(medium(13.5)).color(p().text));
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if ghost(ui, if offer.editing { "Done" } else { "Edit" }) {
                                    offer.editing = !offer.editing;
                                }
                            });
                        });
                        if offer.editing {
                            field(ui, &mut offer.rule, writing(13.0), false);
                            let line_r = ui.cursor();
                            ui.painter().hline(line_r.x_range(), line_r.min.y, Stroke::new(1.0, p().line));
                            ui.add_space(2.0);
                            ui.horizontal(|ui| {
                                label(ui, "Group");
                                let mut ns = match offer.namespace.as_str() {
                                    "decisions" => 1usize,
                                    "failures" => 2usize,
                                    _ => 0usize,
                                };
                                let opts = [(0usize, "patterns"), (1usize, "decisions"), (2usize, "failures")];
                                if choice(ui, &mut ns, &opts) {
                                    offer.namespace = crate::memory::RULE_NAMESPACES[ns].to_string();
                                }
                            });
                            ui.horizontal(|ui| {
                                label(ui, "Key");
                                field(ui, &mut offer.key, mono(12.0), false);
                            });
                        } else {
                            ui.add(egui::Label::new(RichText::new(&offer.rule).font(writing(13.5)).color(p().text)).wrap());
                        }
                        let (left, right) = pair(ui, "Not now", "Save rule", valid_fields);
                        dismiss = left;
                        if right {
                            try_save = Some(false);
                        }
                    });
            }
        }
        ui.add_space(10.0);

        if dismiss {
            offer.state = RuleState::Dismissed;
            offer.editing = false;
        } else if reopen {
            offer.state = if crate::memory::looks_secret(&offer.rule) || crate::memory::looks_secret(&offer.key) {
                RuleState::Secret
            } else {
                RuleState::Offer
            };
        } else if undo {
            if let RuleState::Saved { project, previous } = std::mem::replace(&mut offer.state, RuleState::Offer) {
                self.core.undo_rule(&project, &offer.namespace, &offer.key, previous);
            }
        } else if let Some(replace) = try_save {
            match self.core.save_rule(&thread_id, &offer.namespace, &offer.key, &offer.rule, replace) {
                Ok((project, previous)) => {
                    offer.rule = offer.rule.trim().to_string();
                    offer.key = offer.key.trim().to_string();
                    offer.editing = false;
                    offer.state = RuleState::Saved { project, previous };
                }
                Err(crate::memory::RuleError::Secret) => {
                    offer.editing = false;
                    offer.state = RuleState::Secret;
                }
                Err(crate::memory::RuleError::Conflict { existing }) => {
                    offer.editing = false;
                    offer.state = RuleState::Conflict { existing };
                }
                Err(crate::memory::RuleError::Invalid(msg)) => {
                    self.toast_as(Tone::Warn, msg);
                }
            }
        }
        self.rule_offers.insert(thread_id, offer);
    }

    pub(super) fn header(&mut self, ui: &mut Ui, t: Option<&Thread>) {
        let item_spacing = ui.spacing().item_spacing.y;
        ui.spacing_mut().item_spacing.y = 0.0;
        let bar = egui::Rect::from_min_size(ui.available_rect_before_wrap().min, egui::vec2(ui.available_width(), 52.0));
        let resp = ui.interact(bar, ui.id().with("top-bar"), Sense::click_and_drag());
        window_drag(ui, &resp);
        Frame::new().inner_margin(Margin::symmetric(20, 0)).show(ui, |ui| {
            ui.set_height(52.0);
            ui.horizontal_centered(|ui| {
                ui.add_space(sidebar::under_toggle(ui));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.add_space(under_toggles(ui));
                    ui.spacing_mut().item_spacing.x = 4.0;
                    let compact = ui.available_width() < 275.0;
                    if let Some(t) = t {
                        self.thread_menu(ui, t, compact);
                    }
                    if let Some(captain) = t.filter(|t| State::is_captain_lead(t)) {
                        let edit = toggle_button(ui, icon::PENCIL_SIMPLE, "Edit captain", "", false);
                        self.hot.insert("edit-captain", edit.rect);
                        if edit.clicked() {
                            self.edit_captain(captain);
                        }
                    }
                    if !compact || t.is_none() {
                        if t.is_none() {
                            self.overview_button(ui);
                        }
                        let changed = self.repos_changed().filter(|_| self.picks_repo()).filter(|(added, removed)| added + removed > 0).or_else(|| match &self.changes {
                            Some(Ok(c)) if c.totals().0 > 0 => Some((c.totals().1, c.totals().2)),
                            _ => None,
                        });
                        let counts = match changed {
                            Some((added, removed)) if ui.available_width() > 400.0 => line_counts(added, removed).into(),
                            _ => egui::WidgetText::default(),
                        };
                        if toggle_button(ui, icon::GIT_DIFF, "Changes", counts, self.show_changes && self.editor.tab == super::changes::RightTab::Changes).clicked() {
                            self.toggle_changes();
                        }
                        if let Some(pr) = self.branch_pr().filter(|_| ui.available_width() > 300.0 && !self.picks_repo()) {
                            let label = format!("#{}", pr.number);
                            let (glyph, color) = match pr.state.as_str() {
                                "MERGED" => (icon::GIT_MERGE, p().merged),
                                "CLOSED" => (icon::GIT_PULL_REQUEST, p().bad),
                                _ if pr.draft => (icon::GIT_PULL_REQUEST, p().faint),
                                _ => (icon::GIT_PULL_REQUEST, p().link),
                            };
                            let btn = egui::Button::new((ico(glyph).size(13.0).color(color), RichText::new(&label).font(medium(12.0)).color(color)))
                                .fill(color.gamma_multiply(0.12))
                                .corner_radius(7)
                                .min_size(egui::vec2(0.0, 26.0));
                            if ui.add(btn).on_hover_text(crate::github::one_line(&pr.title, 120)).clicked() {
                                self.open_pull(pr.url);
                            }
                        }
                    }
                    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = 8.0;
                        if ui.available_width() > 74.0 {
                            if let Some(c) = t.and_then(State::persona) {
                                sprites::sprite(ui, &c.sprite, 22.0, if t.is_some_and(Thread::busy) { sprites::Pose::Working } else { sprites::Pose::Still });
                            } else if let Some(t) = t.filter(|t| !t.name.is_empty()) {
                                agent_mark(ui, &face(t), t.provider, None);
                            }
                        }
                        let title = t.map_or("New thread", |t| t.title.as_str());
                        let wide = ui.available_width() > 158.0;
                        let state_info = t.map(|t| {
                            let state = match t.status {
                                _ if t.settled && !t.archived => "Settled",
                                _ if t.snooze.is_some() => "Snoozed",
                                Status::WaitingApproval => "Needs you",
                                Status::Running => "Working",
                                Status::Stopping => "Stopping",
                                Status::Failed => "Failed",
                                Status::Cancelled => "Stopped",
                                Status::Idle if t.last_turn_stopped => "Stopped",
                                Status::Idle if t.scout => "Read only",
                                Status::Idle => "Idle",
                            };
                            let color = status_color(t);
                            (state, color)
                        });
                        let reserve = match state_info {
                            None => 0.0,
                            Some((state, color)) if wide => ui.painter().layout_no_wrap(state.to_owned(), medium(12.0), color).size().x + 16.0 + 8.0,
                            Some(_) => 24.0,
                        };
                        ui.scope(|ui| {
                            ui.set_max_width((ui.available_width() - reserve).max(0.0));
                            ui.add(egui::Label::new(RichText::new(title).font(medium(15.0)).color(p().text)).truncate()).on_hover_text(title);
                        });
                        if let Some((state, color)) = state_info {
                            if wide {
                                let text = ui.painter().layout_no_wrap(state.to_owned(), medium(12.0), color);
                                let (pill, response) = ui.allocate_exact_size(text.size() + egui::vec2(16.0, 6.0), Sense::hover());
                                ui.painter().rect_filled(pill, 7, color.gamma_multiply(0.12));
                                ui.painter().galley(pill.center() - text.size() / 2.0, text, color);
                                response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Label, true, state));
                            } else {
                                dot(ui, color).on_hover_text(state);
                            }
                        }
                    });
                });
            });
        });
        let r = ui.cursor();
        ui.painter().hline(r.x_range(), r.min.y, Stroke::new(1.0, p().line));
        ui.add_space(8.0);
        ui.spacing_mut().item_spacing.y = item_spacing;
    }

    pub(super) fn cancel_lineage_popover(&self, ctx: &egui::Context) -> bool {
        let Some(open_id) = ctx.data(|d| d.get_temp::<egui::Id>(egui::Id::new("lineage-open-id"))) else { return false };
        if !ctx.data(|d| d.get_temp::<bool>(open_id)).unwrap_or(false) {
            return false;
        }
        if ctx.input(|i| i.events.iter().any(first_escape)) {
            ctx.data_mut(|d| d.insert_temp(open_id, false));
            return ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::Escape));
        }
        false
    }

    pub(super) fn lineage_agents(&self, t: &Thread) -> Option<Vec<Thread>> {
        let st = self.core.lock();
        let mut root = t.id.clone();
        while let Some(parent) = st.thread(&root).and_then(|t| t.parent.clone()) {
            root = parent;
        }
        let mut ids = st.descendants(&root);
        if ids.is_empty() {
            return None;
        }
        ids.insert(0, root);
        Some(ids.iter().filter_map(|id| st.thread(id)).map(Thread::list_entry).collect())
    }

    fn overview_on(&self) -> bool {
        if self.side.fits {
            self.core.lock().settings.details_card && !self.show_changes
        } else {
            self.show_changes && self.editor.tab == super::changes::RightTab::Overview
        }
    }

    fn toggle_details_card(&mut self) {
        let on = self.overview_on();
        if !self.side.fits {
            self.show_changes = !on;
            self.editor.tab = super::changes::RightTab::Overview;
            return;
        }
        self.show_changes = false;
        let settings = self.core.lock().settings.clone();
        self.core.save_settings(crate::state::Settings { details_card: !on, ..settings });
    }

    fn overview_button(&mut self, ui: &mut Ui) {
        if toggle_button(ui, icon::INFO, "Overview", "", self.overview_on()).clicked() {
            self.toggle_details_card();
        }
    }

    fn lineage_row(&mut self, ui: &mut Ui, t: &Thread, anchor: egui::Rect) -> bool {
        let Some(agents) = self.lineage_agents(t) else { return false };
        let id = egui::Id::new(("lineage", &agents[0].id));
        let needs_you = agents.iter().skip(1).any(|a| a.status == Status::WaitingApproval);
        let count = agents.len() - 1;
        let clicked = row(ui, &format!("Agents {count}"), false, 0.0, |ui| {
            let (mark, _) = ui.allocate_exact_size(egui::Vec2::splat(14.0), Sense::hover());
            sprites::paint(ui, mark.expand(2.0), "chick", sprites::Pose::Still);
            ui.label(RichText::new("Agents").color(p().text));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.label(tag(&count.to_string()));
                if needs_you {
                    ui.label(RichText::new("Needs you").size(12.0).color(p().warn));
                }
            });
        })
        .clicked();
        if clicked {
            ui.data_mut(|d| {
                d.insert_temp(egui::Id::new("lineage-anchor"), anchor);
                d.insert_temp(id, true);
                d.insert_temp(id.with("opened"), Instant::now());
                d.insert_temp(egui::Id::new("lineage-open-id"), id);
            });
        }
        clicked
    }

    fn lineage_popover(&mut self, ui: &mut Ui, t: &Thread) {
        let Some(agents) = self.lineage_agents(t) else { return };
        let id = egui::Id::new(("lineage", &agents[0].id));
        let mut expanded = ui.data(|d| d.get_temp::<bool>(id)).unwrap_or(false);
        if !expanded {
            return;
        }
        let Some(anchor) = ui.data(|d| d.get_temp::<egui::Rect>(egui::Id::new("lineage-anchor"))) else { return };
        let (finished, active): (Vec<_>, Vec<_>) = agents.iter().skip(1).partition(|a| !a.busy() && a.status != Status::Failed);
        let mut history = !finished.is_empty() && ui.data(|d| d.get_temp::<bool>(id.with("history"))).unwrap_or(false);
        let viewport = ui.ctx().content_rect();
        let list_height = (viewport.height() - anchor.bottom() - 160.0).clamp(64.0, 260.0);
        let percent = t.context_percent() as f64;
        let mut open = None;
        let pos = egui::pos2(anchor.right().min(viewport.right() - 12.0), anchor.bottom() + 6.0);
        let opened = ui.data(|d| d.get_temp::<Instant>(id.with("opened"))).unwrap_or_else(Instant::now);
        let progress = reveal(ui.ctx(), opened, BASE);
        let pos = pos - egui::vec2(0.0, (1.0 - progress) * 6.0);
        let resp = egui::Area::new(id.with(("popover", history)))
            .order(egui::Order::Foreground)
            .pivot(egui::Align2::RIGHT_TOP)
            .fixed_pos(pos)
            .constrain_to(viewport.shrink(8.0))
            .fade_in(false)
            .show(ui.ctx(), |ui| {
                ui.set_opacity(progress);
                card(p().raised).stroke(Stroke::new(1.0, p().line)).corner_radius(12).inner_margin(Margin::same(10)).shadow(lift()).show(ui, |ui| {
                    ui.set_width(248.0);
                    ui.spacing_mut().item_spacing.y = 4.0;
                    ui.horizontal(|ui| {
                        if history {
                            let back = ui.add(egui::Button::new(ico(icon::ARROW_LEFT).color(p().muted)).frame(false)).on_hover_text("Back");
                            back.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, "Back to lineage"));
                            if back.clicked() {
                                history = false;
                            }
                            ui.label(tag("Previous agents"));
                        } else {
                            ui.label(tag("Lineage"));
                        }
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if close_button(ui, "Close agents", false, 24.0).clicked() {
                                expanded = false;
                            }
                        });
                    });
                    let mut agent_row = |ui: &mut Ui, agent: &Thread| {
                        let resp = row(ui, &agent.title, agent.id == t.id, 0.0, |ui| {
                            agent_mark(ui, &face(agent), agent.provider, Some(status_color(agent)));
                            if agent.status == Status::WaitingApproval {
                                ui.label(RichText::new("Needs you").size(12.0).color(p().warn));
                            }
                            ui.add(egui::Label::new(RichText::new(&agent.title).color(p().text)).truncate());
                        });
                        if resp.clicked() {
                            open = Some((agent.project.clone(), agent.id.clone()));
                            expanded = false;
                        }
                    };
                    if !history {
                        agent_row(ui, &agents[0]);
                    }
                    let rows = if history { &finished } else { &active };
                    if !rows.is_empty() {
                        egui::ScrollArea::vertical().max_height(list_height).min_scrolled_height(0.0).auto_shrink([false, true]).show(ui, |ui| {
                            for agent in rows {
                                agent_row(ui, agent);
                            }
                        });
                    }
                    if !history && !finished.is_empty() {
                        let resp = row(ui, "Previous agents", false, 0.0, |ui| {
                            ui.label(ico(icon::ROBOT).color(p().muted));
                            ui.label(RichText::new("Previous agents").color(p().text));
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                ui.label(ico(icon::CARET_RIGHT).color(p().muted));
                                ui.label(tag(&finished.len().to_string()));
                            });
                        });
                        if resp.clicked() {
                            history = true;
                        }
                    }
                    ui.separator();
                    if t.effective_context_window() > 0 {
                        let (bar, _) = usage_row(ui, "Context", &format!("{percent:.0}%"));
                        usage_bar(ui, bar.with_max_x(bar.right() + 48.0), percent);
                    }
                    if row(ui, "Open Overview panel", false, 0.0, |ui| {
                        ui.label(ico(icon::INFO).color(p().muted));
                        ui.label(RichText::new("Open Overview panel").color(p().text));
                    })
                    .clicked()
                    {
                        self.show_changes = true;
                        self.editor.tab = super::changes::RightTab::Overview;
                        expanded = false;
                    }
                });
            });
        // Close when clicking outside the popover, or on Escape.
        let esc = ui.input(|i| i.key_pressed(Key::Escape));
        let outside = ui.input(|i| i.pointer.any_pressed())
            && ui.input(|i| i.pointer.interact_pos()).is_some_and(|p| !resp.response.rect.contains(p));
        if esc || outside {
            expanded = false;
        }
        ui.data_mut(|d| {
            d.insert_temp(id, expanded);
            d.insert_temp(id.with("history"), history);
        });
        if let Some((project, id)) = open {
            self.open_thread(project, id);
        }
    }

    fn thread_menu(&mut self, ui: &mut Ui, t: &Thread, compact_header: bool) {
        let response = toggle_button(ui, icon::DOTS_THREE, "Thread details and usage", "", false);
        let percent = t.context_percent() as f64;
        egui::Popup::from_toggle_button_response(&response)
            .id(response.id.with(&t.id))
            .frame(egui::Frame::popup(ui.style()).inner_margin(16))
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
            .show(|ui| {
                let (usage, limits) = {
                    let st = self.core.lock();
                    (st.usage_with_workers(&t.id), plan_limits(&st, t.provider))
                };
                ui.set_width(300.0_f32.min(ui.ctx().content_rect().width() - 40.0));
                ui.spacing_mut().item_spacing.y = 9.0;
                ui.scope(|ui| {
                    ui.spacing_mut().item_spacing.y = 2.0;
                    if compact_header
                        && row(ui, "Changes", self.show_changes, 0.0, |ui| {
                            ui.label(ico(icon::GIT_DIFF).color(p().muted));
                            ui.label(RichText::new("Changes").color(p().text));
                        })
                        .clicked()
                    {
                        self.toggle_changes();
                        ui.close();
                    }
                    if t.loaded {
                        if row(ui, "Overview", self.overview_on(), 0.0, |ui| {
                            ui.label(ico(icon::INFO).color(p().muted));
                            ui.label(RichText::new("Overview").color(p().text));
                        })
                        .clicked()
                        {
                            self.toggle_details_card();
                            ui.close();
                        }
                        if self.lineage_row(ui, t, response.rect) {
                            ui.close();
                        }
                    }
                    ui.with_layout(Layout::top_down_justified(Align::Min), |ui| {
                        egui::containers::menu::menu_style(ui.style_mut());
                        menu_rows(ui);
                        if popout::can_pop(t) && menu_item(ui, icon::PICTURE_IN_PICTURE, "Pop out", "", p().text).clicked() {
                            self.pop_out(ui.ctx(), &t.id);
                            ui.close();
                        }
                        let place = self.snoozing.open_row;
                        self.snooze_menu(ui, t, place);
                    });
                });
                ui.separator();
                if let Some(branch) = self.poll_branch(ui.ctx()).map(str::to_owned)
                    && ui.add(egui::Button::new((ico(icon::GIT_BRANCH).color(p().muted), tag(&branch).atom_shrink(true))).truncate().frame(false)).on_hover_text("Open Overview").clicked()
                {
                    self.show_changes = true;
                    self.editor.tab = super::changes::RightTab::Overview;
                    ui.close();
                }
                if let Some(pr) = self.branch_pr().filter(|_| !self.picks_repo()) {
                    let label = format!("#{} {}", pr.number, crate::github::one_line(&pr.title, 80));
                    if ui.add(egui::Button::new((ico(icon::GIT_PULL_REQUEST).color(p().link), tag(&label).atom_shrink(true))).truncate().frame(false)).on_hover_text("Open pull request").clicked() {
                        self.open_pull(pr.url);
                        ui.close();
                    }
                }
                if self.details {
                    ui.label(tag("Thinking and tool output expanded"));
                }
                if t.scout {
                    ui.label(tag("Read only"));
                }
                if let Some(g) = &t.harness.goal {
                    let target = g.target.map_or("no target".to_string(), |v| format!("target {v}"));
                    ui.label(tag(&goal_chip(g, t.harness.measuring))).on_hover_text(format!("{} · {target}", g.cmd));
                }
                if let Some((done, total)) = self.core.workers_settled(&t.id).filter(|(done, total)| done < total) {
                    ui.label(tag(&format!("{done} of {total} workers done")));
                }
                for o in &self.overlaps {
                    ui.label(tag(&format!("{} and {}: {}", o.a.1, o.b.1, o.paths.join(", "))).color(p().bad));
                }
                let used = self.core.lock().settings.limits_used;
                plan_rows(ui, limits, used);
                if t.effective_context_window() > 0 {
                    ui.separator();
                    let (bar, _) = usage_row(ui, "Context", &format!("{} / {}", compact(t.context_tokens), compact(t.effective_context_window())));
                    usage_bar(ui, bar, percent);
                }
                ui.separator();
                if let Some((input, cached, output)) = self.core.last_turn_tokens(&t.id) {
                    ui.label(RichText::new("Last turn").color(p().text));
                    ui.label(tag(&format!("{} in, {} cached, {} out", compact(input), compact(cached), compact(output))));
                    ui.separator();
                }
                ui.label(RichText::new("Billed").color(p().text));
                ui.add(egui::Label::new(tag(&format!(
                    "{} input · {} cached{}\n{} output · {} turn{} including workers",
                    compact(usage.input), compact(usage.cached),
                    self.core.last_cache_pct(&t.id).map_or_else(String::new, |n| format!(" (last turn {n}%)")), compact(usage.output), usage.turns, if usage.turns == 1 { "" } else { "s" }
                ))).wrap());
            });
    }

    pub(super) fn transcript(&mut self, ui: &mut Ui, t: &Thread) {
        // Messages stay selectable for copying; everywhere else a label must not take a row's click.
        ui.style_mut().interaction.selectable_labels = true;
        read_regular(ui);
        ui.spacing_mut().item_spacing.y = TRANSCRIPT_SPACING;
        let cache_id = ui.make_persistent_id(("row-heights", &t.id, self.details, self.tools_open, self.tools_hidden, code_size(13.0).to_bits()));
        let mut rows: RowHeights = ui.data_mut(|d| d.remove_temp(cache_id)).unwrap_or_default();
        let width = ui.available_width().round() as u32;
        if rows.width != width {
            rows = RowHeights { width, known: rows.known, ..Default::default() };
        }
        let view = ui.clip_rect();
        // Only egui's own stick-to-end holds the view; any distance from it, however small, is the reader's.
        let follows = ui.data(|d| d.get_temp::<bool>(egui::Id::new((SCROLL_STUCK, &t.id)))).unwrap_or(true)
            && ui.input(|i| i.smooth_scroll_delta().y <= 0.0);
        let known = rows.known;
        let (root, provider) = self.menu_scope(Some(t));
        let ctx = ui.ctx().clone();
        let skills = std::cell::LazyCell::new(|| crate::skills::known(&root, provider, move || ctx.request_repaint()));
        // Built only when a user message is drawn, not every frame.
        let names = std::cell::LazyCell::new(|| skills.iter().map(|skill| skill.name.as_str()).collect::<std::collections::HashSet<_>>());
        let (mut index, mut skipped, mut above, mut shifted) = (0, 0.0_f32, 0.0_f32, false);
        let jump = if self.in_side_chat { None } else { ui.data(|d| d.get_temp::<(String, u8)>(egui::Id::new(FIND_JUMP))) };
        let flash = if self.in_side_chat { None } else { ui.data(|d| d.get_temp::<(String, f64)>(egui::Id::new(FIND_HIT))) };
        let now = ui.input(|i| i.time);
        let find = if self.in_side_chat { None } else { self.find.as_ref().and_then(Find::paint) };
        let mut goal = None;
        let mut landed = false;
        let step = self.prompt_step.take();
        let mut prompt: Option<&str> = None;
        let (mut asked, mut reading) = (0, 0);
        let mut msg_rects: Vec<egui::Rect> = Vec::new();
        // Hidden thinking is dropped first so it neither leaves a gap nor splits a run of tool calls.
        let docked = (!self.in_side_chat).then(|| composer::pending_approval(t).map(|i| i.id.as_str())).flatten();
        let failure = (!self.in_side_chat).then(|| composer::shown_failure(ui, t).map(|i| i.id.as_str())).flatten();
        let hide = self.tools_hidden && !self.details;
        let shown: Vec<&Item> = t.items.iter().filter(|i| {
            (self.details || i.kind != Kind::Thinking) && !(hide && i.kind == Kind::Tool && !i.failed(t.provider)) && docked != Some(i.id.as_str()) && !resume_notice(i)
                && !crate::core::checks::own_line(i)
        }).collect();
        let anchor = flash.as_ref().filter(|(_, at)| now - at < FIND_FLASH).and_then(|(id, _)| shown.iter().position(|i| &i.id == id));
        let replies = last_replies(&t.items, t.busy());
        let left_off = self.left_off(t).and_then(|after| Some((after.to_owned(), self.first_new(t, after)?.to_owned())))
            .filter(|(_, new)| failure != Some(new.as_str()));
        let starts_new = |id: &str| left_off.as_ref().is_some_and(|(_, new)| new == id);
        let opening = ui.data(|d| d.get_temp::<bool>(egui::Id::new(SETTLING))).unwrap_or(false);
        let animation = if opening { egui::style::ScrollAnimation::none() } else { ui.style().scroll_animation };
        let newest = replies.first().copied();
        let live = (t.status == Status::Running).then(|| t.items.iter().rev().find(|i| i.slow_secs().is_some()).map(|i| i.id.as_str())).flatten();
        let own_words = !t.walled && !t.fixing() && !crate::core::from_fork(&self.core.lock(), &t.id);
        let mut prompted: Option<&Item> = None;
        for run in shown.chunk_by(|left, right| !starts_new(&right.id) && (matches!((&left.kind, &right.kind), (Kind::Tool, Kind::Tool)) || part_of_check(t, left, right) || (flat(left) && flat(right)))) {
            let item = run[0];
            checks::GoalSetup::observe(&mut goal, item);
            let first = index;
            index += run.len();
            let estimate = rows.estimate(&item.id);
            let top = ui.cursor().min.y + skipped;
            if item.kind == Kind::User && item.detail != crate::core::AUTO_DETAIL {
                if top <= view.top() + view.height() / 3.0 {
                    reading = asked;
                }
                asked += 1;
                let (before, after) = match anchor {
                    Some(at) => (first < at, first > at),
                    None => (top < view.top() - 4.0, top > view.top() + PROMPT_SLACK),
                };
                match step {
                    Some(true) if before => prompt = Some(&item.id),
                    Some(false) if prompt.is_none() && after => prompt = Some(&item.id),
                    _ => {}
                }
            }
            if item.kind == Kind::User {
                prompted = Some(item);
            }
            let target = jump.as_ref().is_some_and(|(id, _)| run.iter().any(|i| &i.id == id));
            // Half a screen of measured rows on each side keeps scrolling steady; a full screen laid out 3 screens a frame.
            let margin = view.height() * 0.5;
            if top + estimate < view.top() - margin || top > view.bottom() + margin {
                if target {
                    ui.scroll_to_rect_animation(egui::Rect::from_min_size(egui::pos2(view.left(), top), egui::vec2(1.0, 1.0)), Some(Align::TOP), animation);
                }
                skipped += estimate;
                continue;
            }
            if skipped > 0.0 {
                ui.add_space(skipped);
                skipped = 0.0;
            }
            let old = first < known;
            let backdrop = ui.painter().add(egui::Shape::Noop);
            // A wide row can overflow its own layout but cannot widen the next row.
            let rect = ui.available_rect_before_wrap();
            let mut row = ui.new_child(egui::UiBuilder::new().id_salt(&item.id).max_rect(rect));
            let hidden = !follows && top + estimate <= view.top();
            if hidden {
                row.set_invisible();
            }
            let transcript = &mut *ui;
            let ui = &mut row;
            if let Some((after, _)) = left_off.as_ref().filter(|_| starts_new(&item.id)) {
                super::visit::new_line(ui, t, after);
            }
            match &item.kind {
                Kind::User if item.detail == crate::core::AUTO_DETAIL => {
                    let ink = arrive(ui, item, p().muted, old);
                    let line = item.text.strip_prefix("[leo] ").unwrap_or(&item.text).lines().next().unwrap_or_default();
                    ui.add(egui::Label::new(RichText::new(format!("Leo: {line}")).color(ink)).truncate());
                }
                Kind::User => {
                    let width = prompt_width(ui);
                    let ink = arrive(ui, item, p().text, old);
                    let galley = ui.painter().layout_job(composer::skill_layout(&item.text, &names, true, ink, width));
                    // The person's own messages on a lead keep a line below for fork and undo, drawn while hovered on an
                    // idle thread; the line is always there so rows do not jump.
                    let own = item.detail != crate::core::STEER_DETAIL && item.detail != crate::core::AUTO_DETAIL && !t.is_worker() && !t.is_side_chat();
                    let row_id = ui.make_persistent_id(("user-row", &item.id));
                    let columns = ui.max_rect().x_range();
                    let hovered = ui.data(|d| d.get_temp::<egui::Rect>(row_id)).is_some_and(|r| ui.rect_contains_pointer(egui::Rect::from_x_y_ranges(columns, r.y_range())));
                    let row = ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 4.0;
                        ui.with_layout(Layout::right_to_left(Align::Min), |ui| {
                            prompt_bubble().show(ui, |ui| {
                                let steered = item.detail == crate::core::STEER_DETAIL;
                                let label = RichText::new("sent mid-turn").font(mono(11.0)).color(p().faint);
                                let label_width = if steered { ui.painter().layout_no_wrap("sent mid-turn".into(), mono(11.0), p().faint).size().x } else { 0.0 };
                                let images_width = (item.attachments.len() as f32 * 72.0).min(width);
                                let rich = !crate::github::has_data(&item.text) && is_markdown(&item.text);
                                let text_width = galley.size().x + if rich { 32.0 } else { 0.0 };
                                ui.set_width(text_width.max(label_width).max(images_width).min(width));
                                ui.vertical(|ui| {
                                    ui.spacing_mut().item_spacing.y = 2.0;
                                    if !item.attachments.is_empty() {
                                        ui.horizontal_wrapped(|ui| {
                                            for path in &item.attachments {
                                                self.image_tile(ui, std::path::Path::new(path), false);
                                            }
                                        });
                                    }
                                    if rich {
                                        ui.style_mut().text_styles.insert(egui::TextStyle::Body, writing(14.0));
                                        markdown_typed(ui, &mut self.md, &item.id, &hard_breaks(&item.text), ink, hovered);
                                    } else if !item.text.is_empty() {
                                        ui.add(egui::Label::new(galley));
                                    }
                                    if steered {
                                        ui.add(egui::Label::new(label).truncate());
                                    }
                                });
                            });
                        });
                        let waiting = t.busy() && t.items.last().is_some_and(|last| last.id == item.id);
                        if own {
                            ui.horizontal(|ui| {
                                ui.set_min_height(USER_ACTION_HEIGHT);
                                if let Some(sent) = &item.dispatch {
                                    self.dispatch_line(ui, sent.provider, &sent.model, &sent.why, waiting);
                                }
                                ui.with_layout(Layout::right_to_left(Align::Min), |ui| {
                                    // The buttons must fit that line, or the row grows under the pointer.
                                    ui.spacing_mut().interact_size.y = USER_ACTION_HEIGHT;
                                    ui.spacing_mut().button_padding.y = 0.0;
                                    if !t.busy() {
                                        self.user_actions(ui, t, item, hovered);
                                    }
                                });
                            });
                        } else if let Some(sent) = &item.dispatch {
                            self.dispatch_line(ui, sent.provider, &sent.model, &sent.why, waiting);
                        }
                    });
                    if own {
                        ui.data_mut(|d| d.insert_temp(row_id, row.response.rect));
                    }
                    if !self.in_side_chat && !hidden {
                        msg_rects.push(row.response.rect);
                    }
                    let mut fork = false;
                    area_menu(ui, row_id.with("menu"), row.response.rect, |ui| {
                        if ui.button("Copy message").clicked() {
                            ui.ctx().copy_text(crate::github::shown(&item.text).into_owned());
                            ui.close();
                        }
                        if own && !t.project.is_empty() && ui.add_enabled(!t.worktree_pending, egui::Button::new("Fork from here")).clicked() {
                            fork = true;
                            ui.close();
                        }
                    });
                    if fork && let Some(id) = self.core.fork(&t.id, &item.id) {
                        self.thread = Some(id);
                        self.sync_draft();
                        self.recall(&item.text);
                    }
                }
                Kind::Assistant => {
                    let width = ui.available_width();
                    let ink = arrive(ui, item, p().text, old);
                    // CommonMark draws its copy button inside each code block; it shows only while the message is hovered.
                    let rect_id = ui.make_persistent_id(("message-rect", &item.id));
                    let hovered = ui.data(|d| d.get_temp::<egui::Rect>(rect_id)).is_some_and(|r| ui.rect_contains_pointer(r));
                    let last_reply = replies.contains(&item.id.as_str());
                    let (mut quote, mut fork) = (false, false);
                    let mut shell = (own_words && !prompted.is_some_and(|prompt| crate::github::has_data(&prompt.text)))
                        .then(|| ShellAsk { folder: self.terminal_path(), command: None });
                    let message = ui.scope(|ui| {
                        ui.set_max_width(width);
                        // The agents speak in the serif, as Felix does in leo notes.
                        ui.style_mut().text_styles.insert(egui::TextStyle::Body, voice(14.0));
                        let parts = super::media::parts(&item.text, !item.done);
                        let cwd = crate::state::thread_dir(&self.core.lock(), t);
                        let gallery: Vec<_> = parts.iter().filter_map(|part| match part {
                            super::media::Part::File { name, target } => Some(((*name).to_owned(), super::media::resolve(target, &cwd))),
                            _ => None,
                        }).collect();
                        for (n, part) in parts.into_iter().enumerate() {
                            match part {
                                super::media::Part::Text(text) => {
                                    let asks = Asks { shell: shell.as_mut(), ..Default::default() };
                                    ui.scope(|ui| markdown_asking(ui, &mut self.md, &format!("{}:{n}", item.id), text, ink, hovered, asks));
                                }
                                super::media::Part::File { name, target } => {
                                    self.file_card(ui, &item.id, name, &super::media::resolve(target, &cwd), t.busy(), &gallery);
                                }
                            }
                        }
                        if last_reply {
                            let copied_id = ui.make_persistent_id(("copied", &item.id));
                            let copied = ui.input(|i| i.time) - ui.data(|d| d.get_temp::<f64>(copied_id)).unwrap_or(f64::NEG_INFINITY) < 1.2;
                            ui.add_space(-8.0);
                            ui.horizontal(|ui| {
                                if !(hovered || copied || newest == Some(item.id.as_str())) {
                                    ui.set_invisible();
                                }
                                ui.spacing_mut().item_spacing.x = 2.0;
                                ui.add_space(-5.0);
                                let (glyph, color) = if copied { (icon::CHECK, p().good) } else { (icon::COPY, p().muted) };
                                if reply_action(ui, glyph, color, if copied { "Copied" } else { "Copy message" }).clicked() {
                                    ui.ctx().copy_text(item.text.clone());
                                    ui.data_mut(|d| d.insert_temp(copied_id, ui.input(|i| i.time)));
                                    ui.ctx().request_repaint_after(Duration::from_secs_f64(1.2));
                                }
                                quote = reply_action(ui, icon::QUOTES, p().muted, "Quote in composer").clicked();
                                if !t.is_worker() && !t.is_side_chat() && !t.project.is_empty() {
                                    ui.add_enabled_ui(!t.worktree_pending, |ui| fork = reply_action(ui, icon::GIT_FORK, p().muted, "Fork from here").clicked());
                                }
                            });
                        }
                    });
                    ui.data_mut(|d| d.insert_temp(rect_id, message.response.rect));
                    if let Some(command) = shell.and_then(|shell| shell.command) {
                        if self.core.runs_foreign_code(&t.id) {
                            self.toast("Commands from a fork are not put in your terminal");
                        } else {
                            self.type_in_terminal(command);
                        }
                    }
                    if !self.in_side_chat && !hidden {
                        msg_rects.push(message.response.rect);
                    }
                    area_menu(ui, rect_id.with("menu"), message.response.rect, |ui| {
                        if ui.button("Copy message").clicked() {
                            ui.ctx().copy_text(item.text.clone());
                            ui.close();
                        }
                        if ui.button("Quote in composer").clicked() {
                            quote = true;
                            ui.close();
                        }
                        if !t.is_worker() && !t.is_side_chat() && !t.project.is_empty() && ui.add_enabled(!t.worktree_pending, egui::Button::new("Fork from here")).clicked() {
                            fork = true;
                            ui.close();
                        }
                    });
                    if fork && let Some(id) = self.core.fork(&t.id, &item.id) {
                        self.thread = Some(id);
                        self.sync_draft();
                    }
                    if quote && self.in_side_chat {
                        self.quote_in_side_chat(ui.ctx(), &item.text);
                    } else if quote {
                        self.quote(ui.ctx(), &item.text);
                    }
                    if !last_reply && !item.text.lines().any(|line| line.trim_start().starts_with("```") || line.trim_start().starts_with("~~~")) {
                        let area = egui::Rect::from_min_size(message.response.rect.min, egui::vec2(width, message.response.rect.height()));
                        copy_button(ui, &item.text, area, "Copy message", ui.make_persistent_id(("copied", &item.id)));
                    }
                }
                Kind::Tool => {
                    ui.spacing_mut().item_spacing.y = 4.0;
                    if run.len() < 3 {
                        for (k, item) in run.iter().enumerate() {
                            self.tool_row(ui, t.provider, item, first + k < known, None, live);
                            self.picture_strip(ui, run, Some(&item.id));
                        }
                    } else {
                        let key = format!("tools:{}", item.id);
                        let disc_id = ui.id().with(&key);
                        let any_failed = run.iter().any(|i| i.failed(t.provider));
                        let all_done = run.iter().all(|i| i.done);
                        let default_open = self.details || self.tools_open;
                        let is_open = self.tool_open_default(&key, default_open);
                        let openness = disclosure_openness(ui.ctx(), disc_id, is_open);
                        let (mark, mark_color) = if any_failed {
                            (icon::WARNING_CIRCLE, p().bad)
                        } else if all_done {
                            (icon::CHECK, p().good)
                        } else {
                            (icon::CLOCK, p().running)
                        };
                        let summary = activity_summary(t.provider, run);
                        let head = ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 6.0;
                            let (caret_rect, _) = ui.allocate_exact_size(egui::vec2(14.0, 18.0), Sense::hover());
                            disclosure_caret(ui, caret_rect, openness, p().faint, 12.0);
                            ui.add(egui::Label::new(ico(mark).color(mark_color)).selectable(false));
                            ui.add(egui::Label::new(RichText::new(&summary).font(medium(13.0)).color(p().muted)).truncate().selectable(false));
                        }).response.rect;
                        let response = ui.interact(head, disc_id.with("head"), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
                        response.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::CollapsingHeader, true, is_open, &summary));
                        if response.has_focus() {
                            ui.painter().rect_stroke(head.expand(3.0), 6, Stroke::new(2.0, p().text), egui::StrokeKind::Inside);
                        }
                        self.hot.entry("tool-group-first").or_insert(response.rect);
                        let open = self.toggle_tool_default(&key, default_open, response.clicked());
                        disclosure_body(ui, disc_id, open, |ui| {
                            let verb_width = run.iter()
                                .map(|i| {
                                    let (verb, _) = tool_label(&i.text, None);
                                    ui.painter().layout_no_wrap(verb, medium(13.0), p().muted).size().x
                                })
                                .fold(0.0_f32, f32::max)
                                .clamp(42.0, 84.0);
                            card(p().raised).corner_radius(10).inner_margin(Margin::symmetric(10, 8)).show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                ui.spacing_mut().item_spacing.y = 5.0;
                                for (k, item) in run.iter().enumerate() {
                                    self.tool_row(ui, t.provider, item, first + k < known, Some(verb_width), live);
                                    self.picture_strip(ui, run, Some(&item.id));
                                }
                            });
                        });
                        if !open && openness <= 0.0 {
                            self.picture_strip(ui, run, None);
                            for item in run.iter().filter(|i| live.is_some() && i.slow_secs().is_some()) {
                                self.tool_row(ui, t.provider, item, true, None, live);
                            }
                        }
                    }
                }
                Kind::Thinking => {
                    let ink = arrive(ui, item, p().faint, old);
                    ui.scope(|ui| {
                        ui.spacing_mut().item_spacing.y = 2.0;
                        ui.label(tag("Thinking"));
                        ui.add(egui::Label::new(RichText::new(&item.text).font(voice(14.0)).color(ink)).wrap());
                    });
                }
                Kind::Approval { answer, .. } => {
                    self.approval(ui, t, item, *answer);
                }
                Kind::Notice if item.peer.is_some() => self.peer_row(ui, item, old),
                Kind::Notice if item.detail == crate::copilot::ROUTED => {
                    let ink = arrive(ui, item, p().muted, old);
                    ui.add(egui::Label::new(RichText::new(&item.text).color(ink)).wrap());
                }
                Kind::Notice if item.text.starts_with("Note:") => {
                    let ink = arrive(ui, item, p().muted, old);
                    ui.horizontal_top(|ui| {
                        ui.label(ico(icon::USERS).color(p().agent));
                        ui.add(egui::Label::new(RichText::new(&item.text).color(ink)).wrap());
                    });
                }
                Kind::Notice if item.text.starts_with(crate::core::UNDONE) || item.text.starts_with("Redone: files are back") => {
                    let undone = item.text.starts_with(crate::core::UNDONE);
                    let summary = if undone { "Files restored. The conversation is unchanged." } else { "Redo complete. Files are back to their pre-undo state." };
                    ui.add(egui::Label::new(RichText::new(summary).color(p().muted)).wrap());
                    ui.horizontal_wrapped(|ui| {
                        if undone && !item.detail.is_empty() && t.last_own_item().is_some_and(|l| l.id == item.id) && self.core.can_undo(&t.id) {
                            self.redo_button(ui, &t.id, &item.id);
                        }
                        if ui.small_button("Copy recovery details").on_hover_text(&item.text).clicked() {
                            ui.ctx().copy_text(item.text.clone());
                        }
                    });
                }
                Kind::Notice if item.text == crate::core::REWOUND => {
                    let ink = arrive(ui, item, p().muted, old);
                    ui.add(egui::Label::new(RichText::new(&item.text).color(ink)).wrap());
                    if item.snapshot.is_some() && !t.busy() {
                        ui.horizontal(|ui| self.user_actions(ui, t, item, true));
                    }
                }
                Kind::Notice if item.detail == crate::core::OVERLOAD_NOTE || item.detail == crate::core::BACKUP_NOTE => {
                    self.overload_notice(ui, t, item, old);
                }
                Kind::Notice if item.detail == crate::core::ASK_MOVE_NOTE => {
                    let ink = arrive(ui, item, p().muted, old);
                    ui.horizontal_top(|ui| {
                        ui.label(ico(icon::SHUFFLE).color(p().warn));
                        ui.add(egui::Label::new(RichText::new(&item.text).color(ink)).wrap());
                    });
                    let latest = t.items.iter().rev().find(|i| i.detail == item.detail).is_some_and(|i| i.id == item.id);
                    if latest && !t.busy() && let Some((provider, model)) = self.core.auto_offer(&t.id) {
                        ui.horizontal(|ui| {
                            ui.add_space(24.0);
                            let switch = ui.button(format!("Switch to {}", provider.short_label()));
                            self.hot.insert("auto-switch", switch.rect);
                            if switch.clicked() {
                                self.core.switch_provider(&t.id, provider, &model, None);
                            }
                        });
                    }
                }
                Kind::Notice if item.text.ends_with(crate::core::moves::LEFT_BEHIND) && !item.detail.is_empty() => {
                    let ink = arrive(ui, item, p().muted, old);
                    ui.add(egui::Label::new(RichText::new(&item.text).color(ink)).wrap());
                    if ui.add(secondary_button("Show in Finder")).on_hover_text(&item.detail).clicked() {
                        details::open_in(None, item.detail.clone());
                    }
                }
                Kind::Notice if model_switch_notice(&item.text) => {
                    let ink = arrive(ui, item, p().faint, old);
                    switch_divider(ui, &item.text, ink);
                }
                Kind::Notice if crate::state::compacted_notice(&item.text) => {
                    let ink = arrive(ui, item, p().muted, old);
                    compacted_row(ui, &item.text, ink);
                }
                Kind::Notice if failure == Some(item.id.as_str()) => {}
                Kind::Notice if let Some(url) = item.opened_pull() => self.opened_pull_row(ui, item, url),
                Kind::Notice if checks::goal_row(ui, &item.text, goal) => {}
                Kind::Notice => {
                    let ink = arrive(ui, item, p().muted, old);
                    ui.horizontal_top(|ui| {
                        if t.status == Status::Failed && composer::failure_notice(t).is_some_and(|last| last.id == item.id) {
                            ui.label(ico(icon::WARNING_CIRCLE).color(p().bad));
                        }
                        ui.add(egui::Label::new(RichText::new(&item.text).color(ink)).wrap());
                    });
                }
                Kind::Child { .. } | Kind::Check { .. } if flat(item) => {
                    ui.spacing_mut().item_spacing.y = 0.0;
                    checks::hairline(ui);
                    let mut rest = run;
                    while let Some(&next) = rest.first() {
                        let taken = match &next.kind {
                            Kind::Child { thread } => {
                                self.sent_line(ui, t, thread);
                                self.child_card(ui, next, thread);
                                1
                            }
                            _ => {
                                self.check_card(ui, t, next);
                                1 + usize::from(rest.get(1).is_some_and(|i| part_of_check(t, next, i)))
                            }
                        };
                        rest = &rest[taken..];
                        checks::hairline(ui);
                    }
                }
                Kind::Child { thread } => {
                    self.sent_line(ui, t, thread);
                    let project = item.detail.strip_prefix(JOB_CARD).unwrap_or_default();
                    let is_latest = t.items.iter().rev().find(|i| matches!(&i.kind, Kind::Child { thread: w } if w == thread) && i.detail.starts_with(JOB_CARD)).is_some_and(|last| last.id == item.id);
                    self.captain_job_card(ui, t, item, thread, project, is_latest);
                }
                Kind::Review { by, state } => self.review_card(ui, t, item, *by, *state),
                Kind::Check { .. } => {}
                Kind::Opinion { by, state } => self.opinion_card(ui, t, item, *by, *state),
            }
            let used = ui.min_rect();
            let ui = transcript;
            let spacing = ui.spacing().item_spacing.y;
            let height = used.bottom() + spacing - top;
            // A row nobody can see keeps its old space for one frame, so its new height and the scroll that
            // makes up for it take effect together.
            let bottom = if hidden { top + estimate - spacing } else { used.bottom() };
            ui.advance_cursor_after_rect(egui::Rect::from_x_y_ranges(rect.x_range(), used.top()..=bottom));
            let matched = (!hidden).then(|| find.as_ref().and_then(|find| find.mark(ui, backdrop, run.iter().copied()))).flatten();
            if target {
                let y = matched.map_or(top, |rect| rect.top());
                landed |= (y - view.top()).abs() <= 2.0;
                ui.scroll_to_rect_animation(egui::Rect::from_min_size(egui::pos2(view.left(), y), egui::vec2(1.0, 1.0)), Some(Align::TOP), animation);
            }
            if !hidden && find.is_none() && let Some((_, at)) = flash.as_ref().filter(|(id, _)| run.iter().any(|i| &i.id == id)) {
                let fade = ((now - at) / FIND_FLASH) as f32;
                if fade < 1.0 {
                    let rect = egui::Rect::from_min_max(egui::pos2(ui.max_rect().left(), top - 4.0), egui::pos2(ui.max_rect().right(), top + height + 4.0)).expand2(egui::vec2(10.0, 0.0));
                    ui.painter().set(backdrop, egui::Shape::rect_filled(rect, 8, p().tint.gamma_multiply(1.0 - fade)));
                    ui.ctx().request_repaint();
                }
            }
            if top < view.top() {
                above += height - estimate;
                shifted |= !hidden && (height - estimate).abs() > 0.5;
            }
            if (height - estimate).abs() > 0.5 {
                repaint_in(ui.ctx(), Duration::from_millis(1));
            }
            rows.measure(&item.id, height);
        }
        if skipped > 0.0 {
            ui.add_space(skipped);
        }
        // Rows measured above the viewport must not push what the reader is looking at; at the bottom, stick-to-bottom owns the offset.
        if above.abs() > 0.5 && !follows {
            ui.data_mut(|d| d.insert_temp(egui::Id::new((SCROLL_SHIFT, &t.id)), (above, shifted)));
        }
        if !self.in_side_chat {
            let (pressed, released, interact_pos, had_copy) = ui.input(|i| {
                let had_copy = i.events.iter().any(|e| matches!(e, egui::Event::Copy | egui::Event::Cut));
                (i.pointer.primary_pressed(), i.pointer.primary_released(), i.pointer.interact_pos(), had_copy)
            });
            if pressed {
                let own = |pos: &egui::Pos2| ui.ctx().layer_id_at(*pos).is_none_or(|layer| layer == ui.layer_id());
                self.selection_press = interact_pos.filter(|pos| own(pos) && msg_rects.iter().any(|r| r.contains(*pos)));
            }
            if released
                && let Some(press_pos) = self.selection_press.take()
                && !had_copy
                && selection::has_selection(ui.ctx())
            {
                let release_pos = interact_pos.unwrap_or(press_pos);
                let anchor = egui::Rect::from_two_pos(press_pos, release_pos).expand2(egui::vec2(0.0, 12.0));
                let scroll = ui.data(|d| d.get_temp::<egui::Vec2>(egui::Id::new(("transcript-scroll-offset", &t.id)))).unwrap_or_default();
                selection::arm(ui.ctx(), selection::Probe { thread: t.id.clone(), anchor, scroll });
            }
        }
        if let Some((id, frames)) = jump {
            // Bounded: the match may be hidden (thinking with details off) or too near the end to reach the top.
            if landed || frames >= 12 {
                ui.data_mut(|d| d.remove_temp::<(String, u8)>(egui::Id::new(FIND_JUMP)));
            } else {
                ui.data_mut(|d| d.insert_temp(egui::Id::new(FIND_JUMP), (id, frames + 1)));
                ui.ctx().request_repaint();
            }
        }
        rows.known = shown.len();
        ui.data_mut(|d| {
            d.insert_temp(cache_id, rows);
            d.insert_temp(egui::Id::new((READING, &t.id)), reading);
        });
        self.changed_card(ui, t);
        self.plan_offer_card(ui, t);
        self.working_row(ui, t);
        if let Some(id) = prompt {
            ui.data_mut(|d| {
                d.insert_temp(egui::Id::new(FIND_JUMP), (id.to_string(), 0u8));
                d.insert_temp(egui::Id::new(FIND_HIT), (id.to_string(), now));
            });
            ui.ctx().request_repaint();
        } else if step == Some(false) {
            ui.data_mut(|d| {
                d.remove_temp::<(String, u8)>(egui::Id::new(FIND_JUMP));
                d.remove_temp::<(String, f64)>(egui::Id::new(FIND_HIT));
                d.insert_temp(jump_to_latest_id(Some(&t.id)), true);
            });
            ui.ctx().request_repaint();
        }
    }

    /// Fork and undo for a person's message. Undo counts the files first and runs on a second click.
    pub(super) fn user_actions(&mut self, ui: &mut Ui, t: &Thread, item: &Item, hovered: bool) {
        let ask_id = ui.make_persistent_id(("undo-ask", &item.id));
        let now = ui.input(|i| i.time);
        let mut ask = ui.data(|d| d.get_temp::<UndoAsk>(ask_id)).filter(|(_, at)| at.is_none_or(|at| now - at < 8.0));
        let rewind_id = ui.make_persistent_id(("rewind-ask", &item.id));
        let rewinding = ui.data(|d| d.get_temp::<f64>(rewind_id)).filter(|at| now - at < 8.0);
        let mine = item.kind == Kind::User;
        if !hovered && ask.is_none() && rewinding.is_none() {
            return;
        }
        let button = |text: &str| egui::Button::new(RichText::new(text).font(mono(12.0)).color(p().muted)).frame(false);
        if item.snapshot.is_some() && self.core.can_undo(&t.id) {
            let counted = ask.as_ref().and_then(|(job, _)| job.lock().unwrap().clone());
            // Core already put the reason on the thread as a notice.
            if let Some(Err(_)) = counted {
                ui.data_mut(|d| d.remove_temp::<UndoAsk>(ask_id));
                ask = None;
            }
            if let Some((job, at)) = &mut ask
                && at.is_none()
                && counted.is_some()
            {
                *at = Some(now);
                let started = (job.clone(), *at);
                ui.data_mut(|d| d.insert_temp(ask_id, started));
            }
            let label = match (&ask, &counted) {
                (Some(_), Some(Ok(n))) => format!("Confirm undo · {n} file{}", if *n == 1 { "" } else { "s" }),
                (Some(_), _) => "Counting files…".to_string(),
                (None, _) if mine => "Undo to here".to_string(),
                (None, _) => "Restore files too".to_string(),
            };
            let undo = if matches!(counted, Some(Ok(_))) {
                ui.add(egui::Button::new(RichText::new(label).color(p().danger)))
            } else {
                ui.add(button(&label))
            };
            if undo.enabled() && ui.is_rect_visible(undo.rect) {
                self.hot.insert(if matches!(counted, Some(Ok(_))) { "confirm-undo" } else { "undo" }, undo.rect);
            }
            if undo.clicked() {
                let (core, thread, id) = (self.core.clone(), t.id.clone(), item.id.clone());
                match (&ask, &counted) {
                    (Some(_), Some(Ok(_))) => {
                        ui.data_mut(|d| d.remove_temp::<UndoAsk>(ask_id));
                        if mine {
                            self.recall(&item.text);
                        }
                        std::thread::spawn(move || core.undo(&thread, &id));
                    }
                    (Some(_), _) => {}
                    (None, _) => {
                        let job = spawn_job(ui.ctx(), move || core.undo_count(&thread, &id));
                        ui.data_mut(|d| d.insert_temp::<UndoAsk>(ask_id, (job, None)));
                    }
                }
            }
            if let Some((_, Some(at))) = &ask {
                ui.ctx().request_repaint_after(Duration::from_secs_f64((8.0 - (now - at)).max(0.0)));
            }
        }
        if !mine {
            return;
        }
        if !t.project.is_empty() && ui.add_enabled(!t.worktree_pending, button("Fork")).on_disabled_hover_text("Waiting for the worktree").clicked()
            && let Some(id) = self.core.fork(&t.id, &item.id)
        {
            self.thread = Some(id);
            self.sync_draft();
            self.recall(&item.text);
        }
        let label = if rewinding.is_some() { "Confirm rewind, drops what follows" } else { "Rewind" };
        let color = if rewinding.is_some() { p().danger } else { p().muted };
        let rewind = ui
            .add_enabled(!t.worktree_pending, egui::Button::new(RichText::new(label).font(mono(12.0)).color(color)).frame(false))
            .on_hover_text("Remove this message and everything after it from this thread. Files stay as they are.");
        if ui.is_rect_visible(rewind.rect) {
            self.hot.insert(if rewinding.is_some() { "confirm-rewind" } else { "rewind" }, rewind.rect);
        }
        if rewind.clicked() {
            match rewinding {
                None => {
                    ui.data_mut(|d| d.insert_temp(rewind_id, now));
                }
                Some(armed) if now - armed < 0.5 => {}
                Some(_) => {
                    ui.data_mut(|d| d.remove_temp::<f64>(rewind_id));
                    match self.core.rewind(&t.id, &item.id) {
                        Some((text, images)) => {
                            self.recall(&text);
                            for path in images {
                                composer::add_image(&t.id, PathBuf::from(path));
                            }
                        }
                        None => self.core.notice(&t.id, "Wait until this thread's workers finish before rewinding"),
                    }
                }
            }
        }
        if let Some(at) = rewinding {
            ui.ctx().request_repaint_after(Duration::from_secs_f64((8.0 - (now - at)).max(0.0)));
        }
    }

    /// Redo on the last undo notice; the second click within 8 seconds runs it.
    fn redo_button(&mut self, ui: &mut Ui, thread: &str, item: &str) {
        let ask = egui::Id::new(("redo-ask", item));
        let now = ui.input(|i| i.time);
        let armed = ui.data(|d| d.get_temp::<f64>(ask)).filter(|at| now - at < 8.0);
        let label = if armed.is_some() { "Confirm redo" } else { "Redo" };
        let redo = ui.button(label);
        self.hot.insert(if armed.is_some() { "confirm-redo" } else { "redo" }, redo.rect);
        if redo.clicked() {
            if armed.is_some() {
                ui.data_mut(|d| d.remove_temp::<f64>(ask));
                let (core, thread, item) = (self.core.clone(), thread.to_string(), item.to_string());
                std::thread::spawn(move || core.redo(&thread, &item));
            } else {
                ui.data_mut(|d| d.insert_temp(ask, now));
                ui.ctx().request_repaint_after(Duration::from_secs(8));
            }
        }
    }

    /// Put a message back in the composer, ahead of anything the person is already typing.
    pub(super) fn quote(&mut self, ctx: &egui::Context, text: &str) {
        if self.remote_open() {
            return;
        }
        if composer::insert_cite(&mut self.draft, &mut self.pastes, text).is_none() {
            return;
        }
        self.focus_composer = true;
        if let Some(key) = self.draft_key() {
            composer::cursor_to_end(ctx, composer::draft_id().with(key), &self.draft);
        }
    }

    fn recall(&mut self, text: &str) {
        if self.remote_open() {
            return;
        }
        let text = &composer::fold_data(text, &mut self.pastes);
        if !self.draft.starts_with(text.as_str()) {
            self.draft = if self.draft.trim().is_empty() { text.to_string() } else { format!("{text}\n\n{}", self.draft) };
        }
        (self.focus_composer, self.caret_at_end) = (true, true);
    }

    pub(super) fn toggle_expanded(&mut self, key: &str, clicked: bool) -> bool {
        if clicked && !self.expanded.remove(key) {
            self.expanded.insert(key.to_string());
        }
        self.expanded.contains(key)
    }

    #[cfg(test)]
    pub(super) fn tool_open(&self, key: &str) -> bool {
        self.tool_open_default(key, self.details || self.tools_open)
    }

    pub(super) fn tool_open_default(&self, key: &str, default: bool) -> bool {
        self.tool_toggles.get(key).copied().unwrap_or(default)
    }

    #[cfg(test)]
    pub(super) fn toggle_tool(&mut self, key: &str, clicked: bool) -> bool {
        self.toggle_tool_default(key, self.details || self.tools_open, clicked)
    }

    pub(super) fn toggle_tool_default(&mut self, key: &str, default: bool, clicked: bool) -> bool {
        let open = self.tool_open_default(key, default);
        if clicked {
            self.tool_toggles.insert(key.to_string(), !open);
            self.core.save_folds(&self.tool_toggles);
            !open
        } else {
            open
        }
    }

    pub(super) fn toggle_details(&mut self) {
        self.details = !self.details;
        if self.details {
            self.tool_toggles.retain(|_, open| *open);
            self.core.save_folds(&self.tool_toggles);
        }
    }

    fn turn_map(&self, ui: &mut Ui, t: &Thread, scroll: &egui::scroll_area::ScrollAreaOutput<()>, text_left: f32) {
        let viewport = scroll.inner_rect;
        #[derive(Clone, Default)]
        struct TurnCache {
            len: usize,
            first: Option<String>,
            last: Option<String>,
            entries: Vec<(String, usize)>,
        }
        if viewport.height() < 80.0 || scroll.content_size.y <= viewport.height() + 40.0 {
            return;
        }
        let cache_id = egui::Id::new(("turn-map", &t.id));
        let first = t.items.first().map(|i| i.id.as_str());
        let last = t.items.last().map(|i| i.id.as_str());
        let cached = ui.data(|d| d.get_temp::<Arc<TurnCache>>(cache_id));
        let map = match cached {
            Some(c) if c.len == t.items.len() && c.first.as_deref() == first && c.last.as_deref() == last => c,
            _ => {
                let entries = t.items.iter().enumerate()
                    .filter(|(_, i)| i.kind == Kind::User && i.detail != crate::core::AUTO_DETAIL)
                    .map(|(idx, i)| (i.id.clone(), idx))
                    .collect();
                let fresh = Arc::new(TurnCache {
                    len: t.items.len(),
                    first: first.map(str::to_owned),
                    last: last.map(str::to_owned),
                    entries,
                });
                ui.data_mut(|d| d.insert_temp(cache_id, fresh.clone()));
                fresh
            }
        };
        let (count, height) = (map.entries.len(), viewport.height() - 48.0);
        if count < 2 || height < 40.0 {
            return;
        }
        let gap = (height / (count - 1) as f32).min(8.0);
        let room = text_left - viewport.left();
        let inset = (room - 28.0).clamp(3.0, 8.0);
        let longest = (room - inset - 2.0).clamp(15.0, 24.0);
        let (left, top) = (viewport.left() + inset, viewport.center().y - gap * (count - 1) as f32 / 2.0);
        let hit = egui::Rect::from_min_max(egui::pos2(viewport.left(), top - 8.0), egui::pos2(left + longest, top + gap * (count - 1) as f32 + 8.0));
        let resp = ui.interact(hit, cache_id.with("rail"), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
        resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, "Jump to message"));
        let at = |idx: usize| top + gap * idx as f32;
        let hovered = resp.hover_pos().map(|pos| (((pos.y - top) / gap).round().max(0.0) as usize).min(count - 1));
        let ctx = ui.ctx().clone();
        let peak_id = cache_id.with("peak");
        let near = motion_linear(&ctx, cache_id.with("near"), hovered.is_some(), FAST);
        let peak = match hovered {
            Some(idx) => {
                if near == 0.0 {
                    ctx.data_mut(|d| d.insert_temp(peak_id, at(idx)));
                }
                motion_to(&ctx, peak_id, at(idx), 24.0)
            }
            None => ctx.data(|d| d.get_temp(peak_id)).unwrap_or(top),
        };
        let reading = if scroll.content_size.y - viewport.height() - scroll.state.offset.y <= 0.5 {
            count - 1
        } else {
            ui.data(|d| d.get_temp::<usize>(egui::Id::new((READING, &t.id)))).unwrap_or(0)
        };
        let apart = (4.0 / gap).ceil() as usize;
        let kept = [Some(reading), hovered];
        for idx in 0..count {
            let y = at(idx);
            let crowded = kept.iter().flatten().any(|&kept| kept.abs_diff(idx) < apart);
            if !kept.contains(&Some(idx)) && (idx % apart != 0 || crowded) {
                continue;
            }
            let pull = near * (1.0 - (y - peak).abs() / 24.0).max(0.0).powi(2);
            let color = if idx == reading { p().text } else { p().faint.lerp_to_gamma(p().text, pull) };
            let dash = egui::Rect::from_min_size(egui::pos2(left, y - 1.0), egui::vec2(egui::lerp(longest / 3.0..=longest, pull), 2.0));
            ui.painter().rect_filled(dash, 1, color);
        }
        let Some((id, item)) = hovered.map(|idx| &map.entries[idx]) else { return };
        if let Some(item) = t.items.get(*item) {
            let anchor = egui::Rect::from_min_size(egui::pos2(left, peak - 1.0), egui::vec2(longest, 2.0));
            let mut tip = egui::Tooltip::always_open(ctx.clone(), ui.layer_id(), resp.id, anchor).gap(8.0);
            let width = (viewport.width() * 0.6).min(420.0);
            tip.popup = tip.popup.align(egui::RectAlign::RIGHT).width(width);
            tip.show(|ui| {
                ui.set_max_width(width);
                ui.add(egui::Label::new(RichText::new(message_line(item)).color(p().text)).truncate())
            });
        }
        if resp.clicked() {
            let now = ui.input(|i| i.time);
            ui.data_mut(|d| {
                d.insert_temp(egui::Id::new(FIND_JUMP), (id.clone(), 0u8));
                d.insert_temp(egui::Id::new(FIND_HIT), (id.clone(), now));
            });
            ui.ctx().request_repaint();
        }
    }

    fn sent_line(&self, ui: &mut Ui, t: &Thread, child: &str) {
        let sent = t.auto.then(|| self.core.lock().thread(child).map(|c| (c.provider, c.model.clone(), c.status == Status::Running))).flatten();
        if let Some((provider, model, running)) = sent {
            self.dispatch_line(ui, provider, &model, "", running);
        }
    }

    fn tool_row(&mut self, ui: &mut Ui, provider: Provider, item: &Item, old: bool, table_verb: Option<f32>, newest: Option<&str>) {
        let key = format!("tool:{}", item.id);
        let failed = item.failed(provider);
        let default_open = self.details || self.tools_open;
        let open = self.tool_open_default(&key, default_open);
        let ink = arrive(ui, item, p().muted, old);
        let color = if failed {
            p().bad
        } else if !item.done {
            p().running
        } else {
            p().muted
        };
        let root = item.text.split_once(' ').is_some_and(|(_, argument)| argument.starts_with('/')).then(|| self.work_dir()).flatten();
        let (verb, argument) = tool_label(&item.text, root.as_deref());
        let is_edit = matches!(item.text.split(' ').next().unwrap_or(""), "Write" | "Edit" | "MultiEdit" | "NotebookEdit");
        let verb_text = RichText::new(&verb).font(medium(if table_verb.is_some() { 13.0 } else { 14.0 })).color(ink);
        let arg_str = if open { argument.as_str() } else { argument.lines().next().unwrap_or("") };
        let arg_color = if is_edit && table_verb.is_some() && !failed { p().link } else if ink == p().muted { p().faint } else { ink };
        let arg_text = RichText::new(arg_str).font(mono(if table_verb.is_some() { 12.5 } else { 13.5 })).color(arg_color);
        let glyph = tool_icon(&item.text);
        let time = newest.and(item.slow_secs()).map(elapsed);
        let resp = if let Some(verb_w) = table_verb {
            let result = time.map(|time| (time, Some(p().running), false)).or_else(|| tool_result(provider, item));
            let show_result = result.is_some() && ui.available_width() > verb_w + 140.0;
            let row = ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                ui.label(ico(glyph).size(14.0).color(color));
                ui.allocate_ui_with_layout(egui::vec2(verb_w, 18.0), Layout::left_to_right(Align::Center), |ui| {
                    ui.add(egui::Label::new(verb_text).truncate().selectable(false));
                });
                if show_result && let Some((label, badge_color, chip)) = &result {
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let col = badge_color.unwrap_or(p().faint);
                        if *chip {
                            Frame::new().fill(col.gamma_multiply(0.14)).corner_radius(6).inner_margin(Margin::symmetric(6, 1)).show(ui, |ui| {
                                ui.add(egui::Label::new(RichText::new(label).font(medium(11.5)).color(col)).selectable(false));
                            });
                        } else {
                            ui.add(egui::Label::new(RichText::new(label).font(medium(11.5)).color(col)).selectable(false));
                        }
                        ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                            ui.add(if open { egui::Label::new(arg_text).wrap().selectable(false) } else { egui::Label::new(arg_text).truncate().selectable(false) });
                        });
                    });
                } else {
                    ui.add(if open { egui::Label::new(arg_text).wrap().selectable(false) } else { egui::Label::new(arg_text).truncate().selectable(false) });
                }
            });
            row.response.interact(Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand)
        } else {
            let caret = if open { icon::CARET_DOWN } else { icon::CARET_RIGHT };
            let lead = |part: RichText| part.atom_align(if open { egui::Align2::LEFT_TOP } else { egui::Align2::LEFT_CENTER });
            let button = egui::Button::new((lead(ico(caret).color(p().faint)), lead(ico(glyph).color(color)), lead(verb_text), arg_text.atom_shrink(true))).frame(false);
            let button = if open { button.wrap() } else { button.truncate() };
            ui.add(match time {
                Some(time) => running_time(ui, button, time, open),
                None => button,
            })
        };
        if glyph == icon::TERMINAL && ui.clip_rect().contains(resp.rect.center()) {
            self.hot.entry(if open { "command-open" } else { "command-closed" }).or_insert(resp.rect);
        }
        self.toggle_tool_default(&key, default_open, resp.clicked());
        // With a diff the input JSON is redundant; the output follows it after a blank line.
        let output = if item.diff.is_empty() { item.detail.as_str() } else { item.detail.split_once("\n\n").map_or("", |(_, out)| out) };
        let path = tool_path(&item.text);
        if let Some(path) = path {
            resp.context_menu(|ui| {
                menu_list(ui);
                let abs = if path.starts_with('/') {
                    path
                } else if let Some(root) = self.work_dir() {
                    format!("{root}/{path}")
                } else {
                    menu_heading(ui, "Worktree unavailable");
                    return;
                };
                if menu_item(ui, icon::COPY, "Copy path", "", p().text).clicked() {
                    ui.ctx().copy_text(abs.clone());
                    ui.close();
                }
                if menu_item(ui, icon::FOLDER_OPEN, "Show in Finder", "", p().text).clicked() {
                    // A thread reaps the child; the UI never waits on it.
                    std::thread::spawn(move || {
                        let _ = std::process::Command::new("open").arg("-R").arg(abs).status();
                    });
                    ui.close();
                }
            });
        }
        if !open && newest == Some(item.id.as_str()) && item.slow_secs().is_some() {
            live_output(ui, item);
        }
        let silent = matches!(provider, Provider::Claude | Provider::Agy) && !item.done && item.is_command() && item.running.is_some_and(|running| !running.output);
        if open && silent {
            Frame::new().fill(p().code_bg).corner_radius(10).inner_margin(Margin::symmetric(12, 8)).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.add(egui::Label::new(RichText::new(format!("{} sends output when the command finishes", provider.spoken())).color(p().muted)).wrap());
            });
        } else if open && item.diff.is_empty() && output.is_empty() {
            if ui.button("Copy tool call").clicked() {
                ui.ctx().copy_text(item.text.clone());
            }
        } else if open {
            Frame::new().fill(p().code_bg).corner_radius(10).inner_margin(Margin::symmetric(12, 8)).show(ui, |ui| {
                ui.set_width(ui.available_width());
                const DIFF_ROWS: usize = 120;
                let diff_key = format!("tool-diff:{}", item.id);
                let full_diff = self.expanded.contains(&diff_key);
                ui.scope(|ui| {
                    ui.spacing_mut().item_spacing.y = 0.0;
                    for line in item.diff.lines().take(if full_diff { usize::MAX } else { DIFF_ROWS }) {
                        let (fg, bg) = super::changes::diff_colors(line);
                        Frame::new().fill(bg).show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.add(egui::Label::new(RichText::new(line).font(code_mono(13.0)).color(fg)).wrap());
                        });
                    }
                });
                if let Some(more) = item.diff.lines().count().checked_sub(DIFF_ROWS).filter(|m| *m > 0) {
                    let label = if full_diff { "Show less".into() } else { format!("Show {more} more lines") };
                    self.toggle_expanded(&diff_key, ui.button(label).clicked());
                }
                if output.is_empty() {
                    return;
                }
                let key = format!("tool-output:{}", item.id);
                let show_all = self.expanded.contains(&key);
                let mut job = egui::text::LayoutJob::simple(output.to_string(), code_mono(13.0), p().muted, ui.available_width());
                if !show_all {
                    job.wrap.max_rows = 12;
                }
                let galley = ui.painter().layout_job(job);
                let elided = galley.elided;
                ui.add(egui::Label::new(galley));
                if (show_all || elided) && ui.button(if show_all { "Show less" } else { "Show all" }).clicked() {
                    self.toggle_expanded(&key, true);
                    ui.ctx().request_repaint();
                }
            });
        }
    }

    fn dispatch_line(&self, ui: &mut Ui, provider: Provider, model: &str, why: &str, live: bool) {
        let name = if model == "default" { provider.short_label().to_string() } else { model_label(&self.core.lock(), model) };
        let fade = if live { breathe(ui.ctx()) } else { 1.0 };
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            ui.multiply_opacity(fade);
            ui.add(crate::theme::provider_logo(provider, 14.0));
            ui.add(egui::Label::new(RichText::new(format!("Dispatching to {name}")).font(medium(12.5)).color(p().muted)).selectable(false));
            if !why.is_empty() {
                ui.add(egui::Label::new(RichText::new(format!("·  {why}")).size(12.5).color(p().faint)));
            }
        });
    }

    fn overload_notice(&mut self, ui: &mut Ui, t: &Thread, item: &Item, old: bool) {
        if item.detail == crate::core::BACKUP_NOTE {
            let ink = arrive(ui, item, p().faint, old);
            switch_divider(ui, &item.text, ink);
        } else {
            let ink = arrive(ui, item, p().muted, old);
            ui.horizontal_top(|ui| {
                ui.label(ico(icon::CLOCK).color(p().warn));
                ui.add(egui::Label::new(RichText::new(&item.text).color(ink)).wrap());
            });
        }
        let last = t.items.iter().rev().find(|i| i.detail == item.detail).is_some_and(|i| i.id == item.id);
        if last && t.overload.waiting == Some(OverloadWait::Both) {
            ui.horizontal(|ui| {
                ui.add_space(24.0);
                let now = ui.button("Try now");
                self.hot.insert("overload-now", now.rect);
                if now.clicked() {
                    self.core.retry_now(&t.id);
                }
                let change = ui.button("Change setting");
                self.hot.insert("overload-change", change.rect);
                if change.clicked() {
                    if !self.show_settings {
                        self.toggle_settings();
                    }
                    self.settings_tab = 1;
                }
            });
        }
    }

    fn review_card(&mut self, ui: &mut Ui, t: &Thread, item: &Item, by: Provider, state: Reviewed) {
        let running = state == Reviewed::Running && self.core.reviewing(&item.id);
        let data = item.review();
        let counts = data.counts();
        let (file_count, added, removed) = data.totals();
        let edge = if state == Reviewed::Failed {
            Stroke::new(1.0, p().bad.gamma_multiply(0.32))
        } else {
            Stroke::new(1.0, p().line.gamma_multiply(0.6))
        };
        let drawn = card(p().raised)
            .shadow(lift())
            .stroke(edge)
            .inner_margin(Margin::symmetric(18, 15))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.spacing_mut().item_spacing.y = 10.0;
                ui.horizontal(|ui| {
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = 6.0;
                        match state {
                            Reviewed::Running if running => {
                                let a = breathe(ui.ctx());
                                let galley = ui.painter().layout_no_wrap("running".to_owned(), medium(11.5), p().running);
                                let (rect, response) = ui.allocate_exact_size(galley.size() + egui::vec2(26.0, 6.0), Sense::hover());
                                ui.painter().rect_filled(rect, 6, p().running.gamma_multiply(0.14));
                                ui.painter().circle_filled(egui::pos2(rect.left() + 10.0, rect.center().y), 3.2, p().running.gamma_multiply(a));
                                ui.painter().galley(egui::pos2(rect.left() + 19.0, rect.center().y - galley.size().y / 2.0), galley, p().running);
                                response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Label, true, "running"));
                            }
                            Reviewed::Running => chip(ui, "stopped", p().muted, p().tint),
                            Reviewed::Failed => chip(ui, "failed", p().bad, p().bad.gamma_multiply(0.12)),
                            Reviewed::Found(0) => chip(ui, "no issues", p().good, p().good.gamma_multiply(0.12)),
                            Reviewed::Found(_) if data.comments.is_empty() => {
                                chip(ui, "no issues", p().good, p().good.gamma_multiply(0.12));
                            }
                            Reviewed::Found(_) => {
                                for (severity, n) in crate::core::Severity::ALL.into_iter().zip(counts).rev().filter(|&(_, n)| n > 0) {
                                    review::severity_count_chip(ui, severity, n);
                                }
                            }
                        }
                        ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                            ui.spacing_mut().item_spacing.x = 8.0;
                            ui.add(provider_logo(by, 14.0));
                            ui.add(egui::Label::new(RichText::new(&item.text).font(medium(14.0)).color(p().text)).truncate());
                        });
                    });
                });
                let summary_line = match state {
                    Reviewed::Running if running && file_count > 0 => {
                        format!("{} is reading {file_count} file{}", by.short_label(), if file_count == 1 { "" } else { "s" })
                    }
                    Reviewed::Running if running => format!("{} is reading the changes…", by.short_label()),
                    Reviewed::Running => "Review stopped before finishing.".into(),
                    Reviewed::Failed => item.detail.lines().next().unwrap_or_default().trim().to_string(),
                    Reviewed::Found(0) => {
                        if !data.summary.is_empty() {
                            data.summary.clone()
                        } else {
                            "No issues found in the reviewed changes.".into()
                        }
                    }
                    Reviewed::Found(_) => {
                        if !data.summary.is_empty() {
                            data.summary.clone()
                        } else if data.comments.is_empty() {
                            "All flagged findings were dismissed.".into()
                        } else if let Some(first) = data.comments.first() {
                            if !first.title.is_empty() { first.title.clone() } else { first.note.clone() }
                        } else {
                            String::new()
                        }
                    }
                };
                if !summary_line.is_empty() {
                    ui.add(egui::Label::new(pr_helper::answer::styled(&summary_line, 12.5, p().muted, false)).wrap());
                }
                ui.horizontal(|ui| {
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = 4.0;
                        ui.label(ico(icon::ARROW_RIGHT).size(12.0).color(p().link));
                        ui.label(RichText::new("Open review").font(medium(12.0)).color(p().link));
                        ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                            let footer = if file_count > 0 {
                                format!(
                                    "{} · read only · {file_count} file{} · +{added} −{removed}",
                                    by.short_label(),
                                    if file_count == 1 { "" } else { "s" }
                                )
                            } else {
                                let count = data.comments.len();
                                let tail = match state {
                                    Reviewed::Found(_) if count == 0 => " · no comments".into(),
                                    Reviewed::Found(_) if count == 1 => " · 1 comment".into(),
                                    Reviewed::Found(_) => format!(" · {count} comments"),
                                    _ => String::new(),
                                };
                                format!("{} · read only{tail}", by.short_label())
                            };
                            ui.add(egui::Label::new(RichText::new(footer).size(12.0).color(p().muted)).truncate());
                        });
                    });
                });
            });
        let hit = ui.interact(drawn.response.rect, ui.id().with(("review-card", &item.id)), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
        hit.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, "Open review"));
        if hit.hovered() || hit.has_focus() {
            ui.painter().rect_stroke(drawn.response.rect, 14, Stroke::new(1.0, p().line), egui::StrokeKind::Inside);
        }
        if hit.clicked() {
            self.open_review(t.id.clone(), item.id.clone());
        }
    }

    fn working_row(&self, ui: &mut Ui, t: &Thread) {
        if !self.in_side_chat && composer::pending_approval(t).is_some() && composer::pending_question(t).is_none() {
            return;
        }
        let shells = match t.provider {
            Provider::Claude => self.core.claude.lock().unwrap().get(&t.id).map_or_else(Vec::new, |proc| proc.background_list()),
            Provider::Codex => crate::codex::shells(&self.core, &t.id),
            Provider::Agy => crate::agy::background(&self.core, &t.id),
            Provider::Copilot => vec![],
        };
        let tasks = shells.len();
        if !t.busy() && tasks == 0 {
            return;
        }
        let background = || format!("{tasks} background task{}", if tasks == 1 { "" } else { "s" });
        let tool = t.items.iter().rev().take_while(|i| i.kind != Kind::User).find(|i| i.kind == Kind::Tool && !i.done);
        let waiting = t.status == Status::WaitingApproval;
        let tool_id = if waiting { Some("waiting") } else { tool.map(|i| i.id.as_str()) };
        let timer = ui.make_persistent_id(("working-timer", &t.id));
        let start = ui.data_mut(|d| {
            if let Some((turn, id, start)) = d.get_temp::<(u64, Option<String>, Instant)>(timer)
                && turn == t.turn
                && id.as_deref() == tool_id
            {
                return start;
            }
            let start = t.touched.unwrap_or_else(Instant::now);
            d.insert_temp(timer, (t.turn, tool_id.map(str::to_owned), start));
            start
        });
        let step = if !t.busy() {
            "Waiting".into()
        } else if let Some(tool) = tool.filter(|_| !waiting) {
            working_step(tool.text.lines().next().unwrap_or(""))
        } else {
            match t.status {
                Status::WaitingApproval if t.items.iter().any(|i| i.text == QUESTION && matches!(i.kind, Kind::Approval { answer: None, .. })) => "Waiting for your answer",
                Status::WaitingApproval => "Waiting for your approval",
                Status::Stopping => "Stopping",
                _ if t.overload.waiting.is_some() => "Waiting",
                _ => "Working",
            }
            .into()
        };
        let step: String = if t.overload.waiting.is_some() && step == "Waiting" {
            match t.model.as_str() {
                "default" => format!("Waiting for {}", t.provider.short_label()),
                model => format!("Waiting for {}", crate::state::model_label(&self.core.lock(), model)),
            }
        } else {
            step
        };
        let row = ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            if waiting {
                dot(ui, p().warn);
            } else {
                blot(ui, 12.0, p().running);
            }
            let secs = start.elapsed().as_secs();
            let mut parts = vec![step.clone(), elapsed(secs)];
            // What else the turn is waiting on, so a long quiet step never reads as a hang.
            let workers = {
                let st = self.core.lock();
                st.descendants(&t.id).iter().filter(|id| st.thread(id).is_some_and(|w| w.busy())).count()
            };
            if workers > 0 {
                parts.push(format!("waiting on {workers} worker{}", if workers == 1 { "" } else { "s" }));
            }
            if !t.queue.is_empty() {
                parts.push(format!("{} queued", t.queue.len()));
            }
            let label = parts.join(" · ");
            ui.add(egui::Label::new(RichText::new(label).color(p().faint)).wrap());
            if tasks > 0 || t.provider == Provider::Codex {
                ui.label(RichText::new("·").color(p().faint));
                let label = if tasks > 0 { background() } else { "Background tasks".into() };
                self.shells_popover(ui, t, &label, &shells);
            }
        });
        if ui.is_rect_visible(row.response.rect) {
            ui.ctx().request_repaint_after(Duration::from_secs(1));
        }
    }

    /// An agent's question in the transcript; it is answered in the composer.
    fn question_card(&mut self, ui: &mut Ui, item: &Item, answer: Option<bool>) {
        if answer.is_none() {
            return;
        }
        card(p().tint).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 10.0;
            ui.horizontal(|ui| {
                ui.label(ico(icon::QUESTION).color(p().muted));
                ui.label(RichText::new("Question from the agent").color(p().text));
            });
            let text = if answer == Some(true) { item.detail.as_str() } else { "Not answered" };
            ui.add(egui::Label::new(RichText::new(text).color(p().muted)).wrap());
        });
    }

    /// List background tasks and stop them through their provider.
    fn shells_popover(&self, ui: &mut Ui, t: &Thread, label: &str, shells: &[crate::claude::BgTask]) {
        let opener = ui.add(egui::Label::new(RichText::new(label).color(p().faint)).selectable(false).sense(Sense::click()));
        let opener = opener.on_hover_cursor(egui::CursorIcon::PointingHand);
        let codex = t.provider == Provider::Codex;
        if codex && opener.clicked() {
            let (core, thread) = (self.core.clone(), t.id.clone());
            std::thread::spawn(move || crate::codex::refresh_shells(&core, &thread));
        }
        egui::Popup::from_toggle_button_response(&opener)
            .id(opener.id.with(&t.id))
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
            .show(|ui| {
                ui.set_width(320.0);
                ui.label(RichText::new("Background tasks").color(p().text));
                if shells.is_empty() {
                    ui.label(tag("No background tasks reported"));
                }
                egui::ScrollArea::vertical().max_height(280.0).show(ui, |ui| {
                    for task in shells {
                        ui.horizontal(|ui| {
                            if task.can_stop && icon_button(ui, icon::STOP, "Stop", false, true).on_hover_text("Stop this task").clicked() {
                                let (core, thread, process, provider) = (self.core.clone(), t.id.clone(), task.id.clone(), t.provider);
                                std::thread::spawn(move || match provider {
                                    Provider::Claude => crate::claude::stop_task(&core, &thread, &process),
                                    Provider::Codex => crate::codex::stop_shell(&core, &thread, &process),
                                    Provider::Agy | Provider::Copilot => {}
                                });
                            }
                            ui.vertical(|ui| {
                                ui.add(egui::Label::new(RichText::new(&task.label).font(mono(13.0)).color(p().muted)).truncate());
                                ui.label(tag(&task.id));
                            });
                        });
                        if let Some(output) = task.item_id.as_ref().and_then(|id| t.items.iter().find(|item| &item.id == id))
                            .map(|item| item.detail.as_str()).filter(|output| !output.is_empty())
                        {
                            let tail = output.ceil_char_boundary(output.len().saturating_sub(2048));
                            ui.add(egui::Label::new(RichText::new(&output[tail..]).font(code_mono(13.0)).color(p().muted)).wrap());
                        }
                    }
                });
            });
    }

    pub(super) fn approval(&mut self, ui: &mut Ui, t: &Thread, item: &Item, answer: Option<bool>) -> bool {
        if item.text == QUESTION {
            self.question_card(ui, item, answer);
            return false;
        }
        let keys = answer.is_none()
            && !self.in_side_chat
            && self.in_beside == self.beside_active()
            && !self.links.contains_key(&t.id)
            && self.draft.is_empty()
            && !composer::has_images(self.draft_key())
            && !composer::menu_open(ui.ctx())
            && !egui::Popup::is_any_open(ui.ctx());
        let room = ui.available_height() * 0.28;
        let (whole, allow) = approval_card(ui, &self.core, t, item, answer, keys, room);
        if let Some(allow) = allow {
            self.hot.entry("allow").or_insert(allow);
        }
        whole
    }

    pub(super) fn pending_approval(&mut self, ctx: &egui::Context, thread: &str) -> Option<(String, String, String, Option<Arc<crate::asked::Edit>>)> {
        self.load_transcript(ctx, thread);
        self.core.lock().thread(thread).and_then(|w| {
            w.items.iter().rev().find(|i| matches!(i.kind, Kind::Approval { answer: None, .. }) && i.text != QUESTION).map(|i| (i.id.clone(), i.text.clone(), i.detail.clone(), asked_edit(ctx, i)))
        })
    }

    pub(super) fn child_card(&mut self, ui: &mut Ui, item: &Item, child: &str) {
        let c = self.core.lock().thread(child).map(|c| (status_color(c), c.status, face(c), c.touched_paths.len(), c.routed_note.clone(), c.rev, c.harness.progress(), c.last_turn_stopped, c.provider));
        let latest = c.as_ref().map_or_else(String::new, |c| self.cached_child_line(ui.ctx(), child, c.5).to_owned());
        let shared: Vec<(&str, &[String])> = self.overlaps.iter().filter_map(|o| o.other(child).map(|n| (n, o.paths.as_slice()))).collect();
        let overlap = shared.first().map(|(name, paths)| {
            let hover: Vec<String> = shared.iter().map(|(n, ps)| format!("{n}: {}", ps.join(", "))).collect();
            (format!("overlaps {name}: {}", paths[0]), hover.join("\n"))
        });
        let edited = c.as_ref().map_or(0, |c| c.3);
        let mut hover = vec![latest];
        if let Some(c) = &c {
            hover.extend(c.4.clone());
            if edited > 0 {
                hover.push(format!("edited {edited} file{}", if edited == 1 { "" } else { "s" }));
            }
        }
        if let Some((_, shared)) = &overlap {
            hover.push(shared.clone());
        }
        hover.retain(|line| !line.is_empty());
        let resp = ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            checks::flat_row(
                ui,
                |ui| {
                    let (caret, _) = ui.allocate_exact_size(egui::vec2(14.0, 18.0), Sense::hover());
                    ui.painter().text(caret.center(), egui::Align2::CENTER_CENTER, icon::CARET_RIGHT, crate::theme::icon_font(13.0), p().faint);
                    let Some((_, status, mark, _, _, _, progress, stopped, _)) = &c else { return };
                    let (word, color) = match status {
                        Status::Running => ("running", p().running),
                        Status::WaitingApproval => ("needs you", p().warn),
                        Status::Stopping => ("stopping", p().running),
                        Status::Idle if *stopped => ("stopped", p().faint),
                        Status::Idle => ("done", p().good),
                        Status::Failed => ("failed", p().bad),
                        Status::Cancelled => ("cancelled", p().faint),
                    };
                    ui.label(RichText::new(word).size(12.0).color(color));
                    if matches!(status, Status::Running | Status::Stopping) {
                        blot(ui, 12.0, color);
                    }
                    if let Some((done, total)) = progress {
                        ui.label(tag(&format!("{done}/{total}")));
                    }
                    let name = &mark.1;
                    ui.label(tag(&if item.detail.is_empty() { name.clone() } else { format!("{name} · {}", item.detail) }));
                },
                |ui| {
                    match &c {
                        Some(c) => agent_mark(ui, &c.2, c.8, None),
                        None => ui.label(ico(icon::GIT_FORK).color(p().muted)),
                    };
                    ui.add(egui::Label::new(RichText::new(&item.text).color(p().text)).truncate().selectable(false));
                },
            );
            if let Some((text, _)) = &overlap {
                ui.horizontal(|ui| {
                    ui.add_space(38.0);
                    ui.add(egui::Label::new(tag(text).color(p().bad)).truncate());
                });
                ui.add_space(8.0);
            }
        });
        let mut card = resp.response.interact(Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
        if !hover.is_empty() {
            card = card.on_hover_text(hover.join("\n"));
        }
        if card.clicked() {
            self.thread = Some(child.to_string());
        }
    }

    pub(super) fn captain_job_card(&mut self, ui: &mut Ui, captain: &Thread, item: &Item, worker: &str, project: &str, is_latest: bool) {
        let info = {
            let st = self.core.lock();
            st.thread(worker).map(|w| {
                let model = crate::state::model_label(&st, &w.model);
                let tier = w.tier.clone().unwrap_or_default();
                let helpers = job_helpers(&st, w);
                let report = w.final_text.as_deref().filter(|_| !w.fixing()).unwrap_or_default().to_string();
                (w.status, w.busy(), w.last_turn_stopped, w.turn, model, tier, helpers, report)
            })
        };
        let Some((status, busy, stopped, turn, model, tier, helpers, report)) = info else {
            card(p().raised).stroke(Stroke::new(1.0, p().line)).corner_radius(12).inner_margin(Margin::same(14)).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    job_dot(ui, p().faint, false);
                    ui.add(egui::Label::new(RichText::new(&item.text).font(medium(14.0)).color(p().muted)).truncate());
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        project_chip(ui, project);
                    });
                });
            });
            return;
        };
        if !is_latest {
            card(p().raised).stroke(Stroke::new(1.0, p().line)).corner_radius(12).inner_margin(Margin::symmetric(14, 10)).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui.small_button("Open").clicked() {
                            self.thread = Some(worker.to_string());
                        }
                        project_chip(ui, project);
                        ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                            job_dot(ui, p().faint, false);
                            ui.add(egui::Label::new(RichText::new(&item.text).font(medium(13.5)).color(p().muted)).truncate());
                        });
                    });
                });
            });
            return;
        }
        let waiting = status == Status::WaitingApproval;
        let running = status == Status::Running;
        let stopping = status == Status::Stopping;
        let dot_color = match status {
            Status::Running | Status::Stopping => p().running,
            Status::WaitingApproval => p().warn,
            Status::Failed => p().bad,
            Status::Idle if !stopped => p().good,
            _ => p().faint,
        };
        let elapsed = if busy {
            self.core.turn_started_at(worker, turn).map(|(at, _)| at.elapsed().as_secs())
        } else {
            None
        };
        if let Some(secs) = elapsed
            && running
        {
            ui.ctx().request_repaint_after(Duration::from_secs(if secs < 60 { 1 } else { 15 }));
        }
        let verdict = (!busy && !report.trim().is_empty()).then(|| job_verdict(&report));
        let report_key = format!("job-report:{}", item.id);
        let report_open = self.tool_open_default(&report_key, false);
        let border = if waiting { p().warn } else { p().line };
        card(p().raised).stroke(Stroke::new(if waiting { 1.5 } else { 1.0 }, border)).corner_radius(12).inner_margin(Margin::same(14)).shadow(lift()).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 8.0;
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    project_chip(ui, project);
                    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                        job_dot(ui, dot_color, running);
                        ui.add(egui::Label::new(RichText::new(&item.text).font(medium(14.0)).color(p().text)).truncate());
                    });
                });
            });
            if waiting {
                ui.label(RichText::new("Needs you").size(12.5).color(p().warn));
            }
            if busy {
                let mut meta = vec![model];
                if !tier.is_empty() {
                    meta.push(tier);
                }
                if let Some(secs) = elapsed {
                    meta.push(fmt_job_elapsed(secs));
                }
                ui.add(egui::Label::new(RichText::new(meta.join(" · ")).size(12.5).color(p().faint)).truncate());
                if !helpers.is_empty() {
                    let tree = ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 0.0;
                        let line_x = ui.cursor().left() + 3.5;
                        let top = ui.cursor().top();
                        ui.add_space(16.0);
                        ui.vertical(|ui| {
                            ui.spacing_mut().item_spacing.y = 6.0;
                            for helper in &helpers {
                                let (hc, pulse) = match helper.status {
                                    "running" => (p().running, true),
                                    "done" => (p().good, false),
                                    "failed" => (p().bad, false),
                                    _ => (p().faint, false),
                                };
                                ui.horizontal(|ui| {
                                    ui.spacing_mut().item_spacing.x = 8.0;
                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                        if !helper.model.is_empty() {
                                            ui.label(RichText::new(&helper.model).size(12.0).color(p().faint));
                                        }
                                        ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                                            job_dot(ui, hc, pulse);
                                            ui.add(egui::Label::new(RichText::new(&helper.name).size(13.0).color(p().muted)).truncate());
                                        });
                                    });
                                });
                            }
                        });
                        (line_x, top)
                    });
                    let (line_x, top) = tree.inner;
                    let bottom = tree.response.rect.bottom();
                    if bottom > top {
                        ui.painter().line_segment([egui::pos2(line_x, top + 2.0), egui::pos2(line_x, bottom - 2.0)], Stroke::new(1.0, p().line));
                    }
                }
            } else if let Some(v) = &verdict {
                let vc = match v.tone {
                    "bad" => p().bad,
                    "warn" => p().warn,
                    "good" => p().good,
                    _ => p().text,
                };
                ui.add(egui::Label::new(RichText::new(&v.verdict).font(medium(13.5)).color(vc)).wrap());
                if !v.detail.is_empty() {
                    ui.add(egui::Label::new(RichText::new(&v.detail).size(12.5).color(p().faint)).wrap());
                }
                if report_open {
                    Frame::new().fill(p().code_bg).stroke(Stroke::new(1.0, p().line)).corner_radius(8).inner_margin(Margin::same(10)).show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        markdown(ui, &mut self.md, &report_key, &hard_breaks(report.trim()), p().text, false);
                    });
                }
            } else {
                let state_word = match status {
                    Status::Failed => "Failed",
                    Status::Cancelled => "Cancelled",
                    Status::Idle if stopped => "Stopped",
                    _ => "Done",
                };
                let sc = if status == Status::Failed { p().bad } else { p().faint };
                ui.label(RichText::new(format!("{model} · {state_word}")).size(12.5).color(sc));
            }
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                if busy {
                    if ui.button("Open").clicked() {
                        self.thread = Some(worker.to_string());
                    }
                    let stop_label = if stopping { "Stopping…" } else { "Stop" };
                    let stop = egui::Button::new(RichText::new(stop_label).color(p().bad));
                    if ui.add_enabled(!stopping, stop).clicked() {
                        let (core, cap, w) = (self.core.clone(), captain.id.clone(), worker.to_string());
                        std::thread::spawn(move || {
                            core.ensure_loaded(&w);
                            if core.stop_captain_job(&cap, &w) {
                                core.edit(&cap, |t| t.harness.jobs.retain(|j| j != &w));
                            } else {
                                core.notice(&cap, "That job is not running or was started directly.");
                            }
                        });
                    }
                } else if let Some(v) = &verdict {
                    let toggle_label = if report_open { "Hide report" } else { "Read report" };
                    if ui.button(toggle_label).clicked() {
                        self.toggle_tool_default(&report_key, false, true);
                    }
                    if v.has_problems && ui.button("Fix these").clicked() {
                        self.prefill_job_fix(project, &item.text, &v.verdict);
                    }
                    if ui.add(egui::Button::new(RichText::new("Open").color(p().muted)).frame_when_inactive(false)).clicked() {
                        self.thread = Some(worker.to_string());
                    }
                } else if ui.button("Open").clicked() {
                    self.thread = Some(worker.to_string());
                }
            });
        });
    }

    fn prefill_job_fix(&mut self, project: &str, title: &str, verdict: &str) {
        if self.remote_open() {
            return;
        }
        let text = job_fix_prompt(project, title, verdict);
        self.draft = if self.draft.trim().is_empty() { text } else { format!("{}\n\n{text}", self.draft) };
        (self.focus_composer, self.caret_at_end) = (true, true);
    }
}

pub(crate) const JOB_CARD: &str = "job · ";

pub(crate) struct JobVerdict {
    pub(crate) verdict: String,
    pub(crate) detail: String,
    pub(crate) tone: &'static str,
    pub(crate) has_problems: bool,
}

pub(crate) struct JobHelper {
    pub(crate) name: String,
    pub(crate) model: String,
    pub(crate) status: &'static str,
}

pub(super) fn last_replies(items: &[Item], busy: bool) -> Vec<&str> {
    let mut open = !busy;
    let mut last = Vec::new();
    for item in items.iter().rev() {
        match item.kind {
            Kind::User => open = true,
            Kind::Assistant if open => {
                last.push(item.id.as_str());
                open = false;
            }
            _ => {}
        }
    }
    last
}

fn reply_action(ui: &mut Ui, glyph: &str, color: Color32, label: &str) -> egui::Response {
    ui.spacing_mut().button_padding = egui::vec2(4.0, 2.0);
    let button = egui::Button::new(RichText::new(glyph).font(icon_font(13.0)).color(color)).frame_when_inactive(false).min_size(egui::vec2(24.0, 24.0));
    let response = ui.add(button).on_hover_cursor(egui::CursorIcon::PointingHand);
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, label));
    response.on_hover_text(label)
}

fn part_of_check(t: &Thread, left: &Item, right: &Item) -> bool {
    matches!((&left.kind, &right.kind), (Kind::Check { .. }, Kind::Review { .. })) && crate::core::checks::review_of(&t.items, &left.id).is_some_and(|r| r.id == right.id)
}

fn flat(item: &Item) -> bool {
    match item.kind {
        Kind::Check { .. } => true,
        Kind::Child { .. } => !item.detail.starts_with(JOB_CARD),
        _ => false,
    }
}

fn clean_verdict_line(line: &str) -> String {
    let trimmed = line.trim().trim_start_matches('#').trim();
    let trimmed = trimmed.strip_prefix("- ").or_else(|| trimmed.strip_prefix("* ")).unwrap_or(trimmed).trim();
    let trimmed = if trimmed.starts_with("**") && trimmed.ends_with("**") && trimmed.len() >= 4 {
        trimmed[2..trimmed.len() - 2].trim()
    } else {
        trimmed
    };
    trimmed.to_string()
}

fn clip_chars(text: &str, max: usize) -> String {
    match text.char_indices().nth(max) {
        Some((end, _)) => format!("{}…", text[..end].trim_end()),
        None => text.to_string(),
    }
}

fn has_nonzero_issue_count(lower: &str) -> bool {
    let words: Vec<&str> = lower
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .collect();
    let issue_word = |w: &str| {
        matches!(
            w,
            "high"
                | "medium"
                | "low"
                | "critical"
                | "bug"
                | "bugs"
                | "issue"
                | "issues"
                | "problem"
                | "problems"
                | "error"
                | "errors"
                | "warning"
                | "warnings"
                | "finding"
                | "findings"
                | "regression"
                | "regressions"
        )
    };
    words.windows(2).any(|pair| {
        pair[0].parse::<u64>().is_ok_and(|n| n > 0) && issue_word(pair[1])
    })
}

fn has_problem_bullet(report: &str) -> bool {
    report.lines().any(|raw| {
        let line = raw.trim().to_ascii_lowercase();
        let rest = line
            .strip_prefix("- ")
            .or_else(|| line.strip_prefix("* "))
            .or_else(|| {
                let (num, tail) = line.split_once(". ")?;
                (!num.is_empty() && num.chars().all(|c| c.is_ascii_digit())).then_some(tail)
            })
            .unwrap_or("");
        if rest.is_empty() {
            return false;
        }
        let body = rest.trim_start_matches(['*', '[', ' ']);
        ["bug:", "issue:", "problem:", "error:", "fail:", "warning:", "high:", "medium:", "critical:"]
            .iter()
            .any(|p| body.starts_with(p))
            || ["[high]", "[medium]", "[critical]", "[bug]", "[error]"]
                .iter()
                .any(|p| rest.contains(p))
    })
}

pub(crate) fn job_verdict(report: &str) -> JobVerdict {
    let mut lines = report
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.chars().all(|c| c == '-' || c == '=' || c == '*'));
    let raw_first = lines.next().unwrap_or_default();
    let raw_second = lines.next().unwrap_or_default();
    let verdict = clip_chars(&clean_verdict_line(raw_first), 120);
    let detail = clip_chars(&clean_verdict_line(raw_second), 160);
    let vlow = verdict.to_ascii_lowercase();
    let words: Vec<&str> = vlow.split(|c: char| !c.is_ascii_alphanumeric()).filter(|w| !w.is_empty()).collect();
    let says = |any: &[&str]| any.iter().any(|k| vlow.contains(k));
    let word = |any: &[&str]| words.iter().any(|w| any.contains(w));
    let clean = says(&["no issues", "no problems", "no findings", "no bugs", "none found"]);
    let bad = says(&["not ready", "verdict: fail", "could not", "couldn't"]) || words.first() == Some(&"failed") || word(&["blocked"]);
    let warn = says(&["ready after", "needs fix", "needs work", "needs attention"]);
    let good = clean || word(&["ready", "pass", "passed", "passes", "lgtm", "clean", "fixed", "done"]);
    let tone = if bad {
        "bad"
    } else if warn {
        "warn"
    } else if good {
        "good"
    } else {
        "neutral"
    };
    let head = format!("{vlow}\n{}", detail.to_ascii_lowercase());
    let found = !word(&["fixed"]) && !clean && (has_nonzero_issue_count(&head) || has_problem_bullet(report));
    let has_problems = says(&["not ready"]) || warn || found;
    JobVerdict { verdict, detail, tone, has_problems }
}

pub(crate) fn job_fix_prompt(project: &str, title: &str, verdict: &str) -> String {
    let verdict = verdict.trim();
    if verdict.is_empty() {
        format!("Fix the problems found in {project} for \"{title}\".")
    } else {
        format!("Fix the problems found in {project} for \"{title}\": {verdict}")
    }
}

fn fmt_job_elapsed(secs: u64) -> String {
    if secs < 60 {
        format!("{secs}s")
    } else if secs < 3600 {
        format!("{} min", secs / 60)
    } else {
        let hours = secs / 3600;
        let mins = (secs % 3600) / 60;
        if mins == 0 { format!("{hours} hr") } else { format!("{hours} hr {mins} min") }
    }
}

fn short_helper_model(st: &State, model: &str) -> String {
    if model.is_empty() {
        return String::new();
    }
    let full = crate::state::model_label(st, model);
    if full.starts_with("Opus") || full.starts_with("Sonnet") || full.starts_with("Haiku") {
        full.split_whitespace().next().unwrap_or(&full).to_string()
    } else {
        full
    }
}

pub(crate) fn job_helpers(st: &State, worker: &Thread) -> Vec<JobHelper> {
    let mut out = Vec::new();
    for h in &worker.helpers {
        let status = match h.status {
            HelperStatus::Running => "running",
            HelperStatus::Done => "done",
            HelperStatus::Failed => "failed",
            HelperStatus::Stopped => "stopped",
        };
        out.push(JobHelper {
            name: clip_chars(&h.name, 80),
            model: short_helper_model(st, &h.model),
            status,
        });
    }
    for sub in st.crew(&worker.id) {
        let status = match sub.status {
            Status::Running | Status::WaitingApproval | Status::Stopping => "running",
            Status::Failed => "failed",
            Status::Cancelled => "stopped",
            Status::Idle if sub.last_turn_stopped => "stopped",
            Status::Idle => "done",
        };
        let name = if sub.title.is_empty() { &sub.name } else { &sub.title };
        out.push(JobHelper {
            name: clip_chars(name, 80),
            model: short_helper_model(st, &sub.model),
            status,
        });
    }
    if out.len() > 8 {
        let (running, done): (Vec<_>, Vec<_>) = out.into_iter().partition(|h| h.status == "running");
        let keep_done = 8usize.saturating_sub(running.len());
        let skip_done = done.len().saturating_sub(keep_done);
        out = running.into_iter().chain(done.into_iter().skip(skip_done)).collect();
    }
    out
}

fn job_dot(ui: &mut Ui, color: Color32, pulse: bool) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(8.0, 8.0), Sense::hover());
    let reduce = ui.ctx().global_style().animation_time == 0.0;
    let alpha = if pulse && !reduce {
        let t = ui.input(|i| i.time);
        ui.ctx().request_repaint_after(Duration::from_millis(80));
        0.35 + 0.65 * ((t * std::f64::consts::TAU / 1.4).sin() as f32 * 0.5 + 0.5)
    } else {
        1.0
    };
    ui.painter().circle_filled(rect.center(), 4.0, color.gamma_multiply(alpha));
}

fn project_chip(ui: &mut Ui, name: &str) {
    if name.is_empty() {
        return;
    }
    Frame::new()
        .fill(Color32::TRANSPARENT)
        .stroke(Stroke::new(1.0, p().line))
        .corner_radius(99)
        .inner_margin(Margin::symmetric(9, 2))
        .show(ui, |ui| {
            ui.label(RichText::new(name).size(12.0).color(p().muted));
        });
}

/// Two workers of one lead that edited the same files: (id, name) of each and the shared paths.
pub(super) struct Overlap {
    a: (String, String),
    b: (String, String),
    paths: Vec<String>,
}

impl Overlap {
    /// The other worker's name, if `id` is one of the pair.
    fn other(&self, id: &str) -> Option<&str> {
        match (self.a.0 == id, self.b.0 == id) {
            (true, _) => Some(&self.b.1),
            (_, true) => Some(&self.a.1),
            _ => None,
        }
    }
}

pub(super) fn overlaps(st: &State, lead: &str) -> Vec<Overlap> {
    let recent = crate::core::unix_now() - 600;
    let kids: Vec<_> = st.children(lead)
        .filter(|c| !c.touched_paths.is_empty() && (c.busy() || c.last_active >= recent))
        .map(|c| (c, c.touched_paths.iter().map(String::as_str).collect::<HashSet<_>>()))
        .collect();
    let mut out = vec![];
    for (i, (a, _)) in kids.iter().enumerate() {
        for (b, paths_b) in &kids[i + 1..] {
            let paths: Vec<String> = a.touched_paths.iter().filter(|x| paths_b.contains(x.as_str())).cloned().collect();
            if !paths.is_empty() {
                out.push(Overlap { a: (a.id.clone(), call_sign(&a.name)), b: (b.id.clone(), call_sign(&b.name)), paths });
            }
        }
    }
    out
}

/// Faint copy icon at the top right of a message, shown on hover and for 1.2 s as a check after a click.
pub(super) fn copy_button(ui: &mut Ui, text: &str, area: egui::Rect, label: &str, id: egui::Id) {
    let now = ui.input(|i| i.time);
    let copied = ui.data(|d| d.get_temp::<f64>(id)).filter(|at| now - at < 1.2);
    let size = 28.0;
    let rect = egui::Rect::from_min_size(area.right_top() - egui::vec2(size, 0.0), egui::Vec2::splat(size));
    let resp = ui.interact(rect, id.with("button"), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, label));
    if copied.is_some() || resp.has_focus() || resp.hovered() || ui.rect_contains_pointer(area) {
        if resp.hovered() || resp.has_focus() {
            ui.painter().rect_filled(rect, 6, p().soft());
        }
        let (glyph, color) = if copied.is_some() { (icon::CHECK, p().good) } else { (icon::COPY, p().muted) };
        ui.painter().text(rect.center(), egui::Align2::CENTER_CENTER, glyph, icon_font(16.0), color);
    }
    if resp.clicked() {
        ui.ctx().copy_text(text.to_owned());
        ui.data_mut(|d| d.insert_temp(id, now));
    }
    resp.on_hover_text(if copied.is_some() { "Copied" } else { label });
    if let Some(at) = copied {
        ui.ctx().request_repaint_after(Duration::from_secs_f64((1.2 - (now - at)).max(0.0)));
    }
}

#[derive(Default)]
pub(super) struct Asks<'a> {
    tick: Option<&'a mut Option<usize>>,
    shell: Option<&'a mut ShellAsk>,
    typed: bool,
}

struct ShellAsk {
    folder: Option<String>,
    command: Option<String>,
}

impl ShellAsk {
    fn folder_exists(&self, ui: &Ui) -> bool {
        let Some(folder) = &self.folder else { return false };
        let id = egui::Id::new(("shell-folder", folder));
        let now = ui.input(|i| i.time);
        if let Some((at, found)) = ui.data(|d| d.get_temp::<(f64, bool)>(id)) && now - at < 2.0 {
            return found;
        }
        let found = std::path::Path::new(folder).is_dir();
        ui.data_mut(|d| d.insert_temp(id, (now, found)));
        found
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn corner_button(ui: &Ui, area: egui::Rect, right: &mut f32, glyph: &str, label: &str, words: bool, enabled: bool, id: egui::Id) -> egui::Response {
    let ink = if enabled { p().muted } else { p().faint };
    let words = words.then(|| ui.painter().layout_no_wrap(label.to_owned(), egui::FontId::proportional(13.0), ink))
        .filter(|words| *right - area.left() > words.size().x + 42.0);
    let width = words.as_ref().map_or(28.0, |words| words.size().x + 42.0);
    let rect = egui::Rect::from_min_size(egui::pos2(*right - width, area.top()), egui::vec2(width, 28.0));
    *right = rect.left() - 2.0;
    let resp = ui.interact(rect, id, if enabled { Sense::click() } else { Sense::hover() });
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, enabled, label));
    if resp.has_focus() || ui.rect_contains_pointer(area) {
        ui.painter().rect_filled(rect, 6, p().code_bg);
        if enabled && (resp.hovered() || resp.has_focus()) {
            ui.painter().rect_filled(rect, 6, p().soft());
        }
        match words {
            Some(words) => {
                ui.painter().text(rect.left_center() + egui::vec2(18.0, 0.0), egui::Align2::CENTER_CENTER, glyph, icon_font(15.0), ink);
                ui.painter().galley(egui::pos2(rect.left() + 32.0, rect.center().y - words.size().y / 2.0), words, ink);
            }
            None => {
                ui.painter().text(rect.center(), egui::Align2::CENTER_CENTER, glyph, icon_font(16.0), ink);
            }
        }
    }
    if enabled { resp.on_hover_cursor(egui::CursorIcon::PointingHand) } else { resp }
}

enum MarkdownBlock<'a> {
    Text(&'a str),
    Code(&'a str, &'a str, bool),
    Table(Vec<Vec<&'a str>>),
}

fn table_cells(line: &str) -> Vec<&str> {
    let line = line.trim();
    let mut cells = Vec::new();
    let mut start = usize::from(line.starts_with('|'));
    let mut escaped = false;
    for (i, c) in line.char_indices().skip(start) {
        if c == '|' && !escaped {
            cells.push(line[start..i].trim());
            start = i + 1;
        }
        escaped = c == '\\' && !escaped;
    }
    if start < line.len() {
        cells.push(line[start..].trim());
    }
    cells
}

fn table_paragraph(line: &str) -> bool {
    let line = line.trim_start();
    let word = line.split_ascii_whitespace().next().unwrap_or_default();
    let list = matches!(word, "-" | "+" | "*") || word.strip_suffix(['.', ')'])
        .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()));
    !word.is_empty() && !list && !word.starts_with(['>', '#', '<'])
        && !word.starts_with("```") && !word.starts_with("~~~")
        && !['-', '*', '_'].into_iter().any(|marker| {
            let mut chars = line.chars().filter(|c| !c.is_whitespace());
            chars.by_ref().take(3).filter(|&c| c == marker).count() == 3 && chars.all(|c| c == marker)
        })
}

fn formula_at(text: &str) -> Option<(&str, usize, bool)> {
    let (open, close) = [("$$", "$$"), ("\\[", "\\]")].into_iter().find(|(open, _)| text.starts_with(*open))?;
    let body = &text[open.len()..];
    let end = body.match_indices('\n').map(|(at, _)| at).find(|at| body[at + 1..].lines().next().is_none_or(|line| line.trim().is_empty())).unwrap_or(body.len());
    let body = &body[..end];
    let Some(at) = body.find(close) else {
        let alone = body.lines().next().is_none_or(|line| line.trim().is_empty());
        let growing = alone && text[open.len() + end..].trim().is_empty() && !body.trim().is_empty();
        return growing.then(|| (body.trim(), text.len(), false));
    };
    let after = &body[at + close.len()..];
    let line = after.find('\n').map_or(after.len(), |at| at + 1);
    let source = body[..at].trim();
    (!source.is_empty() && after[..line].trim().is_empty()).then(|| (source, open.len() + at + close.len() + line, true))
}

fn markdown_blocks(text: &str, formulas: bool) -> Vec<MarkdownBlock<'_>> {
    if ["|", "```", "~~~", "$$", "\\["].iter().all(|mark| !text.contains(mark)) {
        return vec![MarkdownBlock::Text(text)];
    }
    let mut offset = 0;
    let mut lines = text.split_inclusive('\n').map(|line| {
        let start = offset;
        offset += line.len();
        (start, line)
    }).peekable();
    let mut blocks = Vec::new();
    let mut rest = 0;
    while let Some((start, line)) = lines.next() {
        let trimmed = line.trim_start_matches(' ');
        let indent = line.len() - trimmed.len();
        let mut fence = None;
        if code_fence(line, &mut fence) {
            let body = start + line.len();
            let mut end = text.len();
            for (at, next) in lines.by_ref() {
                code_fence(next, &mut fence);
                if fence.is_none() {
                    end = at;
                    break;
                }
            }
            if indent == 0 {
                if !text[rest..start].trim().is_empty() {
                    blocks.push(MarkdownBlock::Text(&text[rest..start]));
                }
                let code = &text[body..end];
                let lang = trimmed.trim_start_matches(['`', '~']).split([' ', ',', '{', '\r', '\n']).find(|word| !word.is_empty()).unwrap_or_default();
                blocks.push(MarkdownBlock::Code(lang, code.strip_suffix("\r\n").or_else(|| code.strip_suffix('\n')).unwrap_or(code), fence.is_none()));
                rest = lines.peek().map_or(text.len(), |&(start, _)| start);
            }
            continue;
        }
        if formulas && indent == 0 && let Some((source, after, closed)) = formula_at(&text[start..]) {
            if !text[rest..start].trim().is_empty() {
                blocks.push(MarkdownBlock::Text(&text[rest..start]));
            }
            blocks.push(MarkdownBlock::Code("math", source, closed));
            rest = start + after;
            while lines.next_if(|&(at, _)| at < rest).is_some() {}
            continue;
        }
        if indent != 0 || trimmed.starts_with('\t') || !table_paragraph(line) {
            continue;
        }
        let Some(&(_, separator)) = lines.peek() else { break };
        if !line.contains('|') && !separator.contains('|') {
            continue;
        }
        let separator = table_cells(separator);
        if separator.is_empty() || !separator.iter().all(|cell| {
            let dashes = cell.strip_prefix(':').unwrap_or(cell);
            let dashes = dashes.strip_suffix(':').unwrap_or(dashes);
            !dashes.is_empty() && dashes.bytes().all(|b| b == b'-')
        }) {
            continue;
        }
        let header = table_cells(line);
        if header.len() != separator.len() {
            continue;
        }
        if !text[rest..start].trim().is_empty() {
            blocks.push(MarkdownBlock::Text(&text[rest..start]));
        }
        lines.next();
        let mut rows = vec![header];
        while let Some(&(_, line)) = lines.peek() {
            if !table_paragraph(line) {
                break;
            }
            rows.push(table_cells(line));
            lines.next();
        }
        blocks.push(MarkdownBlock::Table(rows));
        rest = lines.peek().map_or(text.len(), |&(start, _)| start);
    }
    if !text[rest..].trim().is_empty() {
        blocks.push(MarkdownBlock::Text(&text[rest..]));
    }
    blocks
}

fn markdown_content(ui: &mut Ui, cache: &mut egui_commonmark::CommonMarkCache, text: &str, width: f32, mut asks: Asks<'_>) {
    let mut boxes = 0;
    for (index, block) in markdown_blocks(text, !asks.typed).into_iter().enumerate() {
        match block {
            MarkdownBlock::Text(text) => {
                egui::ScrollArea::horizontal().id_salt(("markdown", index)).min_scrolled_width(0.0).show(ui, |ui| {
                    ui.set_max_width(width);
                    let viewer = egui_commonmark::CommonMarkViewer::new().link_icon(link_icon);
                    let Some(clicked) = asks.tick.as_deref_mut() else {
                        viewer.show(ui, cache, &github_links(text));
                        return;
                    };
                    let mut edited = github_links(text).into_owned();
                    let before = crate::github::tasks(&edited);
                    let widgets = &mut ui.visuals_mut().widgets;
                    widgets.inactive.fg_stroke.color = p().text;
                    widgets.inactive.bg_stroke = Stroke::new(1.0, p().line);
                    for state in [&mut widgets.inactive, &mut widgets.hovered, &mut widgets.active] {
                        state.corner_radius = 3.into();
                    }
                    if viewer.show_mut(ui, cache, &mut edited).response.changed() {
                        let after = crate::github::tasks(&edited);
                        *clicked = before.iter().zip(&after).position(|(a, b)| a.0 != b.0).map(|at| boxes + at);
                    }
                    boxes += before.len();
                });
            }
            MarkdownBlock::Code(mark, code, closed) => {
                let id = ui.make_persistent_id(("copy-code", index));
                if mark == "chart" && closed && !asks.typed && let Some(chart) = super::chart::parse(code) {
                    ui.add_space(6.0);
                    super::chart::show(ui, &chart, code, id);
                    ui.add_space(14.0);
                    continue;
                }
                let subject = drawing::subject(mark).filter(|_| closed && !asks.typed && !code.trim().is_empty());
                let (again, note) = match subject.map(|subject| drawing::show(ui, subject, code, id)) {
                    Some(drawing::Shown::Drawn) => continue,
                    Some(drawing::Shown::Code { again, note }) => (again, note),
                    None => (false, ""),
                };
                Frame::new().fill(p().code_bg).stroke(Stroke::new(1.0, p().line)).corner_radius(9)
                    .inner_margin(Margin { left: 12, right: 6, top: 6, bottom: 6 }).show(ui, |ui| {
                        let available = ui.available_width();
                        let start = ui.next_widget_position();
                        ui.spacing_mut().item_spacing.y = 0.0;
                        ui.set_width((available - 36.0).max(0.0));
                        ui.set_min_height(28.0);
                        ui.add_space(5.0);
                        let font = code_mono(egui::TextStyle::Monospace.resolve(ui.style()).size);
                        let lang = super::syntax::detect(mark);
                        let text = if lang == super::syntax::Lang::Plain || code.len() > HIGHLIGHT_CAP {
                            egui::WidgetText::from(RichText::new(code).font(font).color(p().text))
                        } else {
                            super::syntax::cached_job(ui.ctx(), code, lang, font, &[], 0).into()
                        };
                        ui.add(egui::Label::new(text).selectable(true).wrap());
                        let area = egui::Rect::from_min_size(start, egui::vec2(available, ui.min_rect().height()));
                        let command = asks.shell.as_deref_mut().filter(|_| closed).and_then(|shell| Some((shell, crate::terminal::command_in(mark, code)?)));
                        let odd = matches!(&command, Some((_, Err(_))));
                        copy_button(ui, code, area, if odd { "Copy code. Has hidden characters" } else { "Copy code" }, id);
                        if again {
                            let mut right = area.right() - 30.0;
                            drawing::show_again(ui, area, &mut right, id);
                        }
                        if let Some((shell, Ok(command))) = command {
                            let missing = ui.rect_contains_pointer(area) && !shell.folder_exists(ui);
                            let tip = if missing { "Folder is missing" } else { "Open in terminal" };
                            let mut right = area.right() - 30.0;
                            let button = corner_button(ui, area, &mut right, icon::TERMINAL, "Open in terminal", true, !missing, id.with("terminal"));
                            if button.on_hover_text(tip).clicked() {
                                shell.command = Some(command);
                            }
                        }
                        ui.set_width(available);
                    });
                if !note.is_empty() {
                    ui.add_space(-6.0);
                    ui.label(RichText::new(note).size(13.0).color(p().faint));
                }
            }
            MarkdownBlock::Table(rows) => {
                egui::ScrollArea::horizontal().id_salt(("table", index)).min_scrolled_width(0.0).show(ui, |ui| {
                    ui.push_id(index, |ui| markdown_table(ui, cache, &rows, width));
                });
            }
        }
    }
}

fn fit_columns(natural: &[f32], width: f32) -> Vec<f32> {
    let mut left = width;
    let mut order: Vec<usize> = (0..natural.len()).collect();
    order.sort_by(|a, b| natural[*a].total_cmp(&natural[*b]));
    let mut fitted = natural.to_vec();
    for (done, column) in order.into_iter().enumerate() {
        fitted[column] = natural[column].min((left / (natural.len() - done) as f32).max(TABLE_MIN));
        left -= fitted[column];
    }
    fitted
}

fn bare_cell(cell: &str) -> String {
    let mut out = String::new();
    let mut rest = cell;
    while let Some(at) = rest.find("](") {
        let (Some(open), Some(close)) = (rest[..at].rfind('['), rest[at..].find(')')) else { break };
        out.push_str(&rest[..open]);
        out.push_str(&rest[open + 1..at]);
        rest = &rest[at + close + 1..];
    }
    out.push_str(rest);
    out.replace("**", "").replace('`', "")
}

const TABLE_PAD: egui::Vec2 = egui::vec2(12.0, 8.0);
const TABLE_MIN: f32 = 72.0;

fn markdown_table(ui: &mut Ui, cache: &mut egui_commonmark::CommonMarkCache, rows: &[Vec<&str>], width: f32) {
    let columns = rows[0].len();
    let id = ui.id().with("columns");
    let size = egui::TextStyle::Body.resolve(ui.style()).size;
    let natural: Vec<f32> = (0..columns).map(|column| {
        let widest = rows.iter().enumerate().filter_map(|(row, cells)| {
            let cell = bare_cell(cells.get(column)?);
            let font = if row == 0 || cells[column].contains("**") { strong(size) } else { egui::TextStyle::Body.resolve(ui.style()) };
            Some(ui.painter().layout_no_wrap(cell, font, p().text).size().x)
        }).fold(0.0, f32::max);
        (widest * 1.05 + TABLE_PAD.x * 2.0 + 6.0).ceil().max(44.0)
    }).collect();
    let mut widths = ui.data(|d| d.get_temp::<Vec<f32>>(id))
        .filter(|widths| widths.len() == columns && widths.iter().sum::<f32>() <= width + 1.0)
        .unwrap_or_else(|| fit_columns(&natural, width));
    let total: f32 = widths.iter().sum();
    let start = ui.next_widget_position();
    let mut edges = vec![start.x];
    for column in &widths {
        edges.push(edges.last().copied().unwrap_or(start.x) + column);
    }
    ui.spacing_mut().item_spacing.y = 0.0;
    let head = ui.painter().add(egui::Shape::Noop);
    for (row, cells) in rows.iter().enumerate() {
        let y = ui.next_widget_position().y;
        let mut height = ui.text_style_height(&egui::TextStyle::Body);
        for (column, cell) in cells.iter().take(columns).enumerate() {
            let left = edges[column] + TABLE_PAD.x;
            let right = (edges[column + 1] - TABLE_PAD.x).max(left);
            let rect = egui::Rect::from_min_max(egui::pos2(left, y + TABLE_PAD.y), egui::pos2(right, y + TABLE_PAD.y));
            let mut cell_ui = ui.new_child(egui::UiBuilder::new().id_salt((row, column)).max_rect(rect).layout(Layout::top_down(Align::Min)));
            let clip = ui.clip_rect();
            cell_ui.set_clip_rect(egui::Rect::from_min_max(egui::pos2(left, clip.top()), egui::pos2(right, clip.bottom())).intersect(clip));
            cell_ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Wrap);
            if !cell.is_empty() {
                let bold = if row == 0 && !cell.contains('*') { "**" } else { "" };
                egui_commonmark::CommonMarkViewer::new().link_icon(link_icon).show(&mut cell_ui, cache, &format!("&#8203;{bold}{}{bold}", github_links(cell)));
            }
            height = height.max(cell_ui.min_rect().height());
        }
        let (rect, _) = ui.allocate_exact_size(egui::vec2(total, height + TABLE_PAD.y * 2.0), Sense::hover());
        if row == 0 {
            let round = if rows.len() > 1 { egui::CornerRadius { nw: 10, ne: 10, ..egui::CornerRadius::ZERO } } else { 10.into() };
            ui.painter().set(head, egui::Shape::rect_filled(rect, round, p().code_bg));
        }
        if row + 1 < rows.len() {
            ui.painter().hline(rect.x_range(), rect.bottom(), Stroke::new(1.0, p().line));
        }
    }
    let bottom = ui.next_widget_position().y;
    let whole = egui::Rect::from_min_max(start, egui::pos2(start.x + total, bottom));
    ui.painter().rect_stroke(whole, 10, Stroke::new(1.0, p().line), egui::StrokeKind::Inside);
    for (column, &x) in edges.iter().enumerate().skip(1).take(columns - 1) {
        let top = egui::pos2(x, start.y);
        let end = egui::pos2(x, bottom);
        let handle = egui::Rect::from_min_max(top, end).expand2(egui::vec2(3.0, 0.0));
        let response = ui.interact(handle, id.with(column), Sense::click_and_drag()).on_hover_and_drag_cursor(egui::CursorIcon::ResizeHorizontal);
        response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::DragValue, response.enabled(), format!("Resize table column {column}")));
        if response.hovered() || response.dragged() || response.has_focus() {
            ui.painter().line_segment([top, end], Stroke::new(1.0, p().muted));
        }
        let keyboard = if response.has_focus() {
            ui.input(|i| (u8::from(i.key_pressed(egui::Key::ArrowRight)) as f32 - u8::from(i.key_pressed(egui::Key::ArrowLeft)) as f32) * 8.0)
        } else {
            0.0
        };
        let delta = response.drag_delta().x + keyboard;
        if delta != 0.0 {
            let change = delta.clamp((44.0 - widths[column - 1]).min(0.0), (widths[column] - 44.0).max(0.0));
            widths[column - 1] += change;
            widths[column] -= change;
            ui.data_mut(|d| d.insert_temp(id, widths.clone()));
            ui.ctx().request_repaint();
        }
    }
}

fn message_line(item: &Item) -> String {
    let line = |text: &str| text.lines().map(str::trim).find(|l| !l.is_empty()).map(str::to_owned);
    let found = crate::github::parts(&item.text).into_iter().find_map(|part| match part {
        crate::github::Part::Data { title, .. } => Some(title.to_string()),
        crate::github::Part::Text(text) => line(text),
    });
    found.map_or_else(|| "Picture".into(), |line| line.chars().take(200).collect())
}

/// Laid-out row heights for one thread at one column width; unmeasured rows are estimated by the mean.
#[derive(Clone, Default)]
pub(super) struct RowHeights {
    pub(super) width: u32,
    pub(super) known: usize,
    n: u32,
    avg: f32,
    /// An unmeasured row keeps its first guess. Following the moving mean, every new row would resize all the
    /// skipped space above the viewport at once and push the transcript off screen.
    by_id: std::collections::HashMap<String, (f32, bool)>,
}

impl RowHeights {
    pub(super) fn estimate(&mut self, id: &str) -> f32 {
        if let Some(&(h, _)) = self.by_id.get(id) {
            return h;
        }
        let guess = if self.n == 0 { 72.0 } else { self.avg };
        self.by_id.insert(id.to_owned(), (guess, false));
        guess
    }

    pub(super) fn measure(&mut self, id: &str, height: f32) {
        if let Some((value, measured)) = self.by_id.get_mut(id) {
            *value = height;
            if *measured {
                return;
            }
            *measured = true;
        } else {
            self.by_id.insert(id.to_owned(), (height, true));
        }
        self.n += 1;
        self.avg += (height - self.avg) / self.n as f32;
    }
}

pub(super) fn arrive(ui: &Ui, item: &Item, to: Color32, old: bool) -> Color32 {
    if ui.style().animation_time == 0.0 {
        return to;
    }
    let now = ui.input(|i| i.time);
    let open = ui.data(|d| d.get_temp::<f64>(egui::Id::new("arrive-open"))).unwrap_or(f64::MAX);
    let id = ui.make_persistent_id(("arrive", &item.id));
    let seen = ui.data_mut(|d| *d.get_temp_mut_or_insert_with(id, || if old || now <= open + 0.1 { f64::NEG_INFINITY } else { now }));
    let t = ((now - seen) / 0.20) as f32;
    if t >= 1.0 {
        return to;
    }
    ui.ctx().request_repaint();
    p().muted.lerp_to_gamma(to, egui::emath::easing::cubic_out(t))
}

/// The file a Read, Edit or Write row names, if its summary holds one.
fn tool_path(text: &str) -> Option<String> {
    let (tool, rest) = text.lines().next()?.split_once(' ')?;
    let path = rest.split(", ").next()?.trim();
    (matches!(tool, "Read" | "NotebookRead" | "Write" | "Edit" | "MultiEdit" | "NotebookEdit") && path.contains('/')).then(|| path.to_string())
}

pub(super) fn model_switch_notice(text: &str) -> bool {
    matches!(text.strip_prefix("Continuing with "), Some("Claude" | "Codex" | "Antigravity" | "GitHub Copilot"))
        || text.split_once(" hit its usage limit, so this task moved to ").is_some_and(|(from, to)| {
            Provider::ALL.iter().any(|p| p.short_label() == from)
                && Provider::ALL.iter().any(|p| p.short_label() == to)
        })
}

pub(super) fn compacted_row(ui: &mut Ui, text: &str, ink: Color32) {
    ui.horizontal_top(|ui| {
        ui.label(ico(icon::ARROWS_IN_SIMPLE).color(ink));
        ui.add(egui::Label::new(RichText::new(text).color(ink)).wrap());
    });
}

fn switch_divider(ui: &mut Ui, text: &str, ink: Color32) {
    let available = ui.available_rect_before_wrap();
    let mut job = egui::text::LayoutJob::default();
    job.wrap.max_width = (available.width() - 44.0).max(1.0);
    job.halign = Align::Center;
    job.append(icon::SHUFFLE, 0.0, egui::TextFormat::simple(icon_font(13.0), ink));
    job.append(text, 6.0, egui::TextFormat::simple(medium(12.0), ink));
    let galley = ui.painter().layout_job(job);
    let response = ui.vertical_centered(|ui| ui.add(egui::Label::new(galley))).inner;
    let line_y = response.rect.center().y;
    for range in [available.left()..=(response.rect.left() - 8.0), (response.rect.right() + 8.0)..=available.right()] {
        if !range.is_empty() {
            ui.painter().hline(range, line_y, Stroke::new(1.0, p().line));
        }
    }
}

fn start_row(ui: &mut Ui, glyph: &str, color: Color32, title: &str, subtitle: &str, hint: &str) -> egui::Response {
    let response = row_of(ui, 44.0, hint, false, 0.0, |ui| {
        ui.label(ico(glyph).color(color));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.label(ico(icon::ARROW_RIGHT).size(14.0).color(p().faint));
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                let mut text = egui::text::LayoutJob::default();
                let font = if subtitle.is_empty() { egui::TextStyle::Body.resolve(ui.style()) } else { medium(14.0) };
                text.append(title, 0.0, egui::TextFormat::simple(font, p().text));
                if !subtitle.is_empty() {
                    text.append(subtitle, 7.0, egui::TextFormat::simple(medium(12.0), p().faint));
                }
                ui.add(egui::Label::new(text).truncate().selectable(false));
            });
        });
    });
    ui.painter().hline(response.rect.x_range(), response.rect.top(), Stroke::new(1.0, p().line));
    response.on_hover_text(hint).on_hover_cursor(egui::CursorIcon::PointingHand)
}

const CAPTAIN_STARTERS: [(&str, &str, &str, &str); 3] = [
    (icon::LIST_CHECKS, "Catch me up", "What changed across projects", "Catch me up on what changed across my projects."),
    (icon::WARNING, "What needs me", "Approvals and failed runs", "Show me which approvals and failed runs need my attention."),
    (icon::USERS_THREE, "Split up a task", "Plan it and send workers", "Help me plan this task and split it among workers:"),
];

const FIRST_RUN_EVERY: Duration = Duration::from_secs(5);

#[derive(Default)]
pub(super) struct FirstRun {
    known: Option<[ProviderInfo; Provider::ALL.len()]>,
    github: Option<GitHubCli>,
    folders: Vec<(std::path::PathBuf, usize)>,
    waiting: Option<FirstRunEffect>,
    checked: Option<Instant>,
    github_job: Option<Job<GitHubCli>>,
    folders_job: Option<Job<Vec<(std::path::PathBuf, usize)>>>,
    provider_job: Option<Job<()>>,
}

fn finished<T>(job: &mut Option<Job<T>>) -> Option<T> {
    let result = job.as_ref()?.lock().unwrap_or_else(|e| e.into_inner()).take()?;
    *job = None;
    Some(result)
}

fn first_run_line(ui: &mut Ui, right: impl FnOnce(&mut Ui), left: impl FnOnce(&mut Ui)) {
    let size = egui::vec2(ui.available_width(), 52.0);
    ui.allocate_ui_with_layout(size, Layout::right_to_left(Align::Center), |ui| {
        ui.set_min_size(size);
        ui.spacing_mut().item_spacing.x = 10.0;
        right(ui);
        ui.with_layout(Layout::left_to_right(Align::Center), left);
    });
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum FirstRunEffect {
    SignIn(Provider),
    Install(Provider),
    GitHubSignIn,
    GitHubInstall,
    Stop,
    Settings,
    OpenProject,
    Ask,
}

impl FirstRunEffect {
    fn uses_terminal(self) -> bool {
        matches!(self, Self::SignIn(_) | Self::Install(_) | Self::GitHubSignIn)
    }
}

#[derive(Clone, Debug, PartialEq)]
enum StepAction {
    Ready,
    Checking,
    Waiting(&'static str),
    Button {
        label: &'static str,
        accessible: &'static str,
        effect: FirstRunEffect,
    },
}

#[derive(Clone, Debug, PartialEq)]
struct FirstRunStep {
    provider: Option<Provider>,
    title: &'static str,
    detail: &'static str,
    settings: Option<&'static str>,
    hot_key: &'static str,
    action: StepAction,
}

fn first_run_steps(
    info: Option<&[ProviderInfo; Provider::ALL.len()]>,
    github: Option<GitHubCli>,
    waiting: Option<FirstRunEffect>,
) -> [FirstRunStep; Provider::ALL.len() + 1] {
    let button = |label: &'static str, accessible: &'static str, effect: FirstRunEffect| match effect {
        FirstRunEffect::Install(_) if waiting == Some(effect) => StepAction::Waiting("Installing…"),
        _ if waiting == Some(effect) => StepAction::Waiting("Finish in your browser"),
        _ => StepAction::Button { label, accessible, effect },
    };
    let agent = |at: usize, title, hot_key, [sign_in, install, settings]: [&'static str; 3]| {
        let provider = Provider::ALL[at];
        let action = match info.map(|all| &all[at]) {
            None => StepAction::Checking,
            Some(i) if i.installed && i.signed_in => StepAction::Ready,
            Some(i) if i.installed => button("Sign in", sign_in, FirstRunEffect::SignIn(provider)),
            Some(i) if !i.path.is_empty() => button("Settings", settings, FirstRunEffect::Settings),
            Some(_) => button("Install", install, FirstRunEffect::Install(provider)),
        };
        FirstRunStep { provider: Some(provider), title, detail: "", settings: Some(settings), hot_key, action }
    };
    let github = FirstRunStep {
        provider: None,
        title: "GitHub",
        detail: if github == Some(GitHubCli::Unknown) { "Couldn't check your sign-in" } else { "Pull requests and issues" },
        settings: None,
        hot_key: "first-run-github",
        action: match github {
            None => StepAction::Checking,
            Some(GitHubCli::Ready) => StepAction::Ready,
            Some(GitHubCli::SignedOut | GitHubCli::Unknown) => button("Sign in", "Sign in to GitHub", FirstRunEffect::GitHubSignIn),
            Some(GitHubCli::Missing) => button("Install", "Install the GitHub command line tool", FirstRunEffect::GitHubInstall),
        },
    };
    [
        agent(0, "Claude Code", "first-run-claude", ["Sign in to Claude Code", "Install Claude Code", "Set up Claude Code in Settings"]),
        agent(1, "Codex", "first-run-codex", ["Sign in to Codex", "Install Codex", "Set up Codex in Settings"]),
        agent(2, "Antigravity", "first-run-antigravity", ["Sign in to Antigravity", "Install Antigravity", "Set up Antigravity in Settings"]),
        agent(3, "GitHub Copilot", "first-run-copilot", ["Sign in to Copilot", "Install Copilot", "Set up Copilot in Settings"]),
        github,
    ]
}

#[derive(Clone, Debug, PartialEq)]
struct AttentionThread {
    id: String,
    project: String,
    title: String,
    waiting: bool,
    subtitle: String,
}

enum StartAction {
    Thread(String, String),
    Issues(String, String),
    Changes,
    Schedules,
}

fn attention_threads(st: &State, project: &str, now: i64) -> Vec<AttentionThread> {
    let mut rows: Vec<&Thread> = st
        .threads
        .iter()
        .filter(|t| !t.archived && !t.is_side_chat() && t.project == project && matches!(t.status, Status::WaitingApproval | Status::Failed))
        .collect();
    rows.sort_by_key(|t| (t.status != Status::WaitingApproval, std::cmp::Reverse(t.last_active)));
    rows.truncate(4);
    rows.into_iter()
        .map(|t| {
            let waiting = t.status == Status::WaitingApproval;
            let subtitle = if waiting {
                "needs your approval".into()
            } else {
                match compact_age(now, t.last_active).as_str() {
                    "" => "failed".into(),
                    "now" => "failed just now".into(),
                    age => format!("failed {age} ago"),
                }
            };
            AttentionThread { id: t.id.clone(), project: t.project.clone(), title: t.title.clone(), waiting, subtitle }
        })
        .collect()
}

fn home_summary(running: usize, needs: usize) -> String {
    let word = |n: usize| match n {
        0..=9 => ["zero", "one", "two", "three", "four", "five", "six", "seven", "eight", "nine"][n].to_string(),
        _ => n.to_string(),
    };
    let cap = |s: String| s[..1].to_uppercase() + &s[1..];
    if running == 0 {
        return "Nothing running.".into();
    }
    let mut line = format!("{} agent{} running.", cap(word(running)), if running == 1 { "" } else { "s" });
    if needs > 0 {
        line += &format!(" {} {} you.", cap(word(needs)), if needs == 1 { "needs" } else { "need" });
    }
    line
}

pub(super) fn asked_edit(ctx: &egui::Context, item: &Item) -> Option<Arc<crate::asked::Edit>> {
    if item.diff.is_empty() {
        return None;
    }
    let (id, size) = (egui::Id::new(("asked-edit", &item.id)), item.diff.len());
    let known = ctx.data(|d| d.get_temp::<(usize, Option<Arc<crate::asked::Edit>>)>(id)).filter(|(of, _)| *of == size);
    known.map_or_else(|| {
        let edit = crate::asked::Edit::on(item).map(Arc::new);
        ctx.data_mut(|d| d.insert_temp(id, (size, edit.clone())));
        edit
    }, |(_, edit)| edit)
}

pub(super) fn approval_card(ui: &mut Ui, core: &Arc<Core>, t: &Thread, item: &Item, answer: Option<bool>, keys: bool, room: f32) -> (bool, Option<egui::Rect>) {
    let waiting = answer.is_none();
    let frame = approval_frame(waiting);
    let edit = asked_edit(ui.ctx(), item);
    let max_height = room.clamp(52.0, if edit.is_some() { 212.0 } else { 166.0 });
    let mut shown_allow = None;
    let mut whole = true;
    frame.show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.spacing_mut().item_spacing.y = 8.0;
        let (reason, command) = if edit.is_some() { (None, "") } else { split_reason(&item.detail) };
        let asks = edit.as_ref().map_or_else(|| item.text.clone(), |edit| edit.title());
        ui.horizontal_wrapped(|ui| {
            ui.label(ico(if waiting { icon::WARNING } else { icon::SHIELD_CHECK }).color(if waiting { p().warn } else { p().muted }));
            let who = if t.is_worker() { format!("{} ({})", face(t).1, t.provider.short_label()) } else { t.provider.short_label().to_string() };
            let title = match (waiting, asks.as_str()) {
                (true, "Run a command") => format!("{who} wants to run a command"),
                (true, text) if t.is_worker() => format!("{who}: {text}"),
                (true, text) if !text.ends_with('?') => format!("{text}?"),
                _ => item.text.clone(),
            };
            ui.add(egui::Label::new(RichText::new(title).font(medium(14.0)).color(p().text)).wrap());
        });
        if let Some(edit) = &edit {
            edit_reason(ui, edit);
        }
        let body = |ui: &mut Ui| {
            if let Some(edit) = &edit {
                edit_lines(ui, &item.id, edit);
            }
            if let Some(reason) = reason {
                ui.add(egui::Label::new(RichText::new(reason).size(12.5).color(p().muted)).wrap());
            }
            if !command.is_empty() {
                let fill = if waiting { p().code_bg } else { p().page };
                Frame::new().fill(fill).corner_radius(8).inner_margin(Margin::symmetric(10, 8)).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.add(egui::Label::new(RichText::new(command).font(code_mono(13.0)).color(p().text)).wrap());
                });
            }
        };
        if waiting {
            let shown = egui::ScrollArea::vertical().id_salt(&item.id).max_height(max_height).min_scrolled_height(0.0).show(ui, body);
            whole = shown.state.offset.y + shown.inner_rect.height() >= shown.content_size.y - 1.0;
            if let Some(edit) = &edit {
                let read = egui::Id::new(("asked-read", &item.id));
                if whole {
                    ui.data_mut(|d| d.insert_temp(read, true));
                }
                whole = ui.data(|d| d.get_temp::<bool>(read)).unwrap_or(false);
                if !whole {
                    ui.label(tag("Scroll to read it all"));
                }
                whole &= edit.more == 0;
            } else if !whole {
                ui.label(tag("Scroll to read it all"));
            }
        } else {
            body(ui);
        }
        match answer {
            None => {
                let remember = (t.can_remember_command() && t.context.pending_commands.contains_key(&item.id)).then(|| core.clone());
                let narrow = ui.available_width() < 340.0;
                let always = |ui: &mut Ui| {
                    let Some(core) = &remember else { return };
                    let button = egui::Button::new(RichText::new("Always allow here").size(13.0).color(p().muted)).frame_when_inactive(false);
                    if ui.add(button).on_hover_text("Allow this exact command in this thread, in the same folder and sandbox, until Leo quits").clicked() {
                        let (core, thread, id) = (core.clone(), t.id.clone(), item.id.clone());
                        std::thread::spawn(move || core.allow_here(&thread, &id));
                    }
                };
                ui.horizontal(|ui| {
                    if !narrow {
                        always(ui);
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let allow = ui.add(primary_button(if keys && whole { "Allow   ⌘↵" } else { "Allow" }));
                        shown_allow = Some(allow.rect);
                        if allow.clicked() {
                            core.answer(&t.id, &item.id, true);
                        }
                        if ui.add(secondary_button(if keys { "Deny   esc" } else { "Deny" })).clicked() {
                            core.answer(&t.id, &item.id, false);
                        }
                    });
                });
                if narrow {
                    always(ui);
                }
            }
            Some(a) => {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;
                    ui.label(ico(if a { icon::CHECK } else { icon::X }).color(p().muted));
                    ui.label(RichText::new(if a { "Allowed" } else { "Denied" }).color(p().muted));
                });
            }
        }
    });
    (whole, shown_allow)
}

pub(super) fn edit_reason(ui: &mut Ui, edit: &crate::asked::Edit) {
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        ui.label(RichText::new(&edit.reason).size(12.5).color(p().muted));
        if !edit.folder.is_empty() {
            ui.label(RichText::new(format!("Also allows more edits in {}", edit.folder)).size(12.5).color(p().warn));
        }
    });
}

pub(super) fn edit_lines(ui: &mut Ui, item: &str, edit: &crate::asked::Edit) {
    ui.scope(|ui| {
        ui.spacing_mut().item_spacing.y = 4.0;
        for (at, file) in edit.files.iter().enumerate() {
            if at > 0 {
                ui.add_space(10.0);
            }
            ui.allocate_ui_with_layout(egui::vec2(ui.available_width(), 24.0), Layout::right_to_left(Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                if file.removed > 0 {
                    ui.label(RichText::new(format!("−{}", super::spend::grouped(file.removed as u64))).font(mono(12.5)).color(p().removed()));
                }
                if file.added > 0 {
                    ui.label(RichText::new(format!("+{}", super::spend::grouped(file.added as u64))).font(mono(12.5)).color(p().added()));
                }
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    ui.add(egui::Label::new(RichText::new(&file.path).font(mono(12.5)).color(p().text)).truncate()).on_hover_text(&file.path);
                });
            });
            if !file.note.is_empty() {
                ui.add(egui::Label::new(RichText::new(&file.note).size(12.5).color(p().muted)).wrap());
            }
            if !file.lines.is_empty() {
                Frame::new().fill(p().code_bg).corner_radius(8).inner_margin(Margin::symmetric(0, 5)).show(ui, |ui| changed_rows(ui, egui::Id::new(("asked-rows", item, at)), &file.lines));
            }
        }
        if edit.more > 0 {
            let (n, s) = (super::spend::grouped(edit.more as u64), if edit.more == 1 { "" } else { "s" });
            ui.add_space(4.0);
            ui.label(RichText::new(format!("{n} more line{s} not shown")).size(12.5).color(p().warn));
        }
    });
}

fn changed_rows(ui: &mut Ui, id: egui::Id, lines: &[String]) {
    const INSET: f32 = 10.0;
    let (width, font) = (ui.available_width(), code_mono(13.0));
    let lay = |ui: &Ui, line: &str| {
        let text = line.get(1..).filter(|_| !line.starts_with('@')).map_or_else(|| line.to_string(), |rest| format!("{} {rest}", &line[..1]));
        let job = egui::text::LayoutJob::simple(text, font.clone(), super::changes::diff_colors(line).0, width - INSET * 2.0);
        ui.fonts_mut(|f| f.layout_job(job))
    };
    let key = (width.to_bits(), font.size.to_bits(), lines.len());
    let known = ui.data(|d| d.get_temp::<((u32, u32, usize), Arc<Vec<f32>>)>(id)).filter(|(of, _)| *of == key);
    let tops = known.map(|(_, tops)| tops).unwrap_or_else(|| {
        let mut tops = vec![0.0];
        for line in lines {
            tops.push(tops[tops.len() - 1] + lay(ui, line).size().y + 2.0);
        }
        let tops = Arc::new(tops);
        ui.data_mut(|d| d.insert_temp(id, (key, tops.clone())));
        tops
    });
    let (area, _) = ui.allocate_exact_size(egui::vec2(width, tops[lines.len()]), Sense::hover());
    let clip = ui.clip_rect();
    let first = tops.partition_point(|top| area.top() + top <= clip.top()).saturating_sub(1);
    for at in first..lines.len() {
        let row = egui::Rect::from_min_max(egui::pos2(area.left(), area.top() + tops[at]), egui::pos2(area.right(), area.top() + tops[at + 1]));
        if row.top() > clip.bottom() {
            break;
        }
        ui.painter().rect_filled(row, 0, super::changes::diff_colors(&lines[at]).1);
        let galley = lay(ui, &lines[at]);
        ui.new_child(egui::UiBuilder::new().max_rect(row.shrink2(egui::vec2(INSET, 1.0))).id_salt((id, at))).add(egui::Label::new(galley));
    }
}

/// Why an approval is needed, which leads its detail on a line of its own, and what it is for.
pub(super) fn split_reason(detail: &str) -> (Option<&str>, &str) {
    match detail.split_once('\n') {
        Some((reason, rest)) if reason.starts_with(crate::claude::NEEDS_APPROVAL) => (Some(reason), rest),
        _ => (None, detail),
    }
}

pub(super) fn working_step(summary: &str) -> String {
    let (tool, argument) = summary.split_once(' ').unwrap_or((summary, ""));
    let verb = match tool {
        "Read" | "NotebookRead" => "Reading",
        "Write" => "Writing",
        "Edit" | "MultiEdit" | "NotebookEdit" => "Editing",
        "Grep" | "Glob" | "Search" | "ToolSearch" | "WebSearch" => "Searching",
        "WebFetch" => "Fetching",
        "$" | "Bash" => "Running",
        "" => return "Working".into(),
        "Preparing" => return summary.into(),
        _ => return format!("Calling {summary}"),
    };
    if argument.is_empty() { verb.into() } else { format!("{verb} {argument}") }
}

pub(super) fn elapsed(secs: u64) -> String {
    if secs < 60 { format!("{secs}s") } else { format!("{}m {:02}s", secs / 60, secs % 60) }
}

pub(super) fn running_time<'a>(ui: &Ui, button: egui::Button<'a>, time: String, open: bool) -> egui::Button<'a> {
    let align = if open { egui::Align2::RIGHT_TOP } else { egui::Align2::RIGHT_CENTER };
    button.right_text(RichText::new(time).size(13.0).color(p().running).atom_align(align)).min_size(egui::vec2(ui.available_width(), 0.0))
}

const LIVE_LINES: usize = 3;
const LIVE_LINE: f32 = 19.0;
const LIVE_EVERY: f64 = 0.25;
pub(super) const UNDER_ROW: f32 = 40.0;

pub(super) fn live_output(ui: &mut Ui, item: &Item) {
    if !item.running.is_some_and(|running| running.output) {
        return;
    }
    let fresh = crate::compact::last_lines(&item.detail, LIVE_LINES);
    if fresh.is_empty() {
        return;
    }
    let id = ui.make_persistent_id(("live-output", &item.id));
    let now = ui.input(|i| i.time);
    let lines = match ui.data(|d| d.get_temp::<(f64, Vec<String>)>(id)) {
        Some((at, shown)) if shown != fresh && now - at < LIVE_EVERY => {
            ui.ctx().request_repaint_after(Duration::from_secs_f64(LIVE_EVERY - (now - at)));
            shown
        }
        Some((_, shown)) if shown == fresh => shown,
        _ => {
            ui.data_mut(|d| d.insert_temp(id, (now, fresh.clone())));
            fresh
        }
    };
    let (rect, response) = ui.allocate_exact_size(egui::vec2(ui.available_width(), LIVE_LINE * LIVE_LINES as f32 + 4.0), Sense::hover());
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Label, true, lines.join("\n")));
    for (row, line) in lines.iter().enumerate() {
        let mut job = egui::text::LayoutJob::simple_singleline(line.clone(), code_mono(12.5), p().faint);
        job.wrap = egui::text::TextWrapping::truncate_at_width((rect.width() - UNDER_ROW).max(0.0));
        let galley = ui.painter().layout_job(job);
        let top = rect.top() + 2.0 + LIVE_LINE * row as f32;
        ui.painter().galley(egui::pos2(rect.left() + UNDER_ROW, top + (LIVE_LINE - galley.size().y) / 2.0), galley, p().faint);
    }
}

/// One line for a folded run of tool rows, e.g. "Read 4 files, edited 2, ran 3 commands, 1 failed".
pub(super) fn activity_summary(provider: Provider, run: &[&Item]) -> String {
    let (mut read, mut searched, mut edited, mut ran, mut other, mut failed) = (0, 0, 0, 0, 0, 0);
    for item in run {
        match item.text.split(' ').next().unwrap_or("") {
            "Read" | "NotebookRead" => read += 1,
            "Grep" | "Glob" | "Search" | "ToolSearch" | "WebSearch" => searched += 1,
            "Write" | "Edit" | "MultiEdit" | "NotebookEdit" => edited += 1,
            "$" | "Bash" => ran += 1,
            _ => other += 1,
        }
        failed += usize::from(item.failed(provider));
    }
    let s = |n: usize| if n == 1 { "" } else { "s" };
    let parts = [
        (read, format!("read {read} file{}", s(read))),
        (searched, format!("searched {searched}")),
        (edited, format!("edited {edited}")),
        (ran, format!("ran {ran} command{}", s(ran))),
        (other, format!("used {other} other tool{}", s(other))),
        (failed, format!("{failed} failed")),
    ];
    let line = parts.into_iter().filter(|(n, _)| *n > 0).map(|(_, text)| text).collect::<Vec<_>>().join(", ");
    line[..1].to_uppercase() + &line[1..]
}

fn tool_result(provider: Provider, item: &Item) -> Option<(String, Option<Color32>, bool)> {
    if !item.done {
        return Some(("running".into(), Some(p().running), true));
    }
    if item.failed(provider) {
        return Some(("failed".into(), Some(p().bad), true));
    }
    let tool = item.text.split(' ').next().unwrap_or("");
    match tool {
        "Write" | "Edit" | "MultiEdit" | "NotebookEdit" if !item.diff.is_empty() => {
            let (mut add, mut del) = (0usize, 0usize);
            for line in item.diff.lines() {
                if line.starts_with('+') && !line.starts_with("+++") {
                    add += 1;
                } else if line.starts_with('-') && !line.starts_with("---") {
                    del += 1;
                }
            }
            if add == 0 && del == 0 {
                None
            } else if del == 0 {
                Some((format!("+{add}"), Some(p().added()), false))
            } else {
                Some((format!("+{add} −{del}"), Some(p().muted), false))
            }
        }
        "Grep" | "Glob" | "Search" | "WebSearch" if !item.detail.is_empty() && item.detail.len() <= 16_384 => {
            let hits = item.detail.lines().filter(|l| !l.trim().is_empty()).count();
            (hits > 0).then(|| (format!("{hits} hit{}", if hits == 1 { "" } else { "s" }), None, false))
        }
        "$" | "Bash" => {
            let cmd = item.text.to_lowercase();
            ["test", "check", "clippy", "build", "lint", "pytest", "vitest", "jest"]
                .iter()
                .any(|w| cmd.contains(w))
                .then(|| ("passed".into(), Some(p().good), true))
        }
        _ => None,
    }
}

/// The header chip for a measured goal: last value, best value and iteration count.
fn goal_chip(g: &crate::state::Goal, measuring: bool) -> String {
    let best = g.history.iter().copied().reduce(|a, b| if (b > a) == g.max { b } else { a });
    match (g.history.last(), best) {
        _ if measuring => "◎ measuring…".into(),
        (Some(last), Some(best)) => format!("◎ {last} · best {best} · {}/{}", g.history.len(), crate::core::GOAL_ITERATIONS),
        _ => "◎ goal set".into(),
    }
}

pub(super) fn usage_row(ui: &mut Ui, name: &str, value: &str) -> (egui::Rect, egui::Response) {
    let (rect, response) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 20.0), Sense::hover());
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Label, true, format!("{name} {value}")));
    let y = rect.center().y;
    ui.painter().text(egui::pos2(rect.left(), y), egui::Align2::LEFT_CENTER, name, mono(12.0), p().faint);
    ui.painter().text(egui::pos2(rect.right(), y), egui::Align2::RIGHT_CENTER, value, mono(12.0), p().text);
    let bar = egui::Rect::from_min_max(egui::pos2(rect.left() + 68.0, y - 2.0), egui::pos2(rect.right() - 96.0, y + 2.0));
    (bar, response)
}

pub(super) fn plan_rows(ui: &mut Ui, limits: Vec<(String, Option<f64>, Option<i64>)>, used: bool) {
    let now = crate::core::unix_now();
    for (window, remaining, reset) in limits {
        let value = remaining.map_or_else(|| "Unknown".to_string(), |n| limit_words(n, used));
        let (bar, response) = usage_row(ui, plan_label(&window), &value);
        if let Some(remaining) = remaining {
            plan_bar(ui, bar, remaining, used);
            if let Some(even) = even_pace_left(&window, reset, now) {
                let x = bar.left() + bar.width() * (limit_fill(even, used) / 100.0) as f32;
                ui.painter().vline(x, bar.center().y - 5.0..=bar.center().y + 5.0, Stroke::new(1.0, p().text));
            }
        }
        if let Some(at) = reset {
            response.on_hover_text(format!("Resets {}. The mark is where an even pace would be.", clock(at)));
        }
    }
}

pub(crate) fn even_pace_left(window: &str, reset: Option<i64>, now: i64) -> Option<f64> {
    let length = match window {
        "5h" => 5 * 3600,
        "Monthly credits" | "Monthly premium requests" => {
            let end = reset?;
            let previous = end.checked_sub(1)?;
            let mut tm = unsafe { std::mem::zeroed::<libc::tm>() };
            if unsafe { libc::gmtime_r(&previous, &mut tm) }.is_null() { return None; }
            i64::from(tm.tm_mday) * 86_400
        }
        w if w.starts_with("7d") || w.starts_with("seven day") => 7 * 86_400,
        _ => return None,
    };
    let left = reset? - now;
    (left > 0).then(|| 100.0 * left.min(length) as f64 / length as f64)
}

pub(super) fn markdown(ui: &mut Ui, cache: &mut egui_commonmark::CommonMarkCache, id: &str, text: &str, ink: Color32, hovered: bool) {
    markdown_asking(ui, cache, id, text, ink, hovered, Asks::default());
}

pub(super) fn markdown_ticking(ui: &mut Ui, cache: &mut egui_commonmark::CommonMarkCache, id: &str, text: &str, ink: Color32, hovered: bool, tick: Option<&mut Option<usize>>) {
    markdown_asking(ui, cache, id, text, ink, hovered, Asks { tick, ..Default::default() });
}

pub(super) fn markdown_typed(ui: &mut Ui, cache: &mut egui_commonmark::CommonMarkCache, id: &str, text: &str, ink: Color32, hovered: bool) {
    markdown_asking(ui, cache, id, text, ink, hovered, Asks { typed: true, ..Default::default() });
}

fn markdown_asking(ui: &mut Ui, cache: &mut egui_commonmark::CommonMarkCache, id: &str, text: &str, ink: Color32, hovered: bool, asks: Asks<'_>) {
    let width = ui.available_width();
    ui.visuals_mut().widgets.inactive.fg_stroke.color = if hovered { p().faint } else { Color32::TRANSPARENT };
    // Markdown rows must be text height, or list bullets sit above their line.
    let body_font = egui::TextStyle::Body.resolve(ui.style());
    ui.spacing_mut().interact_size.y = ui.fonts_mut(|f| f.row_height(&body_font)).max(20.0);
    ui.spacing_mut().item_spacing.y = 12.0;
    ui.visuals_mut().widgets.noninteractive.fg_stroke.color = ink;
    ui.visuals_mut().widgets.noninteractive.bg_stroke = Stroke::new(1.0, p().line);
    ui.visuals_mut().code_bg_color = CHIP_MARK;
    // CommonMark centres its copy button at (right - icon_width / 2 - pad.x, top + 2 * pad.y): 8 pt inside the block corner.
    ui.spacing_mut().button_padding = egui::vec2(8.0, 3.5);
    let body = egui::TextStyle::Body.resolve(ui.style()).size;
    let heading = if body < 14.0 { body + 1.5 } else { 18.0 };
    ui.style_mut().text_styles.insert(egui::TextStyle::Heading, medium(heading));
    ui.style_mut().text_styles.insert(egui::TextStyle::Monospace, prose_code(body - 2.0));
    let chips = ui.painter().add(egui::Shape::Noop);
    ui.push_id(id, |ui| markdown_content(ui, cache, text, (width - 32.0).max(0.0), asks));
    pad_code(ui, chips);
}

const CLAUDE_MARK: &str = "\u{f8a0}";
const CHIP_MARK: Color32 = Color32::from_black_alpha(1);

fn pad_code(ui: &Ui, slot: egui::layers::ShapeIdx) {
    let chips = ui.ctx().graphics(|layers| {
        layers.get(ui.layer_id()).map_or_else(Vec::new, |list| list.all_entries().skip(slot.0 + 1).flat_map(code_chips).collect())
    });
    ui.painter().set(slot, egui::Shape::Vec(chips));
}

fn code_chips(clipped: &egui::epaint::ClippedShape) -> Vec<egui::Shape> {
    let egui::Shape::Text(text) = &clipped.shape else { return Vec::new() };
    if text.fallback_color == p().link {
        return text.galley.rows.iter().filter_map(|row| {
            let words = row.glyphs.iter().skip_while(|glyph| glyph.chr == ' ' || ('\u{e000}'..='\u{f8ff}').contains(&glyph.chr));
            let area = words.fold(egui::Rect::NOTHING, |area, glyph| area.union(glyph.logical_rect()));
            let area = area.translate(text.pos.to_vec2() + row.pos.to_vec2()).intersect(clipped.clip_rect);
            area.is_positive().then(|| egui::Shape::hline(area.x_range(), area.bottom() - 1.5, Stroke::new(1.0, p().faint)))
        }).collect();
    }
    if !text.galley.job.sections.iter().all(|section| section.format.background == CHIP_MARK) {
        return Vec::new();
    }
    let mut chips = Vec::new();
    for row in &text.galley.rows {
        let area = row.glyphs.iter().fold(egui::Rect::NOTHING, |area, glyph| area.union(glyph.logical_rect()));
        let area = area.translate(text.pos.to_vec2() + row.pos.to_vec2()).expand2(egui::vec2(3.5, -2.0)).intersect(clipped.clip_rect);
        if area.is_positive() {
            chips.push(egui::Shape::rect_filled(area, 4.0, p().text.gamma_multiply(0.1)));
        }
    }
    chips
}

fn link_icon(url: &str) -> Option<RichText> {
    let (glyph, color) = match link_site(url)? {
        Site::GitHub => (icon::GITHUB_LOGO, p().text),
        Site::Claude => (CLAUDE_MARK, provider_color(Provider::Claude)),
        Site::Web => (icon::GLOBE, p().muted),
    };
    Some(RichText::new(glyph).family(egui::FontFamily::Name("icons".into())).color(color))
}

#[derive(Debug, PartialEq)]
enum Site {
    GitHub,
    Claude,
    Web,
}

fn link_site(url: &str) -> Option<Site> {
    let (scheme, rest) = url.split_once("://")?;
    if !scheme.eq_ignore_ascii_case("https") && !scheme.eq_ignore_ascii_case("http") {
        return None;
    }
    let host = rest.split(['/', '?', '#']).next().unwrap_or_default().to_ascii_lowercase();
    Some(match host.as_str() {
        "github.com" => Site::GitHub,
        "claude.ai" | "claude.com" => Site::Claude,
        _ if !host.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-') => Site::Web,
        _ if host.ends_with(".github.com") => Site::GitHub,
        _ if host.ends_with(".claude.com") => Site::Claude,
        _ => Site::Web,
    })
}

fn address_end(text: &str) -> usize {
    let mut open = vec![];
    let end = text.char_indices().find(|&(at, c)| match c {
        '(' => {
            open.push(at);
            false
        }
        ')' => open.pop().is_none(),
        _ => c.is_whitespace() || "[]<>\"'".contains(c),
    });
    let end = end.map_or(text.len(), |(at, _)| at);
    open.first().copied().unwrap_or(end)
}

fn github_links(text: &str) -> std::borrow::Cow<'_, str> {
    const HOST: &str = "https://github.com/";
    let next = |text: &str| [text.find("https://"), text.find("http://")].into_iter().flatten().min();
    if next(text).is_none() {
        return text.into();
    }
    let mut out = String::with_capacity(text.len() + 64);
    for (index, part) in text.split('`').enumerate() {
        if index > 0 {
            out.push('`');
        }
        if index % 2 == 1 {
            out.push_str(part);
            continue;
        }
        let mut rest = part;
        while let Some(at) = next(rest) {
            out.push_str(&rest[..at]);
            let tail = &rest[at..];
            let url = tail[..address_end(tail)].trim_end_matches(['.', ',', ';', ':', '!', '?', '*', '_']);
            rest = &tail[url.len()..];
            let named = out.ends_with("](") || out.ends_with('[') || out.ends_with(|c: char| c.is_alphanumeric() || "=\"'".contains(c));
            let site = url.split_once("://").is_some_and(|(_, host)| host.starts_with(|c: char| c.is_alphanumeric()));
            let mut path = url.strip_prefix(HOST).unwrap_or_default().split(['/', '#']);
            let (owner, repo, kind) = (path.next(), path.next(), path.next());
            let number = path.next().filter(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()));
            if keeps_its_url(&out) {
                out.push_str(url);
                continue;
            }
            let (Some(owner), Some(repo), Some("pull" | "issues"), Some(number)) = (owner, repo, kind, number) else {
                let line = &out[out.rfind('\n').map_or(0, |at| at + 1)..];
                let label = line.rfind('[').is_some_and(|open| !line[open..].contains(']')) && rest.lines().next().is_some_and(|rest| rest.contains("]("));
                let bare = site && !named && !label && !out.ends_with('<');
                out.push_str(&if bare { format!("<{url}>") } else { url.to_owned() });
                continue;
            };
            if named {
                out.push_str(url);
            } else {
                if out.ends_with('<') && rest.starts_with('>') {
                    out.pop();
                    rest = &rest[1..];
                }
                out.push_str(&format!("[{owner}/{repo}#{number}]({url})"));
            }
        }
        out.push_str(rest);
    }
    out.into()
}

fn keeps_its_url(before: &str) -> bool {
    let line = &before[before.rfind('\n').map_or(0, |at| at + 1)..];
    let definition = line.trim_start().starts_with('[') && line.trim_end_matches([' ', '<']).ends_with("]:");
    let indented = line.starts_with("    ") || line.starts_with('\t');
    definition || indented || before.contains("~~~") && before.lines().filter(|line| line.trim_start().starts_with("~~~")).count() % 2 == 1
}

fn task_line(line: &str) -> bool {
    ["[ ] ", "[x] ", "[X] "].iter().any(|marker| line.starts_with(marker))
}

fn is_markdown(text: &str) -> bool {
    text.contains("**")
        || text.contains("~~~")
        || text.contains('`')
        || text.lines().any(|line| {
            let line = line.trim_start();
            let numbered = line.trim_start_matches(|c: char| c.is_ascii_digit());
            ["- ", "* ", "+ ", "> ", "# ", "## ", "### ", "|"].iter().any(|mark| line.starts_with(mark))
                || task_line(line)
                || (numbered.len() < line.len() && (numbered.starts_with(". ") || numbered.starts_with(") ")))
        })
}

pub(crate) fn code_fence(line: &str, fence: &mut Option<(u8, usize)>) -> bool {
    let trimmed = line.trim_start_matches(' ');
    let indent = line.len() - trimmed.len();
    let marker = trimmed.as_bytes().first().copied().unwrap_or_default();
    let run = trimmed.bytes().take_while(|&b| b == marker).count();
    if let Some((open, count)) = *fence {
        if indent < 4 && marker == open && run >= count && trimmed[run..].trim().is_empty() {
            *fence = None;
        }
        return true;
    }
    if indent < 4 && matches!(marker, b'`' | b'~') && run >= 3 && (marker == b'~' || !trimmed[run..].contains('`')) {
        *fence = Some((marker, run));
        return true;
    }
    false
}

pub(super) fn hard_breaks(text: &str) -> String {
    let mut fence = None;
    let lines: Vec<String> = text
        .lines()
        .map(|line| {
            if code_fence(line, &mut fence) || line.trim().is_empty() {
                line.to_string()
            } else if task_line(line) {
                format!("- {line}  ")
            } else {
                format!("{line}  ")
            }
        })
        .collect();
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn model_switches_are_distinguished_from_other_notices() {
        for notice in [
            "Continuing with Claude",
            "Continuing with Codex",
            "Continuing with Antigravity",
            "Claude hit its usage limit, so this task moved to AGY",
        ] {
            assert!(model_switch_notice(notice), "{notice}");
        }
        for notice in ["Continuing with more context", "Codex hit its usage limit", "Stopped"] {
            assert!(!model_switch_notice(notice), "{notice}");
        }
        let mut thread: Thread = serde_json::from_value(serde_json::json!({
            "id": "failed", "project": "project", "title": "Failed task", "provider": "claude", "model": "sonnet", "status": "Failed",
        })).unwrap();
        thread.items = vec![
            Item::new(Kind::Notice, "Provider disconnected"),
            Item::new(Kind::Notice, "Continuing with Codex"),
        ];
        let _ = egui::Context::default().run_ui(Default::default(), |ui| {
            assert_eq!(composer::shown_failure(ui, &thread).map(|i| i.text.as_str()), Some("Provider disconnected"));
        });
    }

    #[test]
    fn empty_captain_starter_prefills_the_draft_without_sending() {
        let dir = crate::core::tests::TestDir::new();
        let store = crate::store::Store::open(dir.0.clone());
        let lock = store.lock().unwrap();
        let mut app = App::new(Core::new(store, || {}), lock, Default::default());
        let captain = Captain { name: "Leo".into(), role: "Chief".into(), job: "Keep projects moving.".into(), sprite: "leo".into(), ..Default::default() };
        let id = app.core.new_captain("", Provider::Claude, "default", None, captain);
        {
            let state = app.core.lock();
            let thread = state.thread(&id).unwrap();
            crate::skills::seed(&thread_dir(&state, thread), thread.provider, &[]);
        }
        app.open_thread(String::new(), id.clone());
        app.draft = "Focus on recent changes.".into();
        let ctx = egui::Context::default();
        crate::theme::install(&ctx);
        let frame = |app: &mut App, events| {
            let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(900.0, 600.0));
            ctx.run_ui(egui::RawInput { screen_rect: Some(screen), events, ..Default::default() }, |ui| {
                egui::CentralPanel::default().show(ui, |ui| app.main(ui, false));
            })
        };
        frame(&mut app, vec![]);
        let output = frame(&mut app, vec![]);
        let locate = |label| output.shapes.iter().find_map(|s| match &s.shape {
            egui::Shape::Text(t) if t.galley.text() == label => Some(t.galley.rect.translate(t.pos.to_vec2()).center()),
            _ => None,
        }).unwrap_or_else(|| panic!("missing {label}"));
        locate("Chief · Keep projects moving.");
        let pos = locate("Catch me up");
        assert!(pos.x < locate("What needs me").x);
        assert!(locate("What needs me").x < locate("Split up a task").x);
        frame(&mut app, vec![egui::Event::PointerMoved(pos)]);
        for pressed in [true, false] {
            frame(&mut app, vec![egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() }]);
        }
        assert_eq!(app.draft, "Catch me up on what changed across my projects.\n\nFocus on recent changes.");
        frame(&mut app, vec![]);
        assert!(ctx.memory(|m| m.has_focus(composer::draft_id().with(&id))));
        let state = app.core.lock();
        let thread = state.thread(&id).unwrap();
        assert_eq!(thread.status, Status::Idle);
        assert!(thread.items.is_empty());
    }

    #[test]
    fn only_a_sites_exact_host_gets_its_mark() {
        for url in ["https://github.com/o/r", "HTTPS://GitHub.com", "http://docs.github.com/en?x=1"] {
            assert_eq!(link_site(url), Some(Site::GitHub), "{url}");
        }
        for url in ["https://claude.ai/public/artifacts/1", "https://claude.com", "https://docs.claude.com/#a"] {
            assert_eq!(link_site(url), Some(Site::Claude), "{url}");
        }
        for url in [
            "https://github.com.evil.io/o/r",
            "https://github.com@evil.io",
            "https://evil.io\\@github.com",
            "https://evil.io\\.github.com",
            "https://evil.io%2f.github.com",
            "https://evilgithub.com",
            "https://someone.github.io",
            "https://x.claude.ai",
            "http://localhost:3000",
        ] {
            assert_eq!(link_site(url), Some(Site::Web), "{url}");
        }
        for url in ["src/main.rs", "mailto:a@github.com", "#part", "file://github.com/a", ""] {
            assert_eq!(link_site(url), None, "{url}");
        }
    }

    #[test]
    fn replies_keep_one_item_per_line() {
        let ctx = egui::Context::default();
        crate::theme::install(&ctx);
        let mut cache = egui_commonmark::CommonMarkCache::default();
        let output = ctx.run_ui(Default::default(), |ui| markdown(ui, &mut cache, "reply", "one\ntwo", p().text, false));
        let mut shapes: Vec<&egui::Shape> = output.shapes.iter().map(|s| &s.shape).collect();
        let mut at = HashMap::new();
        while let Some(shape) = shapes.pop() {
            match shape {
                egui::Shape::Vec(more) => shapes.extend(more),
                egui::Shape::Text(text) => {
                    at.insert(text.galley.text().trim().to_string(), text.visual_bounding_rect());
                }
                _ => {}
            }
        }
        assert!(at["two"].top() >= at["one"].bottom(), "{at:?}");
    }

    #[test]
    fn replies_mark_links_but_not_code_or_pictures() {
        let shown = |text: &str| {
            let ctx = egui::Context::default();
            crate::theme::install(&ctx);
            let mut cache = egui_commonmark::CommonMarkCache::default();
            let mut found = String::new();
            for _ in 0..2 {
                let output = ctx.run_ui(Default::default(), |ui| markdown(ui, &mut cache, "reply", text, p().text, false));
                found.clear();
                let mut shapes: Vec<&egui::Shape> = output.shapes.iter().map(|s| &s.shape).collect();
                while let Some(shape) = shapes.pop() {
                    match shape {
                        egui::Shape::Vec(more) => shapes.extend(more),
                        egui::Shape::Text(text) => found.push_str(text.galley.text()),
                        _ => {}
                    }
                }
            }
            [CLAUDE_MARK, icon::GITHUB_LOGO, icon::GLOBE].map(|mark| found.matches(mark).count())
        };
        assert_eq!(shown("[a](https://claude.ai/x) [b](https://github.com/o/r) [c][1]\n\n[1]: https://example.com"), [1, 1, 1]);
        assert_eq!(shown("`[a](https://claude.ai/x)` [b](src/a.rs)\n\n```\n[c](https://github.com/o)\n```"), [0, 0, 0]);
    }

    #[test]
    fn github_pull_links_get_short_names_and_code_is_left_alone() {
        let url = "https://github.com/o/r/pull/19";
        assert_eq!(github_links(&format!("See {url}.")), format!("See [o/r#19]({url})."));
        assert_eq!(github_links(&format!("<{url}>")), format!("[o/r#19]({url})"));
        assert_eq!(github_links(&format!("[the fix]({url})")), format!("[the fix]({url})"));
        assert_eq!(github_links(&format!("[{url}]({url})")), format!("[{url}]({url})"));
        assert_eq!(github_links("Open https://example.com/a?b=1&c=(2), or http://localhost:3000."), "Open <https://example.com/a?b=1&c=(2)>, or <http://localhost:3000>.");
        assert_eq!(github_links("(see https://a.org/Rust_(language)) or https://a.org/x(y z"), "(see <https://a.org/Rust_(language)>) or <https://a.org/x>(y z");
        assert_eq!(github_links("**https://github.com/o/r/tree/main**"), "**<https://github.com/o/r/tree/main>**");
        for same in [
            "`https://github.com/o/r/pull/19`",
            "[docs](https://example.com) and [https://example.com](https://example.com)",
            "[see https://example.com for more](https://example.com)",
            "<https://example.com> and <a href=\"https://example.com\">",
            "https:// is a scheme",
            "plain text",
            "[1]: https://github.com/o/r/pull/19",
            "    curl https://github.com/o/r/pull/19",
            "~~~\nhttps://github.com/o/r/pull/19\n~~~",
        ] {
            assert_eq!(github_links(same), same);
        }
    }

    #[test]
    fn even_pace_follows_the_time_left_in_a_window() {
        assert_eq!(even_pace_left("5h", Some(9_000), 0), Some(50.0));
        assert_eq!(even_pace_left("7d", Some(604_800), 0), Some(100.0));
        assert_eq!(even_pace_left("5h", Some(-1), 0), None);
        assert_eq!(even_pace_left("plan", Some(60), 0), None);
        assert_eq!(even_pace_left("5h", Some(30 * 86_400), 0), Some(100.0));
    }

    #[test]
    fn typed_markdown_is_detected_and_keeps_its_line_breaks() {
        for text in ["[x] checked", "[ ] pending", "1) one", "- [ ] ship it", "1. one", "## Plan", "run `ls`", "**now**"] {
            assert!(is_markdown(text), "{text}");
        }
        for text in ["fix the dock icon", "/review -v", "2024 was fine", "<div>"] {
            assert!(!is_markdown(text), "{text}");
        }
        assert_eq!(hard_breaks("[x] done\n~~~\n[ ] raw\n~~~"), "- [x] done  \n~~~\n[ ] raw\n~~~");
        assert_eq!(hard_breaks("a\nb\n\n```\nc\n```"), "a  \nb  \n\n```\nc\n```");
    }

    #[test]
    fn formulas_stand_alone_and_prices_stay_text() {
        let split = |text: &str| -> Vec<(bool, String)> {
            markdown_blocks(text, true).iter().map(|block| match block {
                MarkdownBlock::Code("math", source, closed) => (*closed, source.to_string()),
                MarkdownBlock::Code(_, source, _) => (false, format!("code:{source}")),
                MarkdownBlock::Text(text) => (false, format!("text:{}", text.trim())),
                MarkdownBlock::Table(_) => (false, "table".into()),
            }).collect()
        };
        let own = |text: &str| (false, format!("text:{text}"));
        let formula = |text: &str| (true, text.to_string());
        assert_eq!(split("Rank:\n$$\nS = \\frac{v}{m}\n$$\nwhere"), [own("Rank:"), formula("S = \\frac{v}{m}"), own("where")]);
        assert_eq!(split("$$x$$\n\\[y\\]"), [formula("x"), formula("y")]);
        assert_eq!(split("\\[\na \\\\\nb\n\\]"), [formula("a \\\\\nb")]);
        assert_eq!(split("$$\nx ="), [(false, "x =".to_string())]);
        assert_eq!(split("```\n$$\nx\n$$\n```"), [(false, "code:$$\nx\n$$".to_string())]);
        for text in ["It costs $5 and $10", "Set $HOME", "$$x$$ is the score", "$$\n\nx\n$$", "$$$ a lot", "\\[1\\] Smith", "$$"] {
            assert_eq!(split(text), [own(text)], "{text}");
        }
        assert!(matches!(markdown_blocks("$$x$$", false).as_slice(), [MarkdownBlock::Text("$$x$$")]));
    }

    #[test]
    fn short_table_columns_keep_their_width_and_long_ones_share_the_rest() {
        assert_eq!(fit_columns(&[80.0, 120.0], 600.0), [80.0, 120.0]);
        assert_eq!(fit_columns(&[80.0, 900.0, 700.0], 600.0), [80.0, 260.0, 260.0]);
        assert!(fit_columns(&[400.0; 10], 300.0).iter().all(|&width| width == TABLE_MIN));
        assert_eq!(bare_cell("**Bold** `code` and [a link](https://example.com/a)"), "Bold code and a link");
        assert_eq!(bare_cell("](["), "]([");
    }

    #[test]
    fn splits_pipe_tables_without_splitting_fenced_code() {
        let code = "Intro\n\n````md\n```\n| fake |\n| --- |\n````\n\n";
        let first = "| **Name** | `Value` |\n| :--- | ---: |\n| a\\|b | [link](https://example.com) |\n";
        let second = "| Only |\n| --- |\nText row\n";
        let text = format!("{code}{first}\nBetween\n\n{second}\nAfter");
        let blocks = markdown_blocks(&text, true);
        let [MarkdownBlock::Text(before), MarkdownBlock::Code(_, body, true), MarkdownBlock::Table(first), MarkdownBlock::Text(between),
            MarkdownBlock::Table(second), MarkdownBlock::Text(after)] = blocks.as_slice() else {
            panic!("expected alternating text and tables");
        };
        assert_eq!(before.trim(), "Intro");
        assert_eq!(*body, "```\n| fake |\n| --- |");
        assert_eq!(first[0], ["**Name**", "`Value`"]);
        assert_eq!(first[1], [r"a\|b", "[link](https://example.com)"]);
        assert_eq!(between.trim(), "Between");
        assert_eq!(second[0], ["Only"]);
        assert_eq!(second[1], ["Text row"]);
        assert_eq!(after.trim(), "After");
        assert!(matches!(markdown_blocks("| A | B |\n| --- |", true).as_slice(), [MarkdownBlock::Text(_)]));
    }

    #[test]
    fn command_block_has_one_copy_action_and_copies_only_the_command() {
        let ctx = egui::Context::default();
        crate::theme::install(&ctx);
        let command = "git push -u origin fix/chat-agent-overlay";
        let text = format!("```sh\n{command}\n```");
        let dir = crate::core::tests::TestDir::new();
        let store = crate::store::Store::open(dir.0.clone());
        let lock = store.lock().unwrap();
        let mut app = App::new(Core::new(store, || {}), lock, Default::default());
        let project = app.core.open_project(&dir.0.to_string_lossy());
        let id = app.core.new_thread(&project, Provider::Claude, "default", None);
        let mut thread = app.core.lock().thread(&id).unwrap().clone();
        thread.items.push(Item::new(Kind::Assistant, text));
        let mut frame = |events| {
            let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(380.0, 180.0));
            ctx.run_ui(egui::RawInput { screen_rect: Some(screen), events, ..Default::default() }, |ui| {
                egui::CentralPanel::default().show(ui, |ui| app.transcript(ui, &thread));
            })
        };
        frame(vec![]);
        let output = frame(vec![egui::Event::PointerMoved(egui::pos2(40.0, 24.0))]);
        let labels = |needle: &str| output.shapes.iter().filter_map(|s| match &s.shape {
            egui::Shape::Text(t) if t.galley.text() == needle => Some(t.galley.rect.translate(t.pos.to_vec2())),
            _ => None,
        }).collect::<Vec<_>>();
        assert!(labels("🗐").is_empty());
        let mut buttons = labels(icon::COPY);
        assert_eq!(buttons.len(), 2, "one for the code, one for the reply");
        buttons.retain(|button| button.left() > labels(command)[0].right());
        assert_eq!(buttons.len(), 1);
        let pos = buttons[0].center();
        frame(vec![egui::Event::PointerMoved(pos)]);
        let click = |pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
        frame(vec![click(true)]);
        let copied = frame(vec![click(false)]);
        assert!(copied.platform_output.commands.iter().any(|c| matches!(c, egui::OutputCommand::CopyText(t) if t == command)));
    }

    #[test]
    fn lineage_overlay_and_markdown_preview_work_without_scrolling() {
        let dir = crate::core::tests::TestDir::new();
        let store = crate::store::Store::open(dir.0.clone());
        let lock = store.lock().unwrap();
        let mut app = App::new(Core::new(store, || {}), lock, Default::default());
        let project = app.core.open_project(&dir.0.to_string_lossy());
        let lead = app.core.new_thread(&project, Provider::Claude, "default", None);
        let child = app.core.new_thread(&project, Provider::Claude, "default", Some(&lead));
        app.core.edit(&child, |t| t.title = "Check rendering".into());
        app.open_thread(project, lead);
        app.draft = "- [x] Preview task".into();
        let ctx = egui::Context::default();
        crate::theme::install(&ctx);
        let mut frame = |width, events| {
            let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(width, 760.0));
            let input = egui::RawInput { screen_rect: Some(screen), events, ..Default::default() };
            ctx.run_ui(input, |ui| {
                egui::CentralPanel::default().show(ui, |ui| app.main(ui, false));
            })
        };
        let locate = |output: &egui::FullOutput, label: &str| {
            output.shapes.iter().find_map(|s| match &s.shape {
                egui::Shape::Text(t) if t.galley.text() == label => {
                    let rect = t.galley.rect.translate(t.pos.to_vec2());
                    assert!(s.clip_rect.expand(1.0).contains_rect(rect), "{label}");
                    Some(rect.center())
                }
                _ => None,
            }).unwrap_or_else(|| panic!("missing {label}"))
        };
        for _ in 0..3 {
            frame(1340.0, vec![]);
        }
        let wide = frame(1340.0, vec![]);
        locate(&wide, "Default");
        frame(380.0, vec![]);
        let narrow = frame(380.0, vec![]);
        assert!(locate(&narrow, "Default").x < locate(&narrow, icon::ARROW_UP).x);
        for (width, button, expected) in [
            (1340.0, icon::DOTS_THREE, "Agents"),
            (1340.0, "Agents", "Previous agents"),
            (1340.0, "Previous agents", "Check rendering"),
            (1340.0, icon::EYE, "Preview task"),
            (1340.0, icon::PENCIL_SIMPLE, "- [x] Preview task"),
        ] {
            frame(width, vec![]);
            let pos = locate(&frame(width, vec![]), button);
            frame(width, vec![egui::Event::PointerMoved(pos)]);
            for pressed in [true, false] {
                frame(width, vec![egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() }]);
            }
            frame(width, vec![]);
            locate(&frame(width, vec![]), expected);
        }
        for button in [icon::DOTS_THREE, "Agents"] {
            frame(640.0, vec![]);
            let pos = locate(&frame(640.0, vec![]), button);
            frame(640.0, vec![egui::Event::PointerMoved(pos)]);
            for pressed in [true, false] {
                frame(640.0, vec![egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() }]);
            }
        }
        frame(640.0, vec![]);
        locate(&frame(640.0, vec![]), "Check rendering");
    }

    #[test]
    fn long_command_keeps_the_following_message_and_attachment_visible() {
        let dir = crate::core::tests::TestDir::new();
        let store = crate::store::Store::open(dir.0.clone());
        let lock = store.lock().unwrap();
        let mut app = App::new(Core::new(store, || {}), lock, Default::default());
        let project = app.core.open_project(&dir.0.to_string_lossy());
        let id = app.core.new_thread(&project, Provider::Claude, "default", None);
        let mut thread = app.core.lock().thread(&id).unwrap().clone();
        let command = format!("$ {}", "long-argument ".repeat(42));
        thread.items.push(Item::new(Kind::Tool, command.clone()));
        let mut message = Item::new(Kind::User, "Please include the attached image.");
        message.attachments.push(dir.0.join("attachment.png").to_string_lossy().into_owned());
        let text = message.text.clone();
        thread.items.push(message);

        let ctx = egui::Context::default();
        crate::theme::install(&ctx);
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(940.0, 480.0))),
            ..Default::default()
        };
        let output = ctx.run_ui(input, |ui| {
            egui::CentralPanel::default().show(ui, |ui| column(ui, |ui| app.transcript(ui, &thread)));
        });
        for (label, elided) in [(&command[2..], true), (text.as_str(), false), (icon::IMAGE, false)] {
            let (shape, clip) = output.shapes.iter().find_map(|shape| match &shape.shape {
                egui::Shape::Text(text) if text.galley.text() == label => Some((text, shape.clip_rect)),
                _ => None,
            }).expect("command, message and attachment icon should be drawn");
            assert_eq!(shape.galley.elided, elided);
            assert!(clip.expand(1.0).contains_rect(shape.galley.rect.translate(shape.pos.to_vec2())));
        }

        app.details = true;
        let output = ctx.run_ui(egui::RawInput::default(), |ui| {
            ui.set_width(320.0);
            app.tool_row(ui, thread.provider, &thread.items[0], true, None, None);
        });
        assert!(output.shapes.iter().any(|shape| matches!(&shape.shape,
            egui::Shape::Text(t) if t.galley.text() == &command[2..] && !t.galley.elided
                && t.galley.rows.len() > 1 && t.galley.rect.width() <= 320.0)));
    }

    #[test]
    fn manual_tool_toggles_survive_changing_the_default() {
        let dir = crate::core::tests::TestDir::new();
        let store = crate::store::Store::open(dir.0.clone());
        let lock = store.lock().unwrap();
        let mut app = App::new(Core::new(store, || {}), lock, Default::default());
        assert!(!app.tool_open("tool:a") && !app.tool_open("tool:b"));
        assert!(app.toggle_tool("tool:a", true));
        app.tools_open = true;
        assert!(app.tool_open("tool:a") && app.tool_open("tool:b"));
        assert!(!app.toggle_tool("tool:b", true));
        app.tools_open = false;
        assert!(app.tool_open("tool:a") && !app.tool_open("tool:b"));
    }

    #[test]
    fn hidden_tool_activity_leaves_replies_and_problems() {
        let dir = crate::core::tests::TestDir::new();
        let store = crate::store::Store::open(dir.0.clone());
        let lock = store.lock().unwrap();
        let mut app = App::new(Core::new(store, || {}), lock, Default::default());
        let project = app.core.open_project(&dir.0.to_string_lossy());
        let id = app.core.new_thread(&project, Provider::Claude, "default", None);
        let tool = |name: &str, detail: &str| Item { detail: detail.into(), ..Item::new(Kind::Tool, format!("$ {name}")) };
        app.core.edit(&id, |t| t.items = vec![
            Item::new(Kind::User, "go"),
            tool("quiet-step", "ok"),
            Item::new(Kind::Assistant, "Half way."),
            tool("broken-step", "[tool failed]\nExit code 1"),
            Item::new(Kind::Assistant, "All done."),
        ]);
        let thread = app.core.lock().thread(&id).unwrap().clone();
        let ctx = egui::Context::default();
        crate::theme::install(&ctx);
        let seen = |app: &mut App| {
            let out = ctx.run_ui(Default::default(), |ui| app.transcript(ui, &thread));
            let text: String = out.shapes.iter().filter_map(|s| if let egui::Shape::Text(t) = &s.shape { Some(t.galley.text().to_string() + "\n") } else { None }).collect();
            ["quiet-step", "broken-step", "Half way.", "All done."].map(|part| text.contains(part))
        };
        assert_eq!(seen(&mut app), [true; 4]);
        app.tools_hidden = true;
        assert_eq!(seen(&mut app), [false, true, true, true]);
        app.details = true;
        assert_eq!(seen(&mut app), [true; 4]);
    }

    #[test]
    fn closed_tool_groups_stay_closed_after_visiting_another_thread() {
        let dir = crate::core::tests::TestDir::new();
        let store = crate::store::Store::open(dir.0.clone());
        let lock = store.lock().unwrap();
        let mut app = App::new(Core::new(store, || {}), lock, Default::default());
        let project = app.core.open_project(&dir.0.to_string_lossy());
        let ids = [(); 2].map(|_| app.core.new_thread(&project, Provider::Claude, "default", None));
        let threads = ids.map(|id| app.core.lock().thread(&id).unwrap().clone());
        let ctx = egui::Context::default();
        crate::theme::install(&ctx);
        app.toggle_tool("failed-group", true);
        assert!(!app.toggle_tool("failed-group", true));
        for thread in [&threads[0], &threads[1], &threads[0]] {
            let _ = ctx.run_ui(Default::default(), |ui| app.transcript(ui, thread));
        }
        assert_eq!(app.tool_toggles.get("failed-group"), Some(&false));
    }

    #[test]
    fn failed_tool_folds_start_closed_and_opened_ones_survive_a_restart() {
        let dir = crate::core::tests::TestDir::new();
        let launch = || {
            let store = crate::store::Store::open(dir.0.clone());
            let lock = store.lock().unwrap();
            App::new(Core::new(store, || {}), lock, Default::default())
        };
        let run: Vec<Item> = ["one", "two", "three"]
            .iter()
            .map(|name| {
                let mut item = Item::new(Kind::Tool, format!("$ {name}"));
                item.detail = "[tool failed]\nExit code 1".into();
                item.done = true;
                item
            })
            .collect();
        assert!(run[0].failed(Provider::Claude));
        let group = format!("tools:{}", run[0].id);
        let row = format!("tool:{}", run[0].id);
        let drawn = |app: &mut App| {
            let project = app.core.open_project(&dir.0.to_string_lossy());
            let id = app.core.new_thread(&project, Provider::Claude, "default", None);
            app.core.edit(&id, |t| t.items = run.clone());
            let thread = app.core.lock().thread(&id).unwrap().clone();
            let ctx = egui::Context::default();
            crate::theme::install(&ctx);
            let output = ctx.run_ui(Default::default(), |ui| app.transcript(ui, &thread));
            output.shapes.iter().any(|s| matches!(&s.shape, egui::Shape::Text(t) if t.galley.text() == "two"))
        };
        let mut app = launch();
        assert!(!drawn(&mut app));
        assert!(app.toggle_tool(&group, true));
        drop(app);
        let mut app = launch();
        assert!(app.tool_open(&group) && !app.tool_open(&row));
        assert!(drawn(&mut app));
        app.toggle_details();
        app.toggle_details();
        assert!(app.tool_open(&group));
        assert!(!app.toggle_tool(&group, true));
        drop(app);
        assert!(!launch().tool_open(&group));
    }

    #[test]
    fn a_slow_command_shows_its_time_and_last_lines_until_it_ends() {
        let dir = crate::core::tests::TestDir::new();
        let store = crate::store::Store::open(dir.0.clone());
        let lock = store.lock().unwrap();
        let mut app = App::new(Core::new(store, || {}), lock, Default::default());
        let project = app.core.open_project(&dir.0.to_string_lossy());
        let id = app.core.new_thread(&project, Provider::Codex, "default", None);
        let mut thread = app.core.lock().thread(&id).unwrap().clone();
        thread.status = Status::Running;
        let step = |secs: u64, output: bool| {
            let mut item = Item::new(Kind::Tool, "$ npm run rank");
            item.done = false;
            let since = Instant::now().checked_sub(Duration::from_secs(secs)).unwrap();
            item.running = Some(crate::state::Running { since, output });
            item.detail = "one\ntwo\nthree\nfour\n".into();
            item
        };
        let ctx = egui::Context::default();
        crate::theme::install(&ctx);
        let mut shown = |thread: &Thread| {
            let output = ctx.run_ui(Default::default(), |ui| app.transcript(ui, thread));
            let texts = |needle: &str| output.shapes.iter().any(|s| matches!(&s.shape, egui::Shape::Text(t) if t.galley.text() == needle));
            ["1m 12s", "one", "two", "three", "four"].map(texts)
        };
        thread.items = vec![step(72, true)];
        assert_eq!(shown(&thread), [true, false, true, true, true]);
        thread.items = vec![step(72, false)];
        assert_eq!(shown(&thread), [true, false, false, false, false]);
        thread.items = vec![step(0, true)];
        assert_eq!(shown(&thread), [false; 5]);
        thread.items = vec![Item::new(Kind::Tool, "Read a.rs"), Item::new(Kind::Tool, "Read b.rs"), step(72, true)];
        assert_eq!(shown(&thread), [true, false, true, true, true], "shown under a folded group");
        thread.items[2].done = true;
        assert_eq!(shown(&thread), [false; 5]);
    }

    #[test]
    fn expanded_diff_reveals_lines_after_the_preview() {
        let dir = crate::core::tests::TestDir::new();
        let store = crate::store::Store::open(dir.0.clone());
        let lock = store.lock().unwrap();
        let mut app = App::new(Core::new(store, || {}), lock, Default::default());
        app.details = true;
        let mut tool = Item::new(Kind::Tool, "Edit lib.rs");
        tool.diff = "+line\n".repeat(120) + "+last";
        let ctx = egui::Context::default();
        crate::theme::install(&ctx);
        for expected in [false, true, false] {
            let output = ctx.run_ui(Default::default(), |ui| app.tool_row(ui, Provider::Claude, &tool, true, None, None));
            assert_eq!(output.shapes.iter().any(|s| matches!(&s.shape, egui::Shape::Text(t) if t.galley.text() == "+last")), expected);
            app.toggle_expanded(&format!("tool-diff:{}", tool.id), true);
        }
    }

    #[test]
    #[ignore]
    fn benchmark_transcript_frames() {
        let dir = crate::core::tests::TestDir::new();
        let store = crate::store::Store::open(dir.0.clone());
        let lock = store.lock().unwrap();
        let mut app = App::new(Core::new(store, || {}), lock, Default::default());
        let project = app.core.open_project(&dir.0.to_string_lossy());
        let id = app.core.new_thread(&project, Provider::Claude, "default", None);
        let mut thread = app.core.lock().thread(&id).unwrap().clone();
        let ctx = egui::Context::default();
        crate::theme::install(&ctx);
        let code: String = (0..60).map(|n| format!("    let value_{n} = compute(\"item {n}\", {n} * 2); // step\n")).collect();
        let long = format!("## Result\n\nThe **parser** now handles `quoted` fields.\n\n- one\n- two\n- three\n\n```rust\nfn main() {{\n{code}}}\n```\n\nRun the tests.");
        for (count, reply) in [(100, "Review the **changes** and run the tests."), (3000, "Review the **changes** and run the tests."), (100, long.as_str())] {
            thread.items = (0..count).map(|_| Item::new(Kind::Assistant, reply)).collect();
            let mut samples = Vec::new();
            for i in 0..55 {
                let input = egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(760.0, 600.0))),
                    ..Default::default()
                };
                let start = std::time::Instant::now();
                let output = ctx.run_ui(input, |ui| {
                    egui::ScrollArea::vertical().stick_to_bottom(true).show(ui, |ui| app.transcript(ui, &thread));
                });
                let elapsed = start.elapsed().as_micros();
                if i >= 5 {
                    assert!(output.shapes.iter().any(|s| matches!(s.shape, egui::Shape::Text(_))));
                    samples.push(elapsed);
                }
            }
            samples.sort_unstable();
            eprintln!("{count} messages of {} bytes: median {} us p95 {} us", reply.len(), samples[24], samples[47]);
        }
    }

    #[test]
    #[ignore]
    fn benchmark_mixed_scroll() {
        for live in [false, true] {
            let dir = crate::core::tests::TestDir::new();
            let store = crate::store::Store::open(dir.0.clone());
            let lock = store.lock().unwrap();
            let mut app = App::new(Core::new(store, || {}), lock, Default::default());
            let project = app.core.open_project(&dir.0.to_string_lossy());
            let id = app.core.new_thread(&project, Provider::Claude, "default", None);
            let image = concat!(env!("CARGO_MANIFEST_DIR"), "/assets/icon-180.png");
            let prose = "The **parser** now handles `quoted` fields and preserves spaces between words. See [the source](https://example.com/source).\n\n".repeat(5);
            app.details = true;
            app.core.edit(&id, |t| {
                for n in 0..300 {
                    t.items.push(Item::new(Kind::User, format!("Review change {n}")));
                    t.items.push(Item::new(Kind::Tool, "$ cargo test"));
                    let mut edit = Item::new(Kind::Tool, "Edit lib.rs");
                    edit.diff = "-let old = 1;\n+let new = 2;\n".repeat(4);
                    t.items.push(edit);
                    let code: String = (0..24).map(|k| format!("    let value_{k} = compute(\"item {n}\", {k} * 2);\n")).collect();
                    let reply = format!("## Result {n}\n\n{prose}https://github.com/example/repo/pull/{n}\n\n```rust\nfn main() {{\n{code}}}\n```\n\n![image]({image})\n\nDone {n}.");
                    t.items.push(Item::new(Kind::Assistant, reply));
                }
                for item in &mut t.items {
                    item.done = true;
                }
                if live {
                    t.status = Status::Running;
                    t.items.last_mut().unwrap().done = false;
                }
            });
            app.open_thread(project, id.clone());
            let ctx = egui::Context::default();
            crate::theme::install(&ctx);
            let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(840.0, 760.0));
            let mut samples = Vec::new();
            let mut passes = 0;
            let mut seen = HashMap::new();
            for i in 0..330 {
                if live {
                    app.core.lock().thread_mut(&id).unwrap().items.last_mut().unwrap().text.push_str(" more");
                }
                let mut events = vec![egui::Event::PointerMoved(screen.center())];
                if i >= 30 {
                    events.push(egui::Event::MouseWheel {
                        unit: egui::MouseWheelUnit::Point,
                        delta: egui::vec2(0.0, 36.0),
                        phase: egui::TouchPhase::Move,
                        modifiers: egui::Modifiers::NONE,
                    });
                }
                let input = egui::RawInput { time: Some(i as f64 / 60.0), screen_rect: Some(screen), events, ..Default::default() };
                let start = std::time::Instant::now();
                let output = ctx.run_ui(input, |ui| {
                    passes += usize::from(i >= 30);
                    egui::CentralPanel::default().show(ui, |ui| app.main(ui, false));
                });
                if i >= 30 {
                    samples.push(start.elapsed().as_micros());
                    for shape in &output.shapes {
                        if let egui::Shape::Text(t) = &shape.shape
                            && t.galley.text().starts_with("Review change ")
                            && let Some(previous) = seen.insert(t.galley.text().to_owned(), t.pos.y)
                        {
                            let moved = t.pos.y - previous;
                            assert!((-0.5..=90.0).contains(&moved), "frame {i} moved {moved} points");
                        }
                    }
                }
            }
            samples.sort_unstable();
            let slow = samples.iter().filter(|&&n| n >= 8000).count();
            eprintln!(
                "live={live} {passes} passes, {} prompts, median {} us p95 {} p99 {} max {} >=8ms {slow}",
                seen.len(), samples[149], samples[284], samples[296], samples[299]
            );
            assert!(seen.len() >= 4);
            assert!(passes <= 301, "repeated scroll layouts: {passes}");
        }
    }

    #[test]
    fn scrolling_a_long_chat_never_moves_backwards() {
        let dir = crate::core::tests::TestDir::new();
        let store = crate::store::Store::open(dir.0.clone());
        let lock = store.lock().unwrap();
        let mut app = App::new(Core::new(store, || {}), lock, Default::default());
        let project = app.core.open_project(&dir.0.to_string_lossy());
        let id = app.core.new_thread(&project, Provider::Claude, "default", None);
        app.core.edit(&id, |t| {
            for n in 0..60 {
                t.items.push(Item::new(Kind::User, format!("ask {n}")));
                let body = "A line of the reply that fills some space.\n\n".repeat(1 + n * 7 % 11);
                t.items.push(Item::new(Kind::Assistant, format!("reply {n}\n\n{body}")));
                for k in 0..n % 4 {
                    let mut tool = Item::new(Kind::Tool, format!("$ cargo test part {k}"));
                    tool.done = true;
                    t.items.push(tool);
                }
            }
        });
        app.open_thread(project, id);
        let ctx = egui::Context::default();
        crate::theme::install(&ctx);
        let size = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(760.0, 600.0));
        let mut time = 0.0;
        let mut frame = |app: &mut App, events: Vec<egui::Event>| {
            time += 1.0 / 60.0;
            let input = egui::RawInput { time: Some(time), screen_rect: Some(size), events, ..Default::default() };
            let output = ctx.run_ui(input, |ui| {
                egui::CentralPanel::default().show(ui, |ui| app.main(ui, false));
            });
            output.shapes.iter().filter_map(|s| match &s.shape {
                egui::Shape::Text(t) if t.galley.text().starts_with("reply ") || t.galley.text().starts_with("ask ") => {
                    Some((t.galley.text().lines().next().unwrap().to_string(), t.pos.y))
                }
                _ => None,
            }).collect::<std::collections::HashMap<_, _>>()
        };
        for _ in 0..30 {
            frame(&mut app, vec![]);
        }
        let mut before = frame(&mut app, vec![egui::Event::PointerMoved(egui::pos2(380.0, 250.0))]);
        let mut worst: Vec<(usize, String, f32)> = Vec::new();
        for step in 0..3000 {
            let events = vec![egui::Event::MouseWheel { unit: egui::MouseWheelUnit::Point, delta: egui::vec2(0.0, 30.0), phase: egui::TouchPhase::Move, modifiers: egui::Modifiers::NONE }];
            let after = frame(&mut app, events);
            for (text, y) in &after {
                if let Some(old) = before.get(text) {
                    let moved = y - old;
                    if !(-0.5..=90.0).contains(&moved) {
                        worst.push((step, text.clone(), moved));
                    }
                }
            }
            before = after;
            if before.contains_key("ask 0") {
                break;
            }
        }
        assert!(before.contains_key("ask 0"), "did not reach the top: {before:?}");
        for _ in 0..30 {
            before = frame(&mut app, vec![]);
        }
        for step in 0..3000 {
            let events = vec![egui::Event::MouseWheel { unit: egui::MouseWheelUnit::Point, delta: egui::vec2(0.0, -30.0), phase: egui::TouchPhase::Move, modifiers: egui::Modifiers::NONE }];
            let after = frame(&mut app, events);
            for (text, y) in &after {
                if let Some(old) = before.get(text) {
                    let moved = y - old;
                    if !(-90.0..=0.5).contains(&moved) {
                        worst.push((step, text.clone(), moved));
                    }
                }
            }
            before = after;
            if before.contains_key("reply 59") {
                break;
            }
        }
        assert!(worst.is_empty(), "{} jumps, first {:?}", worst.len(), &worst[..worst.len().min(8)]);
    }

    #[test]
    fn a_row_changing_height_just_after_leaving_the_bottom_does_not_move_the_view() {
        let dir = crate::core::tests::TestDir::new();
        let store = crate::store::Store::open(dir.0.clone());
        let lock = store.lock().unwrap();
        let mut app = App::new(Core::new(store, || {}), lock, Default::default());
        let project = app.core.open_project(&dir.0.to_string_lossy());
        let id = app.core.new_thread(&project, Provider::Claude, "default", None);
        app.core.edit(&id, |t| {
            t.items.push(Item::new(Kind::Assistant, "A long line of the reply.\n\n".repeat(30)));
            t.items.push(Item::new(Kind::Assistant, "A row above the view.\n\n".repeat(6)));
            t.items.push(Item::new(Kind::Assistant, format!("{}The last line.", "A long line of the reply.\n\n".repeat(14))));
        });
        app.open_thread(project, id.clone());
        let ctx = egui::Context::default();
        crate::theme::install(&ctx);
        let size = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(760.0, 600.0));
        let mut time = 0.0;
        let mut frame = |app: &mut App, events: Vec<egui::Event>| {
            time += 1.0 / 60.0;
            let input = egui::RawInput { time: Some(time), screen_rect: Some(size), events, ..Default::default() };
            let output = ctx.run_ui(input, |ui| {
                egui::CentralPanel::default().show(ui, |ui| app.main(ui, false));
            });
            output.shapes.iter().find_map(|s| match &s.shape {
                egui::Shape::Text(t) if t.galley.text() == "The last line." => Some(t.pos.y),
                _ => None,
            })
        };
        for _ in 0..30 {
            frame(&mut app, vec![]);
        }
        let wheel = |y| egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: egui::vec2(0.0, y),
            phase: egui::TouchPhase::Move,
            modifiers: egui::Modifiers::NONE,
        };
        let start = frame(&mut app, vec![egui::Event::PointerMoved(egui::pos2(380.0, 570.0))]).unwrap();
        assert_eq!(frame(&mut app, vec![wheel(6.0)]), Some(start));
        frame(&mut app, vec![egui::Event::PointerMoved(egui::pos2(380.0, 250.0))]);
        assert_eq!(frame(&mut app, vec![wheel(-4.0)]), Some(start));
        let moved = frame(&mut app, vec![wheel(6.0)]).unwrap();
        assert!((moved - start - 6.0).abs() <= 0.5, "input frame moved {} points", moved - start);
        let reversed = frame(&mut app, vec![wheel(-3.0)]).unwrap();
        assert!((reversed - start - 3.0).abs() <= 0.5);
        assert_eq!(frame(&mut app, vec![]), Some(reversed));
        frame(&mut app, vec![wheel(7.0)]);
        let mut before = None;
        for _ in 0..30 {
            before = frame(&mut app, vec![]);
        }
        app.core.edit(&id, |t| t.items[1].text = "A row above the view.".into());
        for step in 0..5 {
            let after = frame(&mut app, vec![]);
            assert!((after.unwrap() - before.unwrap()).abs() <= 0.5, "step {step}: moved from {before:?} to {after:?}");
        }
    }

    #[test]
    fn prompt_steps_walk_between_your_messages() {
        let dir = crate::core::tests::TestDir::new();
        let store = crate::store::Store::open(dir.0.clone());
        let lock = store.lock().unwrap();
        let mut app = App::new(Core::new(store, || {}), lock, Default::default());
        let project = app.core.open_project(&dir.0.to_string_lossy());
        let id = app.core.new_thread(&project, Provider::Claude, "default", None);
        let reply = "A long reply line.\n\n".repeat(40);
        app.core.edit(&id, |t| {
            for n in 0..3 {
                t.items.push(Item::new(Kind::User, format!("ask {n}")));
                t.items.push(Item::new(Kind::Assistant, reply.clone()));
            }
        });
        let asks: Vec<String> = app.core.lock().thread(&id).unwrap().items.iter().filter(|i| i.kind == Kind::User).map(|i| i.id.clone()).collect();
        app.open_thread(project, id);
        let ctx = egui::Context::default();
        crate::theme::install(&ctx);
        let mut time = 0.0;
        let mut step = |app: &mut App, back: Option<bool>, frames: usize, wait: f64| {
            time += wait;
            app.prompt_step = back;
            let mut latest_offered = false;
            for _ in 0..frames {
                time += 1.0 / 60.0;
                let input = egui::RawInput { time: Some(time), screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(760.0, 600.0))), ..Default::default() };
                let output = ctx.run_ui(input, |ui| {
                    egui::CentralPanel::default().show(ui, |ui| app.main(ui, false));
                });
                latest_offered = output.shapes.iter().any(|s| matches!(&s.shape, egui::Shape::Text(t) if t.galley.text() == "Jump to latest"));
            }
            let hit = ctx.data(|d| d.get_temp::<(String, f64)>(egui::Id::new(FIND_HIT))).map(|(id, _)| id);
            (hit, latest_offered)
        };
        assert_eq!(step(&mut app, None, 40, 0.0), (None, false));
        for wait in [2.0, 0.0] {
            assert_eq!(step(&mut app, Some(true), 40, wait).0.as_ref(), Some(&asks[2]));
            assert_eq!(step(&mut app, Some(true), 40, wait).0.as_ref(), Some(&asks[1]));
            assert_eq!(step(&mut app, Some(true), 40, wait).0.as_ref(), Some(&asks[0]));
            assert_eq!(step(&mut app, Some(false), 40, wait).0.as_ref(), Some(&asks[1]));
            assert_eq!(step(&mut app, Some(false), 40, wait).0.as_ref(), Some(&asks[2]));
            assert_eq!(step(&mut app, Some(false), 40, 2.0), (None, false), "past the last one is the very bottom");
        }
        step(&mut app, Some(true), 1, 2.0);
        assert_eq!(step(&mut app, Some(true), 1, 0.0).0.as_ref(), Some(&asks[1]), "a second press before the scroll settles still advances");
    }

    #[test]
    fn a_chat_found_by_its_words_opens_on_that_message() {
        let dir = crate::core::tests::TestDir::new();
        let store = crate::store::Store::open(dir.0.clone());
        let lock = store.lock().unwrap();
        let mut app = App::new(Core::new(store, || {}), lock, Default::default());
        let project = app.core.open_project(&dir.0.to_string_lossy());
        let id = app.core.new_thread(&project, Provider::Claude, "default", None);
        app.core.edit(&id, |t| {
            for n in 0..30 {
                t.items.push(Item::new(Kind::Assistant, if n == 4 || n == 9 { "a zebra".to_string() } else { "words\n\n".repeat(20) }));
            }
        });
        let wanted = app.core.lock().thread(&id).unwrap().items[9].id.clone();
        let ctx = egui::Context::default();
        crate::theme::install(&ctx);
        let frames = |app: &mut App, from: u32| {
            for n in from..from + 60 {
                let input = egui::RawInput { time: Some(f64::from(n) / 60.0), screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(760.0, 600.0))), ..Default::default() };
                let _ = ctx.run_ui(input, |ui| {
                    egui::CentralPanel::default().show(ui, |ui| app.main(ui, false));
                });
            }
        };
        let landed = |app: &App| {
            let find = app.find.as_ref().unwrap();
            (find.query.clone(), find.at, find.wanted.clone(), ctx.data(|d| d.get_temp::<(String, f64)>(egui::Id::new(FIND_HIT))).map(|(id, _)| id))
        };
        app.open_thread(project, id.clone());
        app.find_next = Some((id.clone(), "zebra".into(), wanted.clone()));
        frames(&mut app, 0);
        assert_eq!(landed(&app), ("zebra".into(), 1, None, Some(wanted)));
        app.find_next = Some((id, "zebra".into(), "rewound".into()));
        frames(&mut app, 60);
        assert_eq!(landed(&app).1, 0);
        assert!(landed(&app).2.is_none());
    }

    #[test]
    fn rewinding_takes_two_clicks_and_hands_the_message_back() {
        let dir = crate::core::tests::TestDir::new();
        let store = crate::store::Store::open(dir.0.clone());
        let lock = store.lock().unwrap();
        let mut app = App::new(Core::new(store, || {}), lock, Default::default());
        let project = app.core.open_project(&dir.0.to_string_lossy());
        let id = app.core.new_thread(&project, Provider::Claude, "default", None);
        app.core.edit(&id, |t| {
            t.items.push(Item::new(Kind::User, "try the other way"));
            t.items.push(Item::new(Kind::Assistant, "done"));
        });
        app.open_thread(project, id.clone());
        let ctx = egui::Context::default();
        crate::theme::install(&ctx);
        let mut time = 0.0;
        let mut frame = |app: &mut App, events| {
            time += 0.1;
            let input = egui::RawInput { time: Some(time), events, screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(760.0, 600.0))), ..Default::default() };
            let _ = ctx.run_ui(input, |ui| {
                egui::CentralPanel::default().show(ui, |ui| app.main(ui, false));
            });
        };
        let click = |pos, pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
        for _ in 0..3 {
            frame(&mut app, vec![]);
        }
        let message = app.core.lock().thread(&id).unwrap().items[0].id.clone();
        let count = |app: &App| app.core.lock().thread(&id).unwrap().items.len();
        for (spot, left) in [("rewind", 2), ("confirm-rewind", 1)] {
            for y in (40..300).step_by(6) {
                frame(&mut app, vec![egui::Event::PointerMoved(egui::pos2(600.0, y as f32))]);
                if app.hot.contains_key(spot) {
                    break;
                }
            }
            let pos = app.hot.get(spot).unwrap_or_else(|| panic!("no {spot} for {message}")).center();
            frame(&mut app, vec![egui::Event::PointerMoved(pos)]);
            for _ in 0..if spot == "confirm-rewind" { 6 } else { 0 } {
                frame(&mut app, vec![]);
            }
            frame(&mut app, vec![click(pos, true)]);
            frame(&mut app, vec![click(pos, false)]);
            frame(&mut app, vec![]);
            assert_eq!(count(&app), left, "after {spot}");
        }
        assert_eq!(app.draft, "try the other way");
    }

    #[test]
    fn the_reply_that_closes_a_turn_offers_copy_quote_and_fork() {
        let dir = crate::core::tests::TestDir::new();
        let store = crate::store::Store::open(dir.0.clone());
        let lock = store.lock().unwrap();
        let mut app = App::new(Core::new(store, || {}), lock, Default::default());
        let project = app.core.open_project(&dir.0.to_string_lossy());
        let id = app.core.new_thread(&project, Provider::Claude, "default", None);
        let mut thread = app.core.lock().thread(&id).unwrap().clone();
        for (kind, text) in [(Kind::User, "one"), (Kind::Assistant, "looking"), (Kind::Assistant, "first answer"), (Kind::User, "two"), (Kind::Assistant, "second answer")] {
            thread.items.push(Item::new(kind, text));
        }
        let ids: Vec<String> = thread.items.iter().map(|i| i.id.clone()).collect();
        assert_eq!(last_replies(&thread.items, false), [ids[4].as_str(), ids[2].as_str()]);
        assert_eq!(last_replies(&thread.items, true), [ids[2].as_str()]);
        let ctx = egui::Context::default();
        crate::theme::install(&ctx);
        let frame = |app: &mut App, events| {
            let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(600.0, 600.0));
            ctx.run_ui(egui::RawInput { screen_rect: Some(screen), events, ..Default::default() }, |ui| {
                egui::CentralPanel::default().show(ui, |ui| app.transcript(ui, &thread));
            })
        };
        frame(&mut app, vec![]);
        let output = frame(&mut app, vec![]);
        let quotes: Vec<egui::Pos2> = output.shapes.iter().filter_map(|s| match &s.shape {
            egui::Shape::Text(t) if t.galley.text() == icon::QUOTES => Some(t.galley.rect.translate(t.pos.to_vec2()).center()),
            _ => None,
        }).collect();
        assert_eq!(quotes.len(), 1, "older rows wait for the pointer");
        frame(&mut app, vec![egui::Event::PointerMoved(quotes[0])]);
        for pressed in [true, false] {
            frame(&mut app, vec![egui::Event::PointerButton { pos: quotes[0], button: egui::PointerButton::Primary, pressed, modifiers: Default::default() }]);
        }
        assert_eq!(app.pastes.values().collect::<Vec<_>>(), ["> second answer"]);
    }

    #[test]
    fn a_quote_keeps_the_first_lines_and_says_when_it_stops() {
        assert_eq!(quoted("  one\ntwo\n"), "> one\n> two");
        let long = quoted(&"line\n".repeat(30));
        assert_eq!(long.lines().count(), QUOTE_LINES + 1);
        assert!(long.ends_with("> …"));
    }

    #[test]
    fn selection_bar_captures_text_without_overwriting_clipboard_and_dismisses() {
        let dir = crate::core::tests::TestDir::new();
        let store = crate::store::Store::open(dir.0.clone());
        let lock = store.lock().unwrap();
        let mut app = App::new(Core::new(store, || {}), lock, Default::default());
        let project = app.core.open_project(&dir.0.to_string_lossy());
        let id = app.core.new_thread(&project, Provider::Claude, "default", None);
        app.core.edit(&id, |t| {
            t.items.push(Item::new(Kind::Assistant, "Alpha beta gamma delta"));
        });
        app.open_thread(project.clone(), id.clone());
        let ctx = egui::Context::default();
        crate::theme::install(&ctx);
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(880.0, 700.0));
        let mut run = |events| {
            ctx.run_ui(egui::RawInput { screen_rect: Some(screen), events, ..Default::default() }, |ui| {
                selection::install(&ctx);
                let t = app.core.lock().thread(&id).unwrap().clone();
                egui::CentralPanel::default().show(ui, |ui| app.transcript(ui, &t));
                app.selection_bar_ui(&ctx);
            })
        };
        let out = run(vec![]);
        let text_rect = out.shapes.iter().find_map(|s| match &s.shape {
            egui::Shape::Text(t) if t.galley.text().contains("Alpha") => Some(t.galley.rect.translate(t.pos.to_vec2())),
            _ => None,
        }).unwrap();
        let start = egui::pos2(text_rect.left() + 2.0, text_rect.center().y);
        let end = egui::pos2(text_rect.right() - 2.0, text_rect.center().y);
        let btn = |pos, pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
        run(vec![egui::Event::PointerMoved(start), btn(start, true)]);
        run(vec![egui::Event::PointerMoved(end)]);
        run(vec![btn(end, false)]);
        let probe_out = run(vec![]);
        assert!(
            !probe_out.platform_output.commands.iter().any(|c| matches!(c, egui::OutputCommand::CopyText(_))),
            "selection probe must not emit CopyText"
        );
        run(vec![]);
        let bar = app.selection_bar.as_ref().expect("selection bar should open");
        assert!(bar.text.contains("Alpha"));
        assert!(app.hot.contains_key("selection-cite"));
        assert!(app.hot.contains_key("selection-side-chat"));

        let mut run = |events| {
            ctx.run_ui(egui::RawInput { screen_rect: Some(screen), events, ..Default::default() }, |ui| {
                let t = app.core.lock().thread(&id).unwrap().clone();
                egui::CentralPanel::default().show(ui, |ui| app.transcript(ui, &t));
                app.selection_bar_ui(&ctx);
            })
        };
        run(vec![]);
        let cite = app.hot["selection-cite"].center();
        let mut run = |events| {
            ctx.run_ui(egui::RawInput { screen_rect: Some(screen), events, ..Default::default() }, |ui| {
                let t = app.core.lock().thread(&id).unwrap().clone();
                egui::CentralPanel::default().show(ui, |ui| app.transcript(ui, &t));
                app.selection_bar_ui(&ctx);
            })
        };
        run(vec![egui::Event::PointerMoved(cite), btn(cite, true)]);
        run(vec![btn(cite, false)]);
        run(vec![]);
        run(vec![]);
        assert!(app.selection_bar.is_none(), "the bar's own button must not arm another probe");
        assert!(app.draft.starts_with(egui_phosphor::regular::QUOTES));

        let mut run = |events| {
            ctx.run_ui(egui::RawInput { screen_rect: Some(screen), events, ..Default::default() }, |ui| {
                let t = app.core.lock().thread(&id).unwrap().clone();
                egui::CentralPanel::default().show(ui, |ui| app.transcript(ui, &t));
                app.selection_bar_ui(&ctx);
            })
        };
        run(vec![egui::Event::Ime(egui::ImeEvent::Preedit { text: "ni".into(), active_range_chars: None })]);
        run(vec![egui::Event::PointerMoved(start), btn(start, true)]);
        run(vec![egui::Event::PointerMoved(end)]);
        run(vec![btn(end, false)]);
        run(vec![]);
        run(vec![]);
        run(vec![egui::Event::Ime(egui::ImeEvent::Commit("ni".into()))]);
        assert!(app.selection_bar.is_none(), "no probe while an input method is composing");

        let captain = app.core.new_captain("", Provider::Claude, "default", None, Captain { name: "Chief".into(), ..Default::default() });
        app.core.edit(&captain, |t| t.items.push(Item::new(Kind::Assistant, "Captain note text")));
        app.thread = Some(captain.clone());
        app.hot.clear();
        let mut run_cap = |events| {
            ctx.run_ui(egui::RawInput { screen_rect: Some(screen), events, ..Default::default() }, |ui| {
                let t = app.core.lock().thread(&captain).unwrap().clone();
                egui::CentralPanel::default().show(ui, |ui| app.transcript(ui, &t));
                app.selection_bar_ui(&ctx);
            })
        };
        let cap_out = run_cap(vec![]);
        let cap_rect = cap_out.shapes.iter().find_map(|s| match &s.shape {
            egui::Shape::Text(t) if t.galley.text().contains("Captain note") => Some(t.galley.rect.translate(t.pos.to_vec2())),
            _ => None,
        }).unwrap();
        let cap_start = egui::pos2(cap_rect.left() + 2.0, cap_rect.center().y);
        let cap_end = egui::pos2(cap_rect.right() - 2.0, cap_rect.center().y);
        run_cap(vec![egui::Event::PointerMoved(cap_start), btn(cap_start, true)]);
        run_cap(vec![egui::Event::PointerMoved(cap_end)]);
        run_cap(vec![btn(cap_end, false)]);
        run_cap(vec![]);
        run_cap(vec![]);
        assert!(app.hot.contains_key("selection-cite"));
        assert!(!app.hot.contains_key("selection-side-chat"));
    }

    #[test]
    fn side_chat_approvals_questions_and_sidebar_visibility() {
        let dir = crate::core::tests::TestDir::new();
        let store = crate::store::Store::open(dir.0.clone());
        let lock = store.lock().unwrap();
        let core = Core::new(store, || {});
        core.update(|st| st.settings.claude.enabled = false);
        let project = core.open_project(&dir.0.to_string_lossy());
        let source = core.new_thread(&project, Provider::Claude, "default", None);
        let side = core.open_side_chat(&source).unwrap();
        let mut app = App::new(core.clone(), lock, Default::default());
        app.open_thread(project, source.clone());
        app.editor.tab = changes::RightTab::SideChat;

        let approval = Item::new(Kind::Approval { request: "req-1".into(), answer: None }, "Run bash");
        core.edit(&side, |t| {
            t.status = Status::WaitingApproval;
            t.items.push(approval.clone());
        });

        let ctx = egui::Context::default();
        crate::theme::install(&ctx);
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(400.0, 700.0));
        app.hot.clear();
        let _ = ctx.run_ui(egui::RawInput { screen_rect: Some(screen), ..Default::default() }, |ui| {
            app.side_chat_content(ui);
        });
        assert!(app.hot.contains_key("allow"));
        assert!(!app.hot.contains_key("side-chat-add"));
        assert!(app.hot.contains_key("side-chat-trash"));
        assert!(!app.hot.contains_key("side-chat-close"));

        core.edit(&side, |t| {
            t.status = Status::Idle;
            t.items.push(Item::new(Kind::Assistant, "It does not cover escaped quotes."));
        });
        app.hot.clear();
        let _ = ctx.run_ui(egui::RawInput { screen_rect: Some(screen), ..Default::default() }, |ui| {
            app.side_chat_content(ui);
        });
        assert!(app.hot.contains_key("side-chat-add"));
        core.edit(&side, |t| t.status = Status::WaitingApproval);

        let q = Question { id: "q1".into(), question: "Pick one?".into(), options: vec![("yes".into(), String::new())], multi: false };
        let mut q_item = Item::new(Kind::Approval { request: "req-2".into(), answer: None }, QUESTION);
        q_item.detail = serde_json::to_string(&[q]).unwrap();
        core.edit(&side, |t| t.items.push(q_item));
        app.hot.clear();
        let _ = ctx.run_ui(egui::RawInput { screen_rect: Some(screen), ..Default::default() }, |ui| {
            app.side_chat_content(ui);
        });
        assert!(app.hot.contains_key("question-first"));
        assert!(app.hot.contains_key("question-send"));
        assert!(app.hot.contains_key("question-stop"), "Side chat has no Esc, so it keeps a Stop button");

        let st = core.lock();
        let source_t = st.thread(&source).unwrap();
        let side_t = st.thread(&side).unwrap();
        assert!(!source_t.is_side_chat() && side_t.is_side_chat());
    }

    #[test]
    fn transcript_wraps_prose_inside_the_visible_column() {
        let dir = crate::core::tests::TestDir::new();
        let store = crate::store::Store::open(dir.0.clone());
        let lock = store.lock().unwrap();
        let mut app = App::new(Core::new(store, || {}), lock, Default::default());
        let project = app.core.open_project(&dir.0.to_string_lossy());
        let id = app.core.new_thread(&project, Provider::Claude, "default", None);
        let mut thread = app.core.lock().thread(&id).unwrap().clone();
        let prose = "The assistant reply should wrap within the transcript, including when earlier content is wider than the available space.";
        thread.items.push(Item::new(Kind::Approval { request: "test".into(), answer: Some(true) }, "Run a long command ".repeat(12)));
        thread.items.push(Item::new(Kind::Assistant, prose));

        let ctx = egui::Context::default();
        crate::theme::install(&ctx);
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(360.0, 640.0))),
            ..Default::default()
        };
        let output = ctx.run_ui(input, |ui| {
            egui::CentralPanel::default().show(ui, |ui| {
                ui.horizontal(|ui| ui.label("Wide header ".repeat(48)));
                column(ui, |ui| app.transcript(ui, &thread));
            });
        });
        let (shape, clip) = output.shapes.iter().find_map(|shape| match &shape.shape {
            egui::Shape::Text(text) if text.galley.text() == prose => Some((text, shape.clip_rect)),
            _ => None,
        }).expect("assistant prose should be drawn");
        assert!(shape.galley.rows.len() > 1, "assistant prose should wrap");
        assert!(shape.pos.x + shape.galley.rect.right() <= clip.right() + 1.0);
    }

    #[test]
    fn activity_summary_counts() {
        let tool = |text: &str, detail: &str| {
            let mut item = Item::new(Kind::Tool, text);
            (item.done, item.detail) = (true, detail.into());
            item
        };
        let items = [tool("Read a", ""), tool("Read b", ""), tool("Edit c", ""), tool("$ ls", "[tool failed]\nno"), tool("leo.ping", "")];
        let run: Vec<&Item> = items.iter().collect();
        assert_eq!(activity_summary(Provider::Claude, &run), "Read 2 files, edited 1, ran 1 command, used 1 other tool, 1 failed");
        assert_eq!(activity_summary(Provider::Claude, &run[2..3]), "Edited 1");
    }

    #[test]
    fn goal_chip_text() {
        let mut g = crate::state::Goal { cmd: "bench".into(), max: false, target: None, objective: "x".into(), history: vec![], fails: 0 };
        assert_eq!(goal_chip(&g, false), "◎ goal set");
        assert_eq!(goal_chip(&g, true), "◎ measuring…");
        g.history = vec![5.0, 3.5, 4.0];
        assert_eq!(goal_chip(&g, false), "◎ 4 · best 3.5 · 3/10");
        g.max = true;
        assert_eq!(goal_chip(&g, false), "◎ 4 · best 5 · 3/10");
        assert_eq!(goal_chip(&g, true), "◎ measuring…");
    }

    #[test]
    fn home_summary_uses_number_words() {
        assert_eq!(home_summary(0, 0), "Nothing running.");
        assert_eq!(home_summary(2, 1), "Two agents running. One needs you.");
        assert_eq!(home_summary(12, 3), "12 agents running. Three need you.");
        assert_eq!(tool_path("Read /a/b.rs").as_deref(), Some("/a/b.rs"));
        assert_eq!(tool_path("$ ls /a"), None);
    }

    #[test]
    fn find_ignores_case_and_steps_with_wrap() {
        let texts = ["Fix the BUG twice: bug", "all good", "a bug again", ""];
        assert_eq!(find_matches(texts.into_iter(), "bug"), [(0, 0), (0, 1), (2, 0)]);
        assert_eq!(find_matches(texts.into_iter(), "BUG AG"), [(2, 0)]);
        assert!(find_matches(texts.into_iter(), "").is_empty());
        assert!(find_matches(texts.into_iter(), "zzz").is_empty());
        assert_eq!(find_ranges("🙂İ BUG bug", "bug"), [3..6, 7..10]);
        assert_eq!(find_ranges("İ", "\u{307}").first(), Some(&(0..1)));
        assert_eq!((find_step(0, 3, false), find_step(2, 3, false)), (1, 0));
        assert_eq!((find_step(0, 3, true), find_step(2, 3, true)), (2, 1));
        assert_eq!((find_step(5, 3, false), find_step(0, 0, false), find_step(0, 1, true)), (0, 0, 0));
    }

    #[test]
    fn skipped_rows_keep_their_height_when_new_rows_are_measured() {
        let mut rows = RowHeights::default();
        let skipped = |rows: &mut RowHeights| (0..300).map(|i| rows.estimate(&format!("old{i}"))).sum::<f32>();
        rows.measure("reply", 400.0);
        let before = skipped(&mut rows);
        // A short sent message and a long reply move the mean; the 300 rows skipped above the viewport must not move.
        rows.measure("sent", 40.0);
        rows.measure("reply2", 900.0);
        assert_eq!(skipped(&mut rows), before);
        assert_eq!(rows.estimate("reply"), 400.0);
        rows.measure("old7", 50.0);
        assert_eq!(rows.estimate("old7"), 50.0);
        assert!((rows.estimate("new") - 347.5).abs() < 0.01);
    }

    #[test]
    fn tool_failure_uses_the_final_command_exit_code() {
        let mut item = Item::new(Kind::Tool, "$ command");
        item.done = true;
        item.detail = "exit 1\nexit 0".into();
        assert!(!item.failed(Provider::Codex));
        item.detail = "command output\nexit 1".into();
        assert!(item.failed(Provider::Codex));
        assert!(!item.failed(Provider::Claude));
        item.detail.insert_str(0, "[tool failed]\n");
        assert!(item.failed(Provider::Claude));
    }

    #[test]
    fn overlap_includes_recent_and_busy_workers() {
        let worker = |id, status, last_active| -> Thread {
            serde_json::from_value(serde_json::json!({
                "id": id, "project": "p", "parent": "lead", "title": id,
                "provider": "codex", "model": "default", "status": status,
                "last_active": last_active, "touched_paths": ["a.rs"]
            })).unwrap()
        };
        let st = State {
            threads: vec![
                worker("busy", "Running", 0),
                worker("recent", "Idle", crate::core::unix_now()),
                worker("stale", "Idle", 0),
            ],
            ..Default::default()
        };
        let hits = overlaps(&st, "lead");
        assert_eq!(hits.len(), 1);
        assert_eq!((&*hits[0].a.0, &*hits[0].b.0), ("busy", "recent"));
        assert_eq!(hits[0].paths, ["a.rs"]);
    }

    #[test]
    fn a_new_thread_page_opens_at_its_top_in_a_short_window() {
        let dir = crate::core::tests::TestDir::new();
        let store = crate::store::Store::open(dir.0.clone());
        let lock = store.lock().unwrap();
        let core = Core::new(store, || {});
        core.update(|st| st.settings.claude.enabled = false);
        let project = core.open_project(&dir.0.to_string_lossy());
        let mut app = App::new(core, lock, Default::default());
        app.project = Some(project);
        let blank = app.core.new_thread(app.project.as_ref().unwrap(), Provider::Claude, "default", None);
        let forked = app.core.new_thread(app.project.as_ref().unwrap(), Provider::Claude, "default", None);
        app.core.update(|st| st.thread_mut(&forked).unwrap().inherited = Some("Requests so far".into()));
        for (thread, height, says) in [(None, 450.0, "What should we build"), (Some(blank), 330.0, ""), (Some(forked), 450.0, "What next?")] {
            app.thread = thread;
            app.sync_draft();
            let ctx = egui::Context::default();
            crate::theme::install(&ctx);
            let mut out = Default::default();
            for _ in 0..6 {
                app.focused = app.thread.as_ref().and_then(|id| app.core.lock().thread(id).cloned()).map(|t| (t.turn, t));
                let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(480.0, height))), ..Default::default() };
                out = ctx.run_ui(input, |ui| app.main(ui, false));
                out.textures_delta.clear();
            }
            let shows = |text: &str| out.shapes.iter().any(|s| matches!(&s.shape, egui::Shape::Text(t)
                if t.galley.text().starts_with(text) && s.clip_rect.contains_rect(t.visual_bounding_rect())));
            assert!(says.is_empty() || shows(says), "{says}");
            assert!(!shows("Jump to latest"));
        }
    }

    #[test]
    fn a_long_link_after_other_text_keeps_its_start_on_screen() {
        let ctx = egui::Context::default();
        crate::theme::install(&ctx);
        let link = "https://example.com/a/very/long/address/that/does/not/break/anywhere/in/the/middle/of/it?query=value";
        for text in [format!("Use `find_order` and check {link} first."), format!("Use `find_order` {link}"), format!("**Look** {link} and {link}")] {
            let mut cache = egui_commonmark::CommonMarkCache::default();
            let mut out = Default::default();
            for _ in 0..3 {
                let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(420.0, 600.0))), ..Default::default() };
                out = ctx.run_ui(input, |ui| {
                    Frame::new().inner_margin(20).show(ui, |ui| {
                        ui.set_width(380.0);
                        markdown(ui, &mut cache, "long", &text, p().text, false);
                    });
                });
                out.textures_delta.clear();
            }
            let glyphs: Vec<f32> = out.shapes.iter().filter_map(|s| match &s.shape {
                egui::Shape::Text(t) => Some(t),
                _ => None,
            }).flat_map(|t| t.galley.rows.iter().flat_map(|row| row.glyphs.iter().map(|g| t.pos.x + row.pos.x + g.pos.x)).collect::<Vec<_>>()).collect();
            assert!(!glyphs.is_empty());
            assert!(glyphs.iter().all(|x| (19.5..=400.5).contains(x)), "{text}: {:?}", glyphs.iter().copied().fold(f32::INFINITY, f32::min));
        }
    }

    #[test]
    fn side_chat_takes_pastes_and_stays_behind_its_source() {
        let dir = crate::core::tests::TestDir::new();
        let store = crate::store::Store::open(dir.0.clone());
        let lock = store.lock().unwrap();
        let core = Core::new(store, || {});
        core.update(|st| st.settings.claude.enabled = false);
        let project = core.open_project(&dir.0.to_string_lossy());
        let source = core.new_thread(&project, Provider::Claude, "default", None);
        let side = core.open_side_chat(&source).unwrap();
        let mut app = App::new(core.clone(), lock, Default::default());

        app.open_thread(project.clone(), side.clone());
        assert_eq!(app.thread.as_deref(), Some(source.as_str()), "a side chat never opens as a thread of its own");
        assert!(app.editor.tab == changes::RightTab::SideChat && app.show_changes);
        assert_eq!(app.side_chat_on_screen().as_deref(), Some(side.as_str()));
        assert!(app.showing(&side));
        app.editor.tab = changes::RightTab::Changes;
        assert!(app.side_chat_on_screen().is_none());

        core.edit(&side, |t| (t.status, t.turn) = (Status::WaitingApproval, 1));
        app.jump_waiting();
        assert_eq!(app.thread.as_deref(), Some(source.as_str()));
        assert!(app.editor.tab == changes::RightTab::SideChat);

        let ctx = egui::Context::default();
        crate::theme::install(&ctx);
        app.sync_draft();
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1200.0, 700.0));
        app.side_focus_composer = true;
        app.focus_composer = false;
        let run = |app: &mut App| {
            let _ = ctx.run_ui(egui::RawInput { screen_rect: Some(screen), ..Default::default() }, |ui| {
                egui::Panel::right("side").exact_size(420.0).show(ui, |ui| app.side_chat_content(ui));
                egui::CentralPanel::default().show(ui, |ui| app.composer(ui, None, false));
            });
        };
        core.edit(&side, |t| t.status = Status::Idle);
        run(&mut app);
        run(&mut app);
        let owner = format!("side:{source}");
        assert_eq!(ctx.data(|d| d.get_temp::<String>(composer::draft_id())), Some(owner.clone()), "paste goes where the cursor is");
        composer::paste_file(owner, dir.0.join("notes.txt"));
        run(&mut app);
        assert!(app.side_draft.contains("@notes.txt"), "{}", app.side_draft);
    }

    #[test]
    fn an_approval_reads_its_reason_apart_from_the_command() {
        let detail = format!("{}deletes files\nrm -rf a\nrm -rf b", crate::claude::NEEDS_APPROVAL);
        assert_eq!(split_reason(&detail), (Some("Needs approval because it deletes files"), "rm -rf a\nrm -rf b"));
        assert_eq!(split_reason("echo one\necho two"), (None, "echo one\necho two"));
    }

    #[test]
    fn transcript_skeleton_has_a_right_aligned_prompt_reply_and_tool_row() {
        let ctx = egui::Context::default();
        crate::theme::install(&ctx);
        ctx.all_styles_mut(|style| style.animation_time = 0.0);
        for width in [300.0, 720.0] {
            let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(width, 400.0))), ..Default::default() };
            let mut right = 0.0;
            let out = ctx.run_ui(input, |ui| {
                right = ui.max_rect().right();
                transcript_loading(ui, ui.id().with("transcript-loading"), true);
            });
            let bars: Vec<_> = out.shapes.iter().filter_map(|s| match &s.shape {
                egui::Shape::Rect(r) if r.fill == p().tint => Some(r.rect),
                _ => None,
            }).collect();
            assert_eq!(bars.len(), 8);
            assert!((bars[0].right() - right).abs() < 0.5);
            assert!(bars[0].left() > bars[1].left() && bars[0].bottom() < bars[1].top());
            assert!(bars[1].width() > bars[2].width() && bars[2].width() > bars[3].width());
            assert!(bars[3].bottom() < bars[4].top() && bars[5].left() > bars[4].right());
        }
    }

    #[test]
    fn tool_results_summarize_edits_searches_checks_and_failures() {
        let mut edit = Item::new(Kind::Tool, "Edit src/upload.rs");
        edit.done = true;
        edit.diff = "--- a/src/upload.rs\n+++ b/src/upload.rs\n+line 1\n+line 2\n".into();
        assert_eq!(tool_result(Provider::Claude, &edit), Some(("+2".into(), Some(p().good), false)));

        let mut search = Item::new(Kind::Tool, "Grep cancelled");
        search.done = true;
        search.detail = "a.rs:1\nb.rs:2\nc.rs:3\n".into();
        assert_eq!(tool_result(Provider::Claude, &search), Some(("3 hits".into(), None, false)));

        let mut run = Item::new(Kind::Tool, "$ cargo test upload");
        run.done = true;
        assert_eq!(tool_result(Provider::Claude, &run), Some(("passed".into(), Some(p().good), true)));

        run.detail = "[tool failed]\nboom".into();
        assert_eq!(tool_result(Provider::Claude, &run), Some(("failed".into(), Some(p().bad), true)));

        run.done = false;
        assert_eq!(tool_result(Provider::Claude, &run), Some(("running".into(), Some(p().running), true)));
    }

    #[test]
    fn pending_approval_docks_above_composer_and_answered_returns_to_transcript() {
        let dir = crate::core::tests::TestDir::new();
        let store = crate::store::Store::open(dir.0.clone());
        let lock = store.lock().unwrap();
        let mut app = App::new(Core::new(store, || {}), lock, Default::default());
        let project = app.core.open_project(&dir.0.to_string_lossy());
        let id = app.core.new_thread(&project, Provider::Claude, "default", None);
        let mut req = Item::new(Kind::Approval { request: "r1".into(), answer: None }, "Run a command");
        req.detail = "git status".into();
        let req_id = req.id.clone();
        app.core.edit(&id, |t| {
            t.status = Status::WaitingApproval;
            t.items.push(req);
        });
        app.open_thread(project, id.clone());
        let ctx = egui::Context::default();
        crate::theme::install(&ctx);
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(760.0, 600.0));
        let run = |app: &mut App| {
            ctx.run_ui(egui::RawInput { screen_rect: Some(screen), ..Default::default() }, |ui| {
                egui::CentralPanel::default().show(ui, |ui| app.main(ui, false));
            })
        };
        let out = run(&mut app);
        let titles: Vec<_> = out.shapes.iter().filter_map(|s| match &s.shape {
            egui::Shape::Text(t) if t.galley.text() == "Claude wants to run a command" => Some(t.galley.text().to_owned()),
            _ => None,
        }).collect();
        assert_eq!(titles, ["Claude wants to run a command"]);
        let command = out.shapes.iter().find_map(|s| match &s.shape {
            egui::Shape::Text(t) if t.galley.text() == "git status" => Some(t.galley.rect.translate(t.pos.to_vec2())),
            _ => None,
        }).expect("command is drawn in the approval");
        assert!(out.shapes.iter().any(|s| matches!(&s.shape, egui::Shape::Rect(r) if r.fill == p().code_bg && r.rect.contains_rect(command))));
        assert!(!out.shapes.iter().any(|s| matches!(&s.shape, egui::Shape::Text(t) if t.galley.text().contains("Waiting for your approval"))));

        app.core.edit(&id, |t| {
            t.status = Status::Idle;
            if let Some(item) = t.item_mut(&req_id) {
                item.kind = Kind::Approval { request: "r1".into(), answer: Some(true) };
            }
        });
        let out = run(&mut app);
        assert!(out.shapes.iter().any(|s| matches!(&s.shape, egui::Shape::Text(t) if t.galley.text() == "Allowed")));
    }

    #[test]
    fn a_workers_request_is_asked_in_the_leads_composer() {
        let dir = crate::core::tests::TestDir::new();
        let store = crate::store::Store::open(dir.0.clone());
        let lock = store.lock().unwrap();
        let mut app = App::new(Core::new(store, || {}), lock, Default::default());
        let project = app.core.open_project(&dir.0.to_string_lossy());
        let [lead, worker] = [(); 2].map(|_| app.core.new_thread(&project, Provider::Claude, "default", None));
        let mut req = Item::new(Kind::Approval { request: "r1".into(), answer: None }, "Run a command");
        req.detail = "git status".into();
        app.core.edit(&worker, |t| {
            t.parent = Some(lead.clone());
            t.status = Status::WaitingApproval;
            t.items.push(req);
        });
        app.open_thread(project, lead.clone());
        let ctx = egui::Context::default();
        crate::theme::install(&ctx);
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(760.0, 600.0));
        let out = ctx.run_ui(egui::RawInput { screen_rect: Some(screen), ..Default::default() }, |ui| {
            egui::CentralPanel::default().show(ui, |ui| app.main(ui, false));
        });
        let drawn = |needle: &str| out.shapes.iter().any(|s| matches!(&s.shape, egui::Shape::Text(t) if t.galley.text().contains(needle)));
        assert!(drawn("(Claude) wants to run a command") && drawn("git status"));
        assert!(app.hot.contains_key("allow"));
    }

    #[test]
    fn turn_map_renders_on_long_chat_and_jumps_on_click() {
        let dir = crate::core::tests::TestDir::new();
        let store = crate::store::Store::open(dir.0.clone());
        let lock = store.lock().unwrap();
        let mut app = App::new(Core::new(store, || {}), lock, Default::default());
        let project = app.core.open_project(&dir.0.to_string_lossy());
        let id = app.core.new_thread(&project, Provider::Claude, "default", None);
        let body = "A reply line.\n\n".repeat(40);
        app.core.edit(&id, |t| {
            for n in 0..4 {
                t.items.push(Item::new(Kind::User, format!("turn {n}")));
                t.items.push(Item::new(Kind::Assistant, body.clone()));
            }
        });
        let first_id = app.core.lock().thread(&id).unwrap().items[0].id.clone();
        let rail = egui::Id::new(("turn-map", &id)).with("rail");
        app.open_thread(project, id);
        let ctx = egui::Context::default();
        crate::theme::install(&ctx);
        ctx.all_styles_mut(|s| s.animation_time = 0.0);
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(760.0, 480.0));
        let mut run = |events| {
            let out = ctx.run_ui(egui::RawInput { screen_rect: Some(screen), events, ..Default::default() }, |ui| {
                egui::CentralPanel::default().show(ui, |ui| app.main(ui, false));
            });
            let dashes: Vec<(f32, Color32)> = out.shapes.iter().filter_map(|s| match &s.shape {
                egui::Shape::Rect(r) if r.rect.height() == 2.0 && r.rect.left() == 11.0 => Some((r.rect.width(), r.fill)),
                _ => None,
            }).collect();
            let words: Vec<String> = out.shapes.iter().filter_map(|s| if let egui::Shape::Text(t) = &s.shape { Some(t.galley.text().to_string()) } else { None }).collect();
            (dashes, words)
        };
        for _ in 0..3 {
            run(vec![]);
        }
        let (dashes, words) = run(vec![]);
        assert_eq!(dashes, [(5.0, p().faint), (5.0, p().faint), (5.0, p().faint), (5.0, p().text)]);
        assert!(!words.iter().any(|w| w == "turn 0"), "{words:?}");

        let hit = ctx.read_response(rail).unwrap().rect;
        let pos = egui::pos2(hit.left() + 11.0, hit.top() + 8.0);
        run(vec![egui::Event::PointerMoved(pos)]);
        let (dashes, words) = run(vec![]);
        let widths: Vec<i32> = dashes.iter().map(|(w, _)| w.round() as i32).collect();
        assert!(widths == [15, 9, 6, 5], "{widths:?}");
        assert_eq!(words.iter().filter(|w| w.starts_with("turn ")).collect::<Vec<_>>(), ["turn 0"]);

        let click = |pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
        run(vec![click(true)]);
        run(vec![click(false)]);
        let jumped = ctx.data(|d| d.get_temp::<(String, u8)>(egui::Id::new(FIND_JUMP)));
        assert_eq!(jumped.map(|(id, _)| id), Some(first_id));
    }

    fn provider_info(installed: bool, signed_in: bool, binary: Option<&str>, path: &str) -> ProviderInfo {
        let mut info = ProviderInfo::default();
        info.installed = installed;
        info.signed_in = signed_in;
        info.binary = binary.map(std::path::PathBuf::from);
        info.path = path.into();
        info
    }

    #[test]
    fn first_run_steps_reflect_real_provider_states() {
        let effect = |step: &FirstRunStep| match &step.action {
            StepAction::Button { label, effect, .. } => Some((*label, *effect)),
            _ => None,
        };
        assert!(first_run_steps(None, None, None).iter().all(|step| step.action == StepAction::Checking));

        let ready = provider_info(true, true, None, "");
        let signed_out = provider_info(true, false, None, "");
        let missing = provider_info(false, false, None, "");
        let broken = provider_info(false, false, None, "/gone/copilot");
        let info = [signed_out, missing, ready, broken];

        let steps = first_run_steps(Some(&info), Some(GitHubCli::SignedOut), None);
        assert_eq!(effect(&steps[0]), Some(("Sign in", FirstRunEffect::SignIn(Provider::Claude))));
        assert_eq!(effect(&steps[1]), Some(("Install", FirstRunEffect::Install(Provider::Codex))));
        assert!(steps[2].action == StepAction::Ready && steps[2].provider == Some(Provider::Agy));
        assert_eq!(effect(&steps[3]), Some(("Settings", FirstRunEffect::Settings)));
        assert_eq!(effect(&steps[4]), Some(("Sign in", FirstRunEffect::GitHubSignIn)));
        assert_eq!(effect(&first_run_steps(None, Some(GitHubCli::Missing), None)[4]), Some(("Install", FirstRunEffect::GitHubInstall)));
        assert_eq!(first_run_steps(None, Some(GitHubCli::Ready), None)[4].action, StepAction::Ready);
        assert_eq!(first_run_steps(None, Some(GitHubCli::Unknown), None)[4].detail, "Couldn't check your sign-in");
    }

    #[test]
    fn first_run_waits_until_the_check_sees_the_change() {
        let signed_out = provider_info(true, false, None, "");
        let missing = provider_info(false, false, None, "");
        let action = |codex: &ProviderInfo, waiting| {
            let info = [missing.clone(), codex.clone(), missing.clone(), missing.clone()];
            first_run_steps(Some(&info), Some(GitHubCli::SignedOut), Some(waiting))[1].action.clone()
        };
        let install = FirstRunEffect::Install(Provider::Codex);
        let sign_in = FirstRunEffect::SignIn(Provider::Codex);
        assert_eq!(action(&missing, install), StepAction::Waiting("Installing…"));
        assert!(matches!(action(&signed_out, install), StepAction::Button { label: "Sign in", .. }));
        assert_eq!(action(&signed_out, sign_in), StepAction::Waiting("Finish in your browser"));
        assert_eq!(action(&provider_info(true, true, None, ""), sign_in), StepAction::Ready);
        let github = first_run_steps(None, Some(GitHubCli::SignedOut), Some(FirstRunEffect::GitHubSignIn));
        assert_eq!(github[4].action, StepAction::Waiting("Finish in your browser"));
    }

    #[test]
    fn attention_threads_filter_order_and_format_age() {
        let dir = crate::core::tests::TestDir::new();
        let store = crate::store::Store::open(dir.0.clone());
        let core = Core::new(store, || {});
        let project = core.open_project(&dir.0.to_string_lossy());
        let other = core.open_project("/tmp/other");
        let now = 10_000;
        let wait_id = core.new_thread(&project, Provider::Claude, "default", None);
        let fail_old = core.new_thread(&project, Provider::Claude, "default", None);
        let fail_new = core.new_thread(&project, Provider::Claude, "default", None);
        let fail_zero = core.new_thread(&project, Provider::Claude, "default", None);
        let idle_id = core.new_thread(&project, Provider::Claude, "default", None);
        let arch_id = core.new_thread(&project, Provider::Claude, "default", None);
        let side_id = core.new_thread(&project, Provider::Claude, "default", None);
        let other_id = core.new_thread(&other, Provider::Claude, "default", None);
        core.edit(&wait_id, |t| { t.status = Status::WaitingApproval; t.title = "Wait".into(); t.last_active = now - 100; });
        core.edit(&fail_old, |t| { t.status = Status::Failed; t.title = "Old".into(); t.last_active = now - 40 * 60; });
        core.edit(&fail_new, |t| { t.status = Status::Failed; t.title = "New".into(); t.last_active = now - 30; });
        core.edit(&fail_zero, |t| { t.status = Status::Failed; t.title = "Zero".into(); t.last_active = 0; });
        core.edit(&idle_id, |t| { t.status = Status::Idle; t.title = "Idle".into(); });
        core.edit(&arch_id, |t| { t.status = Status::Failed; t.archived = true; });
        core.edit(&side_id, |t| { t.status = Status::Failed; t.side_of = Some(wait_id.clone()); });
        core.edit(&other_id, |t| { t.status = Status::WaitingApproval; });

        let rows = attention_threads(&core.lock(), &project, now);
        assert_eq!(rows.iter().map(|r| (r.title.as_str(), r.waiting, r.subtitle.as_str())).collect::<Vec<_>>(), [
            ("Wait", true, "needs your approval"),
            ("New", false, "failed just now"),
            ("Old", false, "failed 40m ago"),
            ("Zero", false, "failed"),
        ]);
    }

    fn first_run_app(dir: &crate::core::tests::TestDir) -> App {
        let store = crate::store::Store::open(dir.0.join("data"));
        let lock = store.lock().unwrap();
        let mut app = App::new(Core::new(store, || {}), lock, Default::default());
        app.project = None;
        app.providers = Some(Arc::new(Mutex::new(Some([
            provider_info(true, true, Some("/bin/claude"), ""),
            provider_info(true, false, Some("/bin/codex"), "/bin/codex"),
            provider_info(false, false, None, ""),
            provider_info(false, false, None, ""),
        ]))));
        app.first_run.github = Some(GitHubCli::SignedOut);
        app
    }

    fn first_run_frame(app: &mut App, ctx: &egui::Context, size: egui::Vec2, events: Vec<egui::Event>) {
        let screen_rect = Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size));
        let _ = ctx.run_ui(egui::RawInput { screen_rect, events, ..Default::default() }, |ui| {
            egui::CentralPanel::default().show(ui, |ui| app.main(ui, false));
        });
    }

    fn first_run_click(app: &mut App, ctx: &egui::Context, size: egui::Vec2, key: &str) {
        let pos = app.hot[key].center();
        let press = |pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
        first_run_frame(app, ctx, size, vec![egui::Event::PointerMoved(pos)]);
        first_run_frame(app, ctx, size, vec![press(true)]);
        first_run_frame(app, ctx, size, vec![press(false)]);
    }

    #[test]
    fn first_run_wires_sign_in_and_open_at_940x640() {
        let dir = crate::core::tests::TestDir::new();
        let mut app = first_run_app(&dir);
        let ctx = egui::Context::default();
        crate::theme::install(&ctx);
        let size = egui::vec2(940.0, 640.0);
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, size);
        first_run_frame(&mut app, &ctx, size, vec![]);
        assert!(!app.hot.contains_key("first-run-claude") && !app.hot.contains_key("first-run-folder"));
        assert!(["first-run-codex", "first-run-github", "first-run-open"].iter().all(|key| screen.contains_rect(app.hot[key])));

        first_run_click(&mut app, &ctx, size, "first-run-codex");
        assert_eq!(app.terminal_cmd.as_deref(), Some("'/bin/codex' login"));
        assert!(app.show_terminal && app.recheck_on_terminal_exit);

        first_run_click(&mut app, &ctx, size, "first-run-open");
        assert!(app.import.is_some());
    }

    #[test]
    fn first_run_can_ask_without_a_project() {
        let dir = crate::core::tests::TestDir::new();
        let mut app = first_run_app(&dir);
        let ctx = egui::Context::default();
        crate::theme::install(&ctx);
        let size = egui::vec2(940.0, 900.0);
        first_run_frame(&mut app, &ctx, size, vec![]);
        first_run_click(&mut app, &ctx, size, "first-run-ask");
        assert!(app.project.as_deref() == Some("") && app.composing);
        first_run_frame(&mut app, &ctx, size, vec![]);
        assert!(app.hot.contains_key("project-picker") && app.no_project());
    }

    #[test]
    fn first_run_installs_one_at_a_time_and_can_stop() {
        let dir = crate::core::tests::TestDir::new();
        let mut app = first_run_app(&dir);
        let ctx = egui::Context::default();
        crate::theme::install(&ctx);
        let size = egui::vec2(940.0, 640.0);
        first_run_frame(&mut app, &ctx, size, vec![]);
        first_run_click(&mut app, &ctx, size, "first-run-settings");
        assert!(app.show_settings && app.settings_tab == 1);
        app.show_settings = false;
        first_run_click(&mut app, &ctx, size, "first-run-antigravity");
        assert_eq!(app.terminal_cmd.as_deref(), Some(install_command(Provider::Agy)));
        first_run_frame(&mut app, &ctx, size, vec![]);
        assert_eq!(app.first_run.waiting, Some(FirstRunEffect::Install(Provider::Agy)));

        first_run_click(&mut app, &ctx, size, "first-run-copilot");
        assert_eq!(app.terminal_cmd.as_deref(), Some(install_command(Provider::Agy)));

        first_run_click(&mut app, &ctx, size, "first-run-stop");
        assert!(app.first_run.waiting.is_none() && app.terminal_cmd.is_none() && !app.show_terminal);
        first_run_frame(&mut app, &ctx, size, vec![]);
        first_run_click(&mut app, &ctx, size, "first-run-github");
        assert_eq!(app.terminal_cmd.as_deref(), Some("gh auth login"));

        app.terminal_cmd = None;
        first_run_frame(&mut app, &ctx, size, vec![]);
        assert!(app.first_run.waiting.is_none());
    }

    #[test]
    fn first_run_opens_a_found_folder_as_a_project() {
        let dir = crate::core::tests::TestDir::new();
        let work = dir.0.join("work");
        std::fs::create_dir_all(&work).unwrap();
        for size in [egui::vec2(600.0, 760.0), egui::vec2(1140.0, 900.0)] {
            let ctx = egui::Context::default();
            crate::theme::install(&ctx);
            let data = crate::core::tests::TestDir::new();
            let mut app = first_run_app(&data);
            app.first_run.folders = vec![(work.clone(), 14)];
            first_run_frame(&mut app, &ctx, size, vec![]);
            let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, size);
            assert!(screen.contains_rect(app.hot["first-run-folder"]), "{size:?}");
            first_run_click(&mut app, &ctx, size, "first-run-folder");
            let project = app.project.clone().expect("the folder opened");
            assert_eq!(app.core.lock().project(&project).unwrap().path, work.canonicalize().unwrap().to_str().unwrap());
        }
    }

    #[test]
    fn new_thread_screen_hides_empty_rows_and_wires_actions() {
        let dir = crate::core::tests::TestDir::new();
        let store = crate::store::Store::open(dir.0.clone());
        let lock = store.lock().unwrap();
        let mut app = App::new(Core::new(store, || {}), lock, Default::default());
        let path = dir.0.to_string_lossy().into_owned();
        let project = app.core.open_project(&path);
        app.project = Some(project.clone());
        app.thread = None;
        app.uncommitted.seed(&path, Ok(0));

        let ctx = egui::Context::default();
        crate::theme::install(&ctx);
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(940.0, 640.0));
        let run = |app: &mut App, events| {
            ctx.run_ui(egui::RawInput { screen_rect: Some(screen), events, ..Default::default() }, |ui| {
                egui::CentralPanel::default().show(ui, |ui| app.main(ui, false));
            })
        };
        run(&mut app, vec![]);
        assert!(app.hot.contains_key("start-issues"));
        assert!(app.hot.contains_key("start-schedules"));
        assert!(!app.hot.contains_key("start-review"));

        app.uncommitted.seed(&path, Ok(2));
        run(&mut app, vec![]);
        let review = app.hot["start-review"];
        let schedules = app.hot["start-schedules"];
        assert!(screen.contains_rect(review) && screen.contains_rect(schedules));

        let click_at = |app: &mut App, pos| {
            let ev = |pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
            run(app, vec![egui::Event::PointerMoved(pos)]);
            run(app, vec![ev(true)]);
            run(app, vec![ev(false)]);
        };
        click_at(&mut app, review.center());
        assert!(app.show_changes && app.editor.tab == super::changes::RightTab::Changes);

        click_at(&mut app, schedules.center());
        assert!(app.show_settings && app.settings_tab == SCHEDULES_TAB);
    }

    #[test]
    fn transcript_intercepts_issue_links_and_this_repositorys_pull_requests() {
        let ctx = egui::Context::default();
        let homes = ["https://github.com/orbit/api".to_string(), "https://github.com/orbit/web".to_string()];
        ctx.output_mut(|out| {
            out.commands.push(egui::OutputCommand::OpenUrl(egui::OpenUrl::new_tab("https://github.com/other/repo/pull/9")));
            out.commands.push(egui::OutputCommand::OpenUrl(egui::OpenUrl::new_tab("https://github.com/other/repo/issues/3")));
            out.commands.push(egui::OutputCommand::OpenUrl(egui::OpenUrl::new_tab("https://github.com/orbit/web/issues/5")));
            out.commands.push(egui::OutputCommand::OpenUrl(egui::OpenUrl::new_tab("https://github.com/orbit/web/pull/128/files")));
        });
        let taken = || take_repo_link(&ctx, 0, &homes).map(|e| (e.pull, e.url));
        assert_eq!(taken(), Some((false, "https://github.com/orbit/web/issues/5".into())));
        assert_eq!(taken(), Some((true, "https://github.com/orbit/web/pull/128".into())));
        assert_eq!(ctx.output(|out| out.commands.len()), 2);
        assert_eq!(taken(), None);
        assert!(take_repo_link(&ctx, 0, &[]).is_none());
    }

    #[test]
    fn captain_job_verdict_and_fix_prompt() {
        let bad = job_verdict("Not ready · 1 high, 3 medium, 4 low\nMerge when ready can merge without your fix.");
        assert_eq!(bad.verdict, "Not ready · 1 high, 3 medium, 4 low");
        assert_eq!(bad.detail, "Merge when ready can merge without your fix.");
        assert_eq!(bad.tone, "bad");
        assert!(bad.has_problems);
        assert_eq!(
            job_fix_prompt("leo-code", "Review latest changes", &bad.verdict),
            "Fix the problems found in leo-code for \"Review latest changes\": Not ready · 1 high, 3 medium, 4 low"
        );

        let good = job_verdict("Ready\nAll checks passed. No issues found.");
        assert_eq!(good.tone, "good");
        assert!(!good.has_problems);

        let zero = job_verdict("Summary\nFound 0 high, 0 medium, 0 low issues.");
        assert!(!zero.has_problems);

        let listed = job_verdict("Review complete\n- Bug: race condition in stop");
        assert!(listed.has_problems);

        let clean = job_verdict("Summary\n- Updated button padding\n- Verified build");
        assert!(!clean.has_problems);

        for (report, tone) in [("Fixed the failing test", "good"), ("Added error handling to the upload", "neutral"), ("Fixed all 3 issues\n- Bug: race condition in stop", "good")] {
            let done = job_verdict(report);
            assert_eq!((done.tone, done.has_problems), (tone, false), "{report}");
        }
    }

    #[test]
    fn captain_job_helpers_combine_subagents_and_crew() {
        let dir = crate::core::tests::TestDir::new();
        let store = crate::store::Store::open(dir.0.clone());
        let core = Core::new(store, || {});
        let project = core.open_project(&dir.0.to_string_lossy());
        let worker = core.new_thread(&project, Provider::Claude, "claude-sonnet-5-6", None);
        let sub = core.new_thread(&project, Provider::Claude, "claude-haiku-5-5", Some(&worker));
        core.edit(&worker, |w| {
            w.helpers.push(Helper {
                id: "h1".into(),
                name: "Reading the diff".into(),
                parent: None,
                model: "claude-sonnet-5-6".into(),
                status: HelperStatus::Running,
                ..Default::default()
            });
            for i in 0..9 {
                w.helpers.push(Helper {
                    id: format!("d{i}"),
                    name: format!("Finished {i}"),
                    parent: None,
                    model: "haiku".into(),
                    status: HelperStatus::Done,
                    ..Default::default()
                });
            }
        });
        core.edit(&sub, |s| {
            s.title = "Checked phone routes".into();
            s.status = Status::Running;
        });
        let st = core.lock();
        let helpers = job_helpers(&st, st.thread(&worker).unwrap());
        assert_eq!(helpers.len(), 8);
        assert_eq!(helpers[0].name, "Reading the diff");
        assert_eq!(helpers[0].model, "Sonnet");
        assert_eq!(helpers[0].status, "running");
        assert!(helpers.iter().any(|h| h.name == "Checked phone routes" && h.model == "Haiku" && h.status == "running"));
        assert_eq!(fmt_job_elapsed(42), "42s");
        assert_eq!(fmt_job_elapsed(240), "4 min");
        assert_eq!(fmt_job_elapsed(3600), "1 hr");
        assert_eq!(fmt_job_elapsed(3900), "1 hr 5 min");
    }
}
