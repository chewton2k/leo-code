use super::*;

pub(super) const SETTINGS_TABS: [(&str, &str, &str); 5] = [
    (icon::SLIDERS_HORIZONTAL, "General", "How new threads start and how leo looks"),
    (icon::PLUG, "Providers", "The agent CLIs leo runs, signed in with your own accounts"),
    (icon::TREE_STRUCTURE, "Agents", "How agents run unattended and hand work to each other"),
    (icon::KEYBOARD, "Shortcuts", "Everything you can do from the keyboard"),
    (icon::INFO, "About", "Version and where leo keeps your threads"),
];

/// What each provider CLI reports about itself, read off the UI thread.
#[derive(Clone, Default)]
pub struct ProviderInfo {
    pub installed: bool,
    pub version: String,
    pub signed_in: bool,
    pub how: String,
}

pub(super) fn cli(program: &str, args: &[&str]) -> Option<(bool, String)> {
    let out = std::process::Command::new(program).args(args).env("PATH", crate::env::login_path()).output().ok()?;
    let text = String::from_utf8_lossy(if out.stdout.is_empty() { &out.stderr } else { &out.stdout }).trim().to_string();
    Some((out.status.success(), text))
}

pub(super) fn check_providers(slot: &Arc<std::sync::Mutex<Option<[ProviderInfo; 2]>>>, ctx: &egui::Context) {
    let slot = slot.clone();
    let ctx = ctx.clone();
    std::thread::spawn(move || {
        let version = |p: &str| cli(p, &["--version"]).map(|(_, v)| v.split_whitespace().next().unwrap_or("").to_string());
        let mut claude =
            ProviderInfo { installed: version("claude").is_some(), version: version("claude").unwrap_or_default(), ..Default::default() };
        if let Some((_, json)) = cli("claude", &["auth", "status"]) {
            let v: serde_json::Value = serde_json::from_str(&json).unwrap_or_default();
            claude.signed_in = v["loggedIn"] == true;
            claude.how = match v["authMethod"].as_str() {
                Some("claude.ai") => "with your Claude plan".into(),
                Some(m) => format!("with {m}"),
                None => String::new(),
            };
        }
        let mut codex = ProviderInfo {
            installed: version("codex").is_some(),
            version: cli("codex", &["--version"]).map(|(_, v)| v.split_whitespace().last().unwrap_or("").to_string()).unwrap_or_default(),
            ..Default::default()
        };
        if let Some((ok, text)) = cli("codex", &["login", "status"]) {
            codex.signed_in = ok && text.to_lowercase().contains("logged in");
            codex.how = if text.contains("ChatGPT") {
                "with ChatGPT".into()
            } else if codex.signed_in {
                "with an API key".into()
            } else {
                String::new()
            };
        }
        *slot.lock().unwrap() = Some([claude, codex]);
        ctx.request_repaint();
    });
}

impl App {
    pub(super) fn settings_page(&mut self, ui: &mut Ui) {
        Frame::new().inner_margin(Margin::symmetric(20, 0)).show(ui, |ui| {
            ui.set_height(52.0);
            ui.horizontal_centered(|ui| {
                ui.label(RichText::new("Settings").font(medium(15.0)).color(p().text));
            });
        });
        let r = ui.cursor();
        ui.painter().hline(r.x_range(), r.min.y, Stroke::new(1.0, p().line));
        let info = self.providers.lock().unwrap().clone();
        const TABS: [(&str, &str, &str); 5] = SETTINGS_TABS;
        {
            egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
                column(ui, |ui| {
                    ui.add_space(20.0);
                    ui.spacing_mut().item_spacing.x = 8.0;
                    let (_, _, blurb) = TABS[self.settings_tab.min(TABS.len() - 1)];
                    ui.add(egui::Label::new(RichText::new(blurb).color(p().muted)).wrap());
                    match self.settings_tab {
                        0 => {
                section(ui, "New threads", |ui| {
                    setting(
                        ui,
                        true,
                        |ui| label_with_note(ui, "Model and effort", "Each thread keeps its own; this is where new ones start"),
                        |ui| {
                            ui.with_layout(Layout::left_to_right(Align::Center).with_main_wrap(true), |ui| self.model_picker(ui));
                        },
                    );
                });
                let saved = self.core.lock().settings.clone();
                if saved.model != self.model || saved.effort != self.effort {
                    self.core.save_settings(crate::state::Settings { model: self.model.clone(), effort: self.effort.clone(), ..saved.clone() });
                }

                section(ui, "Appearance", |ui| {
                    setting(
                        ui,
                        true,
                        |ui| label_with_note(ui, "Theme", "Warm paper, dark or light, like leo notes"),
                        |ui| {
                            let mut theme = saved.theme.clone();
                            for (value, label) in [("dark", "Dark"), ("light", "Light"), ("system", "System")] {
                                let on = theme == value;
                                let b = egui::Button::new(RichText::new(label).color(if on { p().text } else { p().muted }))
                                    .fill(if on { p().soft() } else { Color32::TRANSPARENT });
                                if ui.add(b).clicked() {
                                    theme = value.to_string();
                                }
                            }
                            if theme != saved.theme {
                                let current = self.core.lock().settings.clone();
                                self.core.save_settings(crate::state::Settings { theme, ..current });
                            }
                        },
                    );
                });

                        }
                        1 => {
                section(ui, "Providers", |ui| {
                    for (i, (provider, name, login, logout)) in [
                        (Provider::Claude, "Claude Code", "claude auth login", "claude auth logout"),
                        (Provider::Codex, "Codex", "codex login", "codex logout"),
                    ]
                    .into_iter()
                    .enumerate()
                    {
                        let p_info = info.as_ref().map(|a| a[i].clone());
                        setting(
                            ui,
                            i == 0,
                            |ui| {
                                ui.add(provider_logo(provider, 22.0));
                                ui.add_space(4.0);
                                let note = match &p_info {
                                    None => "Checking".to_string(),
                                    Some(x) if !x.installed => format!("Not installed. Install the {} CLI to use it", provider.name()),
                                    Some(x) if x.signed_in => format!("Signed in {} · {}", x.how, x.version),
                                    Some(x) => format!("Not signed in · {}", x.version),
                                };
                                label_with_note(ui, name, &note);
                            },
                            |ui| {
                                let signed_in = p_info.as_ref().is_some_and(|x| x.signed_in);
                                let installed = p_info.as_ref().is_none_or(|x| x.installed);
                                if installed {
                                    let (label, cmd) = if signed_in { ("Sign out", logout) } else { ("Sign in", login) };
                                    let b = if signed_in { egui::Button::new(label) } else { primary_button(label) };
                                    if ui.add(b).on_hover_text("Runs the provider's own sign-in in the terminal").clicked() {
                                        self.terminal_cmd = Some(cmd.to_string());
                                        self.show_terminal = true;
                                    }
                                }
                            },
                        );
                    }
                });
                ui.horizontal(|ui| {
                    ui.add_space(4.0);
                    if ui.add_enabled(info.is_some(), egui::Button::new("Check again")).clicked() {
                        *self.providers.lock().unwrap() = None;
                        check_providers(&self.providers, ui.ctx());
                    }
                });

                        }
                        2 => {
                let mut next = self.core.lock().settings.clone();
                section(ui, "While agents work", |ui| {
                    setting(ui, true, |ui| label_with_note(ui, "Notify me", "When an agent finishes or needs you while leo is in the background"), |ui| {
                        switch(ui, &mut next.notify);
                    });
                    setting(ui, false, |ui| label_with_note(ui, "Keep the Mac awake", "Only while an agent is working, so long runs aren't cut off by sleep"), |ui| {
                        switch(ui, &mut next.keep_awake);
                    });
                    setting(ui, false, |ui| label_with_note(ui, "Close idle agents after", "Frees their memory; the next message picks up where they left off"), |ui| {
                        choice(ui, &mut next.idle_minutes, &[(5, "5 min"), (10, "10 min"), (30, "30 min")]);
                    });
                });
                section(ui, "Delegation", |ui| {
                    setting(ui, true, |ui| label_with_note(ui, "Workers per thread", "How many agents one thread can run at once"), |ui| {
                        choice(ui, &mut next.max_workers, &[(2, "2"), (4, "4"), (8, "8")]);
                    });
                    setting(ui, false, |ui| label_with_note(ui, "Move work to Claude", "When your Codex plan window is this full"), |ui| {
                        choice(ui, &mut next.codex_fallback, &[(80, "80%"), (90, "90%"), (0, "Never")]);
                    });
                });
                if next != self.core.lock().settings {
                    self.core.save_settings(next);
                }

                section(ui, "Tiers", |ui| {
                    let small = crate::codex::codex_model(&self.core, "small");
                    let st = self.core.lock();
                    let small = if small != "default" {
                        model_label(&st, &small)
                    } else {
                        st.codex_models
                            .iter()
                            .find(|(id, _)| id.contains("luna") || id.contains("terra"))
                            .map_or_else(|| "A cheap Codex model".to_string(), |(_, name)| name.clone())
                    };
                    drop(st);
                    for (i, (tier, provider, model, use_for)) in [
                        ("Small", Provider::Codex, format!("{small} · High"), "Search, renames, running tests"),
                        ("Medium", Provider::Claude, "Sonnet 5.5 · Medium".to_string(), "Normal multi-file work, the default"),
                        ("Large", Provider::Claude, "Opus 5.5 · High".to_string(), "Design, hard bugs, anything that failed"),
                    ]
                    .into_iter()
                    .enumerate()
                    {
                        setting(ui, i == 0, |ui| label_with_note(ui, tier, use_for), |ui| {
                            ui.add(provider_logo(provider, 14.0));
                            ui.add(egui::Label::new(RichText::new(model).color(p().muted)).truncate());
                        });
                    }
                });
                ui.add_space(8.0);
                ui.label(RichText::new("Agents choose the tier when they hand off work; leo picks the model. Small work moves to Claude when your Codex window is nearly used.").size(12.0).color(p().faint));

                        }
                        3 => {
                section(ui, "Shortcuts", |ui| {
                    for (i, (keys, what)) in [
                        ("⌘N", "New thread"),
                        ("⌘O", "Open project"),
                        ("⌘↵", "Send"),
                        ("esc", "Stop the running turn"),
                        ("⌘J", "Next agent waiting for you"),
                        ("⌘D", "Changes"),
                        ("⌃`", "Terminal"),
                        ("⌘,", "Settings"),
                    ]
                    .into_iter()
                    .enumerate()
                    {
                        if i > 0 {
                            let r = ui.cursor();
                            ui.painter().hline(r.x_range(), r.min.y, Stroke::new(1.0, p().line));
                        }
                        ui.horizontal(|ui| {
                            ui.set_min_height(40.0);
                            ui.label(RichText::new(what).color(p().text));
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| keycap(ui, keys));
                        });
                    }
                });

                        }
                        _ => {
                section(ui, "About", |ui| {
                    setting(ui, true, |ui| label_with_note(ui, "leo", &format!("Version {}", env!("CARGO_PKG_VERSION"))), |ui| {
                        blot(ui, 18.0, p().text);
                    });
                    let dir = crate::store::Store::default_dir();
                    setting(
                        ui,
                        false,
                        |ui| {
                            ui.vertical(|ui| {
                                ui.spacing_mut().item_spacing.y = 3.0;
                                ui.label(RichText::new("Data folder").color(p().text));
                                ui.add(egui::Label::new(RichText::new(dir.to_string_lossy()).size(12.0).color(p().faint)).truncate());
                            });
                        },
                        |ui| {
                            if ui.button("Show in Finder").clicked() {
                                let _ = std::process::Command::new("open").arg(&dir).spawn().map(|mut c| std::thread::spawn(move || c.wait()));
                            }
                        },
                    );
                });
                        }
                    }
                });
            });
        }
    }
}
