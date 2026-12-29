use super::*;
use egui::{AtomExt as _, Button, Label, Modifiers};

const WIDTH: f32 = 540.0;
const HEIGHT: f32 = 288.0;
const RAIL: f32 = 36.0;
const EFFORTS: f32 = 160.0;
const KEYS: [Key; 9] = [Key::Num1, Key::Num2, Key::Num3, Key::Num4, Key::Num5, Key::Num6, Key::Num7, Key::Num8, Key::Num9];

type Model = (Provider, String, String);

#[derive(Clone, Default)]
struct View {
    favorites: bool,
    auto: bool,
    tab: Option<Provider>,
    query: String,
    focus: bool,
}

fn catalog(st: &State) -> Vec<Model> {
    let owned = |provider, list: &[(&str, &str)]| {
        list.iter().map(|(id, name)| (provider, id.to_string(), name.to_string())).collect::<Vec<Model>>()
    };
    let listed = |provider, list: &[(String, String)]| {
        list.iter().map(|(id, name)| (provider, id.clone(), name.clone())).collect::<Vec<Model>>()
    };
    Provider::ALL
        .into_iter()
        .filter(|&provider| st.settings.prefs(provider).enabled)
        .flat_map(|provider| match provider {
            Provider::Claude => owned(provider, CLAUDE_MODELS),
            Provider::Codex => listed(provider, &st.codex_models),
            Provider::Agy if st.agy_models.is_empty() => owned(provider, AGY_MODELS),
            Provider::Agy => listed(provider, &st.agy_models),
        })
        .collect()
}

fn visible<'a>(models: &'a [Model], view: &View, favorites: &[String]) -> Vec<&'a Model> {
    let query = view.query.trim().to_lowercase();
    models
        .iter()
        .filter(|(provider, id, name)| {
            if !query.is_empty() {
                name.to_lowercase().contains(&query) || provider.short_label().to_lowercase().contains(&query)
            } else if view.favorites {
                favorites.contains(id)
            } else {
                view.tab == Some(*provider)
            }
        })
        .collect()
}

fn text(value: &str, color: Color32) -> Label {
    Label::new(RichText::new(value).color(color)).selectable(false)
}

impl App {
    pub(super) fn model_picker(&mut self, ui: &mut Ui) {
        self.model_menu(ui, true);
    }

    pub(super) fn model_menu(&mut self, ui: &mut Ui, approvals: bool) {
        if !self.provider.efforts().contains(&self.effort.as_str()) {
            self.effort = "high".into();
        }
        let (label, codex_enabled, agy_enabled) = {
            let st = self.core.lock();
            (model_label(&st, &self.model), st.settings.codex.enabled, st.settings.agy.enabled)
        };
        let name = RichText::new(&label).color(p().text).atom_shrink(true);
        let caret = ico(icon::CARET_DOWN).color(p().muted);
        let button = if self.model == AUTO {
            Button::new((ico(icon::SHUFFLE).color(p().muted), name, caret))
        } else {
            Button::new((provider_logo(self.provider, 14.0), name, RichText::new(effort_label(&self.effort)).color(p().muted), caret))
        };
        let chip = ui.add(button.truncate().frame_when_inactive(false).corner_radius(8));
        chip.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, chip.enabled(), format!("Choose model · {label}")));
        self.hot.insert("model-chip", chip.rect);
        if chip.clicked() {
            let view = View { auto: self.model == AUTO, tab: Some(self.provider), focus: true, ..Default::default() };
            ui.data_mut(|d| d.insert_temp(chip.id, view));
            if codex_enabled {
                crate::codex::load_models(&self.core);
            }
            if agy_enabled {
                crate::agy::load_models(&self.core);
            }
        }
        let open = egui::Popup::menu(&chip)
            .frame(Frame::popup(ui.style()).inner_margin(12))
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
            .show(|ui| self.picker_panel(ui, chip.id, approvals))
            .is_some();
        if !open {
            chip.on_hover_text(label);
        }
    }

    fn picker_panel(&mut self, ui: &mut Ui, id: egui::Id, approvals: bool) {
        let (mut models, mut settings, walled, agy) = {
            let st = self.core.lock();
            let thread = self.thread.as_ref().filter(|_| !self.show_settings).and_then(|id| st.thread(id));
            (catalog(&st), st.settings.clone(), thread.is_some_and(|t| t.walled), thread.is_none_or(|t| t.allows(Provider::Agy)))
        };
        if !agy {
            models.retain(|(provider, ..)| *provider != Provider::Agy);
            settings.agy.enabled = false;
        }
        let mut view: View = ui.data(|d| d.get_temp(id)).unwrap_or_default();
        menu_rows(ui);
        let width = (ui.ctx().content_rect().width() - 48.0).clamp(240.0, WIDTH);
        let narrow = width < 450.0;
        ui.set_width(width);
        ui.horizontal_top(|ui| {
            ui.set_height(HEIGHT);
            ui.vertical(|ui| {
                ui.set_width(RAIL);
                self.picker_rail(ui, &settings, &mut view);
            });
            ui.separator();
            let efforts = !narrow && !view.auto && self.model != AUTO;
            let list = width - RAIL - if efforts { EFFORTS + 40.0 } else { 24.0 };
            ui.vertical(|ui| {
                ui.set_width(list);
                self.picker_list(ui, &models, &settings, &mut view);
            });
            if efforts {
                ui.separator();
                ui.vertical(|ui| {
                    ui.set_width(EFFORTS);
                    self.picker_efforts(ui, &settings);
                });
            }
        });
        if narrow && !view.auto && self.model != AUTO {
            ui.separator();
            ui.horizontal(|ui| {
                ui.label(tag("Reasoning"));
                ui.menu_button(effort_label(&self.effort), |ui| {
                    ui.set_width(EFFORTS);
                    self.picker_efforts(ui, &settings);
                });
            });
        }
        if approvals {
            ui.separator();
            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui| {
                ui.add(text("Approvals · all threads", p().muted));
                let mut autonomous = settings.autonomous;
                let area = ui.scope(|ui| segmented(ui, &mut autonomous, &[(false, "Ask first"), (true, "Run freely")], Some("Approvals for all threads")));
                self.hot.insert("picker-approvals", area.response.rect);
                if area.inner {
                    self.change_settings(|s| s.autonomous = autonomous);
                }
                let project = self.project.as_ref().filter(|_| !self.show_settings && !walled).and_then(|id| self.core.lock().project(id)?.overrides.autonomous);
                let note = match project {
                    Some(true) => "This project runs freely",
                    Some(false) => "This project asks first",
                    None if autonomous && !walled => "Destructive commands are refused",
                    None => "Risky commands wait for you",
                };
                if project.is_some() {
                    ui.label(tag(note));
                } else {
                    info(ui, note);
                }
            });
        }
        ui.data_mut(|d| d.insert_temp(id, view));
    }

    fn picker_rail(&mut self, ui: &mut Ui, settings: &crate::state::Settings, view: &mut View) {
        let searching = !view.query.trim().is_empty();
        let star = row_of(ui, RAIL, "Favorites", view.favorites && !view.auto && !searching, 0.0, |ui| {
            ui.add(Label::new(ico(icon::STAR).color(p().muted)).selectable(false));
        });
        self.hot.insert("picker-favorites", star.rect);
        if star.on_hover_text("Favorites").clicked() {
            (view.favorites, view.auto, view.focus) = (true, false, true);
            view.query.clear();
        }
        ui.separator();
        if !settings.auto_providers().is_empty() {
            let auto = row_of(ui, RAIL, "Auto", view.auto && !searching, 0.0, |ui| {
                ui.add(Label::new(ico(icon::SHUFFLE).color(p().muted)).selectable(false));
            });
            self.hot.insert("picker-auto", auto.rect);
            if auto.on_hover_text("Auto").clicked() {
                (view.favorites, view.auto, view.focus) = (false, true, true);
                view.query.clear();
            }
        }
        for provider in Provider::ALL.into_iter().filter(|&provider| settings.prefs(provider).enabled) {
            let selected = !view.favorites && !view.auto && !searching && view.tab == Some(provider);
            let tab = row_of(ui, RAIL, provider.short_label(), selected, 0.0, |ui| {
                ui.add(provider_logo(provider, 18.0));
            });
            let hot = match provider {
                Provider::Claude => "picker-claude",
                Provider::Codex => "picker-codex",
                Provider::Agy => "picker-agy",
            };
            self.hot.insert(hot, tab.rect);
            if tab.on_hover_text(provider.short_label()).clicked() {
                (view.favorites, view.auto, view.focus) = (false, false, true);
                view.tab = Some(provider);
                view.query.clear();
            }
        }
        let add = row_of(ui, RAIL, "Providers", false, 0.0, |ui| {
            ui.add(Label::new(ico(icon::PLUS).color(p().muted)).selectable(false));
        });
        if add.on_hover_text("Set up providers").clicked() {
            if !self.show_settings {
                self.toggle_settings();
            }
            self.settings_tab = 1;
            ui.close();
        }
    }

    fn picker_list(&mut self, ui: &mut Ui, models: &[Model], settings: &crate::state::Settings, view: &mut View) {
        let search = ui.add(text_field(egui::TextEdit::singleline(&mut view.query)).hint_text("Search models").desired_width(f32::INFINITY));
        ui.add_space(4.0);
        if std::mem::take(&mut view.focus) {
            search.request_focus();
        }
        if view.auto && view.query.trim().is_empty() {
            self.picker_auto(ui, settings);
            return;
        }
        let shown = visible(models, view, &settings.favorite_models);
        let numbered = KEYS.iter().take(shown.len()).position(|&key| ui.input_mut(|i| i.consume_key(Modifiers::COMMAND, key)));
        if let Some(index) = numbered {
            self.pick_model(shown[index]);
            ui.close();
        }
        egui::ScrollArea::vertical().auto_shrink(false).max_height(ui.available_height()).show(ui, |ui| {
            if shown.is_empty() {
                let why = if !view.query.trim().is_empty() {
                    "No model matches"
                } else if view.favorites {
                    "Star a model to keep it here"
                } else if view.tab.is_some_and(|tab| settings.prefs(tab).enabled) {
                    "Loading models…"
                } else {
                    "No providers enabled"
                };
                ui.horizontal(|ui| {
                    if why == "Loading models…" {
                        blot(ui, 14.0, p().agent);
                    }
                    ui.add(text(why, p().muted).wrap());
                });
            }
            for (index, model) in shown.iter().enumerate() {
                let (provider, id, name) = *model;
                let selected = self.provider == *provider && self.model == *id;
                let favorite = settings.favorite_models.contains(id);
                let mut star = false;
                let row = row_of(ui, 32.0, name, selected, 0.0, |ui| {
                    ui.add(provider_logo(*provider, 14.0));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let tip = if favorite { "Remove from favorites" } else { "Add to favorites" };
                        let glyph = ico(icon::STAR).color(if favorite { p().warn } else { p().faint });
                        ui.spacing_mut().button_padding = egui::vec2(5.0, 4.0);
                        ui.spacing_mut().interact_size.y = 26.0;
                        let button = ui.add(Button::new(glyph).frame_when_inactive(false)).on_hover_text(tip);
                        button.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, format!("{tip} · {name}")));
                        if index == 0 {
                            self.hot.insert("picker-star", button.rect);
                        }
                        star = button.clicked();
                        if selected {
                            ui.add(Label::new(ico(icon::CHECK).color(p().muted)).selectable(false));
                        }
                        ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                            ui.add(text(name, p().text).truncate()).on_hover_text(name);
                        });
                    });
                });
                view.focus |= star || row.clicked();
                if star {
                    self.change_settings(|s| {
                        if favorite {
                            s.favorite_models.retain(|m| m != id);
                        } else {
                            s.favorite_models.push(id.clone());
                        }
                    });
                } else if row.clicked() {
                    self.pick_model(model);
                }
            }
        });
    }

    fn picker_auto(&mut self, ui: &mut Ui, settings: &crate::state::Settings) {
        let selected = self.model == AUTO;
        let row = row_of(ui, 48.0, "Auto", selected, 4.0, |ui| {
            ui.add(Label::new(ico(icon::SHUFFLE).color(p().muted)).selectable(false));
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 2.0;
                ui.add_space(8.0);
                ui.add(text("Auto", p().text));
                ui.add(Label::new(RichText::new("Pick a model per job").size(12.0).color(p().muted)).selectable(false).truncate());
            });
            if selected {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.add(Label::new(ico(icon::CHECK).color(p().muted)).selectable(false));
                });
            }
        });
        self.hot.insert("picker-auto-row", row.rect);
        if row.clicked() {
            if let Some(&first) = settings.auto_providers().first() {
                (self.provider, self.model) = (first, AUTO.into());
                if !first.efforts().contains(&self.effort.as_str()) {
                    self.effort = "high".into();
                }
            }
            ui.close();
        }
    }

    fn picker_efforts(&mut self, ui: &mut Ui, settings: &crate::state::Settings) {
        ui.add(text("Reasoning", p().muted));
        let own = &settings.prefs(self.provider).effort;
        let default = if own.is_empty() && self.provider == settings.provider() { &settings.effort } else { own };
        for &effort in self.provider.efforts() {
            let selected = self.effort == effort;
            let row = row_of(ui, 30.0, &effort_label(effort), selected, 0.0, |ui| {
                ui.add(text(&effort_label(effort), p().text));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if selected {
                        ui.add(Label::new(ico(icon::CHECK).color(p().muted)).selectable(false));
                    } else if default == effort {
                        ui.add(text("Default", p().faint));
                    }
                });
            });
            if row.clicked() {
                self.effort = effort.to_string();
                ui.close();
            }
        }
    }

    fn pick_model(&mut self, (provider, id, _): &Model) {
        self.provider = *provider;
        self.model = id.clone();
        if !provider.efforts().contains(&self.effort.as_str()) {
            self.effort = "high".into();
        }
    }

    fn change_settings(&self, change: impl FnOnce(&mut crate::state::Settings)) {
        let mut settings = self.core.lock().settings.clone();
        change(&mut settings);
        self.core.save_settings(settings);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_list_follows_the_tab_the_favorites_and_the_search() {
        let model = |provider, id: &str, name: &str| (provider, id.to_string(), name.to_string());
        let models = [model(Provider::Claude, "a", "Opus"), model(Provider::Claude, "b", "Sonnet"), model(Provider::Codex, "c", "Luna")];
        let favorites = ["c".to_string(), "a".to_string()];
        let ids = |view: View| visible(&models, &view, &favorites).iter().map(|m| m.1.as_str()).collect::<Vec<_>>();
        assert_eq!(ids(View { tab: Some(Provider::Claude), ..Default::default() }), ["a", "b"]);
        assert_eq!(ids(View { tab: Some(Provider::Claude), favorites: true, ..Default::default() }), ["a", "c"]);
        assert_eq!(ids(View { favorites: true, query: " lun ".into(), ..Default::default() }), ["c"]);
        assert_eq!(ids(View { query: "claude".into(), ..Default::default() }), ["a", "b"]);
        assert!(ids(View::default()).is_empty());
    }
}
