use super::*;

impl App {
    pub(super) fn main(&mut self, ui: &mut Ui) {
        let notice = self.core.lock().notice.clone();
        if let Some(text) = notice {
            Frame::new().fill(p().raised).shadow(lift()).corner_radius(10).inner_margin(Margin::symmetric(16, 10)).outer_margin(12).show(
                ui,
                |ui| {
                    ui.horizontal(|ui| {
                        ui.label(ico(icon::WARNING).color(p().muted));
                        ui.add(egui::Label::new(RichText::new(&text).color(p().text)).wrap());
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if ui.button("Dismiss").clicked() {
                                self.core.update(|st| st.notice = None);
                            }
                        });
                    });
                },
            );
        }
        if self.show_settings {
            self.settings_page(ui);
            return;
        }
        let Some(_) = &self.project else {
            ui.centered_and_justified(|ui| {
                ui.vertical_centered(|ui| {
                    ui.add_space(ui.available_height() / 2.0 - 40.0);
                    ui.label(RichText::new("Open a project folder to start").color(p().muted));
                    ui.add_space(12.0);
                    if ui.add(primary_button("Open project")).clicked() {
                        self.open_project();
                    }
                });
            });
            return;
        };
        if self.shown != self.thread {
            // A different transcript: drop caches that belonged to the old one.
            self.md = Default::default();
            self.expanded.clear();
            self.shown = self.thread.clone();
            self.core.set_focus(self.thread.as_deref());
        }
        if let Some(id) = &self.thread {
            self.core.ensure_loaded(id);
        }
        {
            let st = self.core.lock();
            match self.thread.as_ref().and_then(|id| st.thread(id)) {
                Some(t) if !matches!(&self.focused, Some((rev, f)) if f.id == t.id && *rev == t.rev) => {
                    self.focused = Some((t.rev, t.clone()))
                }
                None => self.focused = None,
                _ => {}
            }
        }
        // Taken for the frame so drawing can borrow `self` mutably; put back below.
        let focused = self.focused.take();
        let thread = focused.as_ref().map(|(_, t)| t);
        self.header(ui, thread);
        let available = ui.available_rect_before_wrap();
        let composer = egui::Panel::bottom("composer").frame(Frame::NONE).show_separator_line(false).show(ui, |ui| {
            ui.set_max_height(available.height());
            column(ui, |ui| self.composer(ui, thread));
        });
        if (composer.response.rect.bottom() - available.bottom()).abs() > 0.5 {
            ui.ctx().request_discard("composer height changed");
        }
        egui::ScrollArea::vertical().min_scrolled_height(0.0).auto_shrink(false).stick_to_bottom(true).show(ui, |ui| {
            column(ui, |ui| {
                ui.add_space(24.0);
                match thread {
                    Some(t) => self.transcript(ui, t),
                    None => {
                        ui.add_space(80.0);
                        ui.vertical_centered(|ui| {
                            ui.label(RichText::new("New thread. Pick a model below and describe the task").color(p().faint))
                        });
                    }
                }
                ui.add_space(16.0);
            });
        });
        if self.focused.is_none() {
            self.focused = focused;
        }
    }

    pub(super) fn header(&mut self, ui: &mut Ui, t: Option<&Thread>) {
        let item_spacing = ui.spacing().item_spacing.y;
        ui.spacing_mut().item_spacing.y = 0.0;
        Frame::new().inner_margin(Margin::symmetric(20, 0)).show(ui, |ui| {
            ui.set_height(52.0);
            ui.horizontal_centered(|ui| {
                let compact_actions = ui.available_width() < 340.0;
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let terminal = if compact_actions { "" } else { "Terminal" };
                    if toggle_button(ui, icon::TERMINAL_WINDOW, terminal, self.show_terminal).on_hover_text("Terminal").clicked() {
                        self.show_terminal = !self.show_terminal;
                    }
                    let counts = match &self.changes {
                        Some(Ok(c)) if !c.is_empty() => {
                            format!("  +{} −{}", c.iter().map(|f| f.added).sum::<usize>(), c.iter().map(|f| f.removed).sum::<usize>())
                        }
                        _ => String::new(),
                    };
                    let changes = format!("Changes{counts}");
                    let changes_label = if compact_actions { "" } else { changes.as_str() };
                    if toggle_button(ui, icon::GIT_DIFF, changes_label, self.show_changes).on_hover_text(changes).clicked() {
                        self.toggle_changes();
                    }
                    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                        let width = ui.available_width();
                        let gap = ui.spacing().item_spacing.x;
                        let tag_width = |text: &str| ui.painter().layout_no_wrap(text.to_owned(), mono(12.0), p().faint).size().x;
                        let model = t.map(|t| {
                            let model = model_label(&self.core.lock(), &t.model);
                            format!("{model} · {}", effort_label(t.effort.as_deref().unwrap_or("default")))
                        });
                        let tokens = t.and_then(|t| {
                            let total = t.usage.input + t.usage.cached + t.usage.output;
                            (total > 0).then(|| format!("· {} tokens", compact(total)))
                        });
                        let model_width = model.as_deref().map_or(0.0, |s| tag_width(s) + 13.0 + 2.0 * gap);
                        let tokens_width = tokens.as_deref().map_or(0.0, |s| tag_width(s) + gap);
                        let min_title_width = 140.0;
                        let show_tokens = width - model_width - tokens_width >= min_title_width;
                        let title_width =
                            (width - model_width - if show_tokens { tokens_width } else { 0.0 }).max(min_title_width).min(width);
                        ui.allocate_ui(egui::vec2(title_width, ui.spacing().interact_size.y), |ui| {
                            ui.set_width(title_width);
                            if let Some(t) = t
                                && title_width >= 40.0
                            {
                                let emoji = t.name.split(' ').next().unwrap_or("");
                                ui.label(RichText::new(emoji).size(14.0).color(p().muted)).on_hover_text(&t.name);
                            }
                            let title = t.map(|t| t.title.as_str()).unwrap_or("New thread");
                            ui.add(egui::Label::new(RichText::new(title).font(medium(15.0)).color(p().text)).truncate());
                        });
                        if let (Some(t), Some(model)) = (t, model)
                            && ui.available_width() >= 13.0 + gap
                        {
                            ui.add(provider_logo(t.provider, 13.0)).on_hover_text(t.provider.name());
                            ui.add(egui::Label::new(tag(&model)).truncate());
                            if let Some(tokens) = tokens.filter(|_| show_tokens) {
                                let u = &t.usage;
                                ui.add(egui::Label::new(tag(&tokens)).truncate()).on_hover_text(format!(
                                    "Billed for this thread: {} in, {} read from cache, {} out over {} turns",
                                    compact(u.input),
                                    compact(u.cached),
                                    compact(u.output),
                                    u.turns
                                ));
                            }
                        }
                    });
                });
            });
        });
        let r = ui.cursor();
        let bar = egui::Rect::from_min_max(egui::pos2(r.min.x, r.min.y - 52.0), egui::pos2(r.max.x, r.min.y));
        let resp = ui.interact(bar, ui.id().with("top-bar"), Sense::click_and_drag());
        window_drag(ui, &resp);
        ui.painter().hline(r.x_range(), r.min.y, Stroke::new(1.0, p().line));
        ui.add_space(8.0);
        ui.spacing_mut().item_spacing.y = item_spacing;
    }

    pub(super) fn transcript(&mut self, ui: &mut Ui, t: &Thread) {
        ui.spacing_mut().item_spacing.y = 16.0;
        for item in &t.items {
            match &item.kind {
                Kind::User => {
                    let width = (ui.available_width() * 0.86 - 24.0).max(0.0);
                    let galley = ui.painter().layout(item.text.clone(), writing(15.0), p().text, width);
                    ui.with_layout(Layout::right_to_left(Align::Min), |ui| {
                        Frame::new().fill(p().tint).corner_radius(14).inner_margin(Margin::symmetric(12, 8)).show(ui, |ui| {
                            ui.set_width(galley.size().x.min(width));
                            ui.add(egui::Label::new(galley));
                        });
                    });
                }
                Kind::Assistant => {
                    // Markdown rows must be text height, or list bullets sit above their line.
                    ui.scope(|ui| {
                        let width = ui.available_width();
                        ui.set_max_width(width);
                        ui.spacing_mut().interact_size.y = 20.0;
                        ui.spacing_mut().item_spacing.y = 8.0;
                        ui.visuals_mut().widgets.noninteractive.fg_stroke.color = p().text;
                        ui.visuals_mut().widgets.noninteractive.bg_stroke = Stroke::new(1.0, p().line);
                        ui.visuals_mut().code_bg_color = p().code_bg;
                        // The agents speak in the serif, as Felix does in leo notes.
                        ui.style_mut().text_styles.insert(egui::TextStyle::Body, voice(16.5));
                        ui.style_mut().text_styles.insert(egui::TextStyle::Heading, voice(20.0));
                        let markdown = egui::ScrollArea::horizontal().id_salt(&item.id).min_scrolled_width(0.0).show(ui, |ui| {
                            ui.set_max_width((ui.available_width() - 32.0).max(0.0));
                            // Place CommonMark's copy button in the gutter beside the code editor.
                            ui.spacing_mut().button_padding.x = -0.5 * ui.spacing().icon_width - 16.0;
                            egui_commonmark::CommonMarkViewer::new().show(ui, &mut self.md, &item.text);
                        });
                        debug_assert!(markdown.inner_rect.width() <= width + 1.0);
                    });
                }
                Kind::Tool => {
                    let open = self.expanded.contains(&item.id);
                    let resp = ui
                        .horizontal(|ui| {
                            let ic = tool_icon(&item.text);
                            ui.label(ico(ic).color(p().faint));
                            ui.add(
                                egui::Label::new(RichText::new(item.text.lines().next().unwrap_or("")).font(mono(12.0)).color(p().faint))
                                    .truncate()
                                    .sense(Sense::click()),
                            )
                        })
                        .inner;
                    if resp.clicked() && !item.detail.is_empty() {
                        if open {
                            self.expanded.remove(&item.id);
                        } else {
                            self.expanded.insert(item.id.clone());
                        }
                    }
                    if open {
                        Frame::new().fill(p().code_bg).corner_radius(10).inner_margin(Margin::symmetric(12, 8)).show(ui, |ui| {
                            ui.add(egui::Label::new(RichText::new(&item.detail).font(mono(12.0)).color(p().muted)).wrap());
                        });
                    }
                }
                Kind::Approval { answer, .. } => self.approval(ui, t, item, *answer),
                Kind::Notice => {
                    ui.label(RichText::new(&item.text).color(p().muted));
                }
                Kind::Child { thread } => self.child_card(ui, item, thread),
            }
        }
        if t.status == Status::Running && !t.items.last().is_some_and(|i| i.kind == Kind::Assistant && !i.done) {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                blot(ui, 12.0, p().agent);
                let step =
                    t.items.iter().rev().find(|i| i.kind == Kind::Tool && !i.done).map(|i| i.text.lines().next().unwrap_or("").to_string());
                ui.label(RichText::new(step.unwrap_or_else(|| "Working".into())).color(p().faint));
            });
        }
    }

    pub(super) fn approval(&mut self, ui: &mut Ui, t: &Thread, item: &Item, answer: Option<bool>) {
        let waiting = answer.is_none();
        let frame = Frame::new().fill(p().raised).corner_radius(14).inner_margin(Margin::symmetric(16, 14));
        let frame = if waiting { frame.shadow(lift()) } else { frame.fill(p().tint) };
        frame.show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 10.0;
            ui.horizontal(|ui| {
                ui.label(ico(icon::SHIELD_CHECK).color(p().muted));
                ui.label(RichText::new(&item.text).color(p().text));
                if waiting {
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = 6.0;
                        ui.label(RichText::new("Waiting for you").size(12.0).color(p().agent));
                        let (r, _) = ui.allocate_exact_size(egui::vec2(6.0, 6.0), Sense::hover());
                        ui.painter().circle_filled(r.center(), 3.0, p().agent);
                    });
                }
            });
            if !item.detail.is_empty() {
                let fill = if waiting { p().code_bg } else { p().page };
                Frame::new().fill(fill).corner_radius(10).inner_margin(Margin::symmetric(12, 8)).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.add(egui::Label::new(RichText::new(&item.detail).font(mono(12.0)).color(p().text)).wrap());
                });
            }
            match answer {
                None => {
                    ui.horizontal(|ui| {
                        let allow = ui.add(primary_button("Allow"));
                        self.hot.entry("allow").or_insert(allow.rect);
                        if allow.clicked() {
                            self.core.answer(&t.id, &item.id, true);
                        }
                        if ui.button("Deny").clicked() {
                            self.core.answer(&t.id, &item.id, false);
                        }
                        let several = self.core.lock().threads.iter().filter(|t| t.status == Status::WaitingApproval).count() > 1;
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if several {
                                ui.label(RichText::new("next waiting").size(12.0).color(p().faint));
                                keycap(ui, "⌘J");
                            } else {
                                ui.label(RichText::new("Esc stops the turn").size(12.0).color(p().faint));
                            }
                        });
                    });
                }
                Some(a) => {
                    ui.label(RichText::new(if a { "Allowed" } else { "Denied" }).color(p().faint));
                }
            }
        });
    }

    pub(super) fn child_card(&mut self, ui: &mut Ui, item: &Item, child: &str) {
        self.core.ensure_loaded(child);
        let c = self.core.lock().thread(child).map(|c| {
            let latest = c
                .items
                .iter()
                .rev()
                .find(|i| matches!(i.kind, Kind::Assistant | Kind::Tool | Kind::Notice))
                .map(|i| i.text.lines().rfind(|l| !l.trim().is_empty()).unwrap_or("").to_string())
                .unwrap_or_default();
            (status_color(&c), c.status, latest, c.name.clone())
        });
        let resp = Frame::new().fill(p().raised).shadow(lift()).corner_radius(14).inner_margin(Margin::symmetric(16, 12)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 8.0;
            ui.spacing_mut().interact_size.y = 20.0;
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                // Status on the right first, so a long task line truncates instead of overlapping it.
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if let Some((color, status, ..)) = &c {
                        let word = match status {
                            Status::Running => "running",
                            Status::WaitingApproval => "needs you",
                            Status::Stopping => "stopping",
                            Status::Idle => "done",
                            Status::Failed => "failed",
                            Status::Cancelled => "cancelled",
                        };
                        ui.label(tag(word));
                        dot(ui, *color);
                    }
                    let (emoji, name) = c.as_ref().map_or(("", ""), |(.., name)| name.split_once(' ').unwrap_or(("", name)));
                    ui.add_space(8.0);
                    ui.label(tag(&format!("{name} · {}", item.detail)));
                    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                        ui.label(ico(icon::GIT_FORK).color(p().muted));
                        if !emoji.is_empty() {
                            ui.label(RichText::new(emoji).color(p().muted));
                        }
                        ui.add(egui::Label::new(RichText::new(&item.text).color(p().text)).truncate());
                    });
                });
            });
            if let Some((_, _, latest, _)) = &c
                && !latest.is_empty()
            {
                ui.add(egui::Label::new(tag(latest)).truncate());
            }
        });
        if resp.response.interact(Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
            self.thread = Some(child.to_string());
        }
    }
}
