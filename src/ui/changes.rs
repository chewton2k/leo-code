use super::*;

impl App {
    pub(super) fn changes_panel(&mut self, ui: &mut Ui) {
        egui::Panel::right("changes")
            .show_separator_line(false)
            .exact_size(380.0)
            .resizable(false)
            .frame(Frame::new().fill(p().ground))
            .show(ui, |ui| {
                Frame::new().inner_margin(Margin::symmetric(16, 0)).show(ui, |ui| {
                    ui.set_height(52.0);
                    ui.horizontal_centered(|ui| {
                        ui.label(RichText::new("Changes").font(medium(14.0)).color(p().text));
                        if let Some(Ok(c)) = &self.changes {
                            ui.label(tag(&format!(
                                "{} files · +{} −{}",
                                c.len(),
                                c.iter().map(|f| f.added).sum::<usize>(),
                                c.iter().map(|f| f.removed).sum::<usize>()
                            )));
                        }
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if ui.add(egui::Button::new("Refresh").frame(false)).clicked() {
                                self.refresh_changes();
                            }
                        });
                    });
                });
                let files = match &self.changes {
                    Some(Ok(c)) => c.clone(),
                    Some(Err(e)) => {
                        Frame::new().inner_margin(16).show(ui, |ui| ui.label(RichText::new(e).color(p().muted)));
                        return;
                    }
                    None => vec![],
                };
                let footer_h = 140.0;
                egui::ScrollArea::vertical().max_height(ui.available_height() - footer_h).auto_shrink(false).show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 0.0;
                    if files.is_empty() {
                        Frame::new().inner_margin(16).show(ui, |ui| ui.label(RichText::new("No changes").color(p().faint)));
                    }
                    for f in &files {
                        let open = self.expanded.contains(&format!("diff:{}", f.path));
                        let resp = row(ui, false, 8.0, |ui| {
                            ui.label(RichText::new(f.status.to_string()).font(mono(11.0)).color(p().faint));
                            ui.add(egui::Label::new(RichText::new(&f.path).color(p().muted)).truncate());
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                ui.add_space(8.0);
                                ui.label(tag(&if f.removed > 0 {
                                    format!("+{} −{}", f.added, f.removed)
                                } else {
                                    format!("+{}", f.added)
                                }));
                            });
                        });
                        if resp.clicked() {
                            let k = format!("diff:{}", f.path);
                            if !self.expanded.remove(&k) {
                                self.expanded.insert(k);
                            }
                        }
                        if open {
                            Frame::new().fill(p().page).inner_margin(Margin::symmetric(0, 8)).show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                for l in f.lines.iter().take(600) {
                                    let (fg, bg) = match l.as_bytes().first() {
                                        Some(b'+') => (p().text, p().good.gamma_multiply(0.16)),
                                        Some(b'-') => (p().text, p().bad.gamma_multiply(0.16)),
                                        Some(b'@') => (p().faint, Color32::TRANSPARENT),
                                        _ => (p().muted, Color32::TRANSPARENT),
                                    };
                                    Frame::new().fill(bg).inner_margin(Margin::symmetric(16, 0)).show(ui, |ui| {
                                        ui.set_width(ui.available_width());
                                        ui.add(egui::Label::new(RichText::new(l).font(mono(12.0)).color(fg)).truncate());
                                    });
                                }
                            });
                        }
                    }
                });
                let r = ui.cursor();
                ui.painter().hline(r.x_range(), r.min.y, Stroke::new(1.0, p().line));
                Frame::new().inner_margin(Margin::symmetric(16, 12)).show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 8.0;
                    ui.add(
                        egui::TextEdit::singleline(&mut self.commit_msg)
                            .hint_text(RichText::new("Commit message").color(p().muted))
                            .desired_width(f32::INFINITY)
                            .margin(Margin::symmetric(12, 8)),
                    );
                    let other = match self.thread.as_ref().and_then(|id| self.core.lock().thread(id).map(|t| t.provider)) {
                        Some(Provider::Codex) => Provider::Claude,
                        _ => Provider::Codex,
                    };
                    ui.horizontal(|ui| {
                        let label = format!("Commit {} file{}", files.len(), if files.len() == 1 { "" } else { "s" });
                        let commit = ui.add_enabled(!files.is_empty(), primary_button(&label));
                        self.hot.insert("commit", commit.rect);
                        if commit.clicked()
                            && let Some(p) = self.project_path()
                        {
                            let paths: Vec<String> = files.iter().map(|f| f.path.clone()).collect();
                            self.git_note = Some(crate::git::commit(&p, &self.commit_msg, &paths));
                            if matches!(self.git_note, Some(Ok(_))) {
                                self.commit_msg.clear();
                            }
                            self.refresh_changes();
                        }
                        if ui.add(egui::Button::new((ico(icon::GIT_PULL_REQUEST).color(p().muted), "Create PR"))).clicked()
                            && let Some(p) = self.project_path()
                        {
                            self.git_note = Some(crate::git::create_pr(&p));
                        }
                    });
                    let label = format!("Review with {}", if other == Provider::Codex { "Codex" } else { "Claude" });
                    let review = ui.add_enabled(
                        !files.is_empty(),
                        egui::Button::new((provider_logo(other, 14.0), label)).min_size(egui::vec2(ui.available_width(), 28.0)),
                    );
                    self.hot.insert("review", review.rect);
                    if review.clicked()
                        && let Some(project) = self.project.clone()
                    {
                        let model = match other {
                            Provider::Claude => "claude-sonnet-5-5".to_string(),
                            Provider::Codex => crate::codex::codex_model(&self.core, "mid"),
                        };
                        let id = self.core.new_thread(&project, other, &model, None);
                        self.core.edit(&id, |t| t.effort = Some("medium".into()));
                        self.core.send(&id, REVIEW_PROMPT);
                        self.thread = Some(id);
                    }
                    if let Some(note) = &self.git_note {
                        let (text, color) = match note {
                            Ok(t) => (t.as_str(), p().muted),
                            Err(e) => (e.as_str(), p().danger),
                        };
                        ui.add(egui::Label::new(RichText::new(text).size(12.0).color(color)).wrap());
                    }
                });
            });
    }

    pub(super) fn terminal_drawer(&mut self, ui: &mut Ui) {
        let path = self.project_path().unwrap_or_else(|| std::env::var("HOME").unwrap_or_else(|_| "/".into()));
        egui::Panel::bottom("terminal")
            .show_separator_line(false)
            .exact_size(220.0)
            .resizable(false)
            .frame(Frame::new().fill(p().ground).stroke(Stroke::new(1.0, p().line)).inner_margin(Margin::symmetric(16, 8)))
            .show(ui, |ui| {
                if self.terminal.as_ref().is_none_or(|t| t.cwd != path) {
                    self.terminal = Some(crate::terminal::Terminal::new(ui.ctx(), &path));
                }
                if let (Some(cmd), Some(t)) = (self.terminal_cmd.take(), &mut self.terminal) {
                    t.run(&cmd);
                }
                ui.horizontal(|ui| {
                    ui.label(ico(icon::TERMINAL_WINDOW).color(p().faint));
                    ui.label(RichText::new(&path).size(12.0).color(p().faint));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| keycap(ui, "⌃`"));
                });
                if let Some(t) = &mut self.terminal {
                    t.show(ui);
                }
            });
    }

}
