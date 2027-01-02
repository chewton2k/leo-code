use super::*;
use crate::options::{self, Choice, Extra};
use egui::{AtomExt as _, Button, Label, Modifiers};

const WIDTH: f32 = 616.0;
const LEVELS: f32 = 214.0;
const BESIDE: f32 = 528.0;
const GUTTER: f32 = 24.0;
const ONE_LINE: f32 = 580.0;
const HEIGHT: f32 = 340.0;
const STACKED: f32 = 176.0;
const LEVEL_ROW: f32 = MENU_ROW;
const ROW_GAP: f32 = 1.0;
const RAIL: f32 = 36.0;
pub(super) const KEYS: [Key; 9] = [Key::Num1, Key::Num2, Key::Num3, Key::Num4, Key::Num5, Key::Num6, Key::Num7, Key::Num8, Key::Num9];

type Model = (Provider, String, String);

#[derive(Clone, Default)]
struct View {
    favorites: bool,
    auto: bool,
    tab: Option<Provider>,
    query: String,
    focus: bool,
}

pub(super) fn catalog(st: &State) -> Vec<Model> {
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
            Provider::Copilot => listed(provider, &crate::copilot::models(st)),
            Provider::Agy => listed(provider, &st.agy_models),
        })
        .collect()
}

fn matches((provider, _, name): &Model, query: &str) -> bool {
    name.to_lowercase().contains(query) || provider.short_label().to_lowercase().contains(query)
}

fn hidden_matches(hidden: &[Model], query: &str) -> Option<String> {
    let query = query.trim().to_lowercase();
    match hidden.iter().filter(|model| !query.is_empty() && matches(model, &query)).count() {
        0 => None,
        1 => Some("1 hidden model matches".into()),
        n => Some(format!("{n} hidden models match")),
    }
}

fn visible<'a>(models: &'a [Model], view: &View, favorites: &[String]) -> Vec<&'a Model> {
    let query = view.query.trim().to_lowercase();
    models
        .iter()
        .filter(|model| {
            let (provider, id, _) = model;
            if !query.is_empty() {
                matches(model, &query)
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

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Approve<'a> {
    Hidden,
    Everywhere,
    Draft,
    Second,
    Thread(&'a str),
}

impl Approve<'_> {
    fn drafting(self) -> bool {
        matches!(self, Approve::Draft | Approve::Second)
    }
}

impl App {
    pub(super) fn model_menu(&mut self, ui: &mut Ui, approve: Approve, allowed: &[Provider]) {
        let (label, codex_enabled, agy_enabled, word, busy) = {
            let st = self.core.lock();
            self.effort = st.fit_effort(self.provider, &self.model, &self.effort);
            let thread = if let Approve::Thread(id) = approve { st.thread(id) } else { None };
            let word = match self.drafted(approve) {
                Some(false) => Some("Asks first"),
                Some(true) if self.project.as_deref().is_some_and(|id| !st.project_asks(id)) => Some("Runs freely"),
                _ => thread.and_then(|t| st.approval_word(t)),
            };
            (crate::core::picked_name(&st, self.provider, &self.model), st.settings.codex.enabled, st.settings.agy.enabled, word, thread.is_some_and(Thread::busy))
        };
        if self.model == AUTO && agy_enabled && !self.draft.is_empty() {
            crate::agy::refresh_for_auto(&self.core);
        }
        let (mut level, fast) = self.level_and_speed(approve);
        let name = RichText::new(&label).color(p().text).atom_shrink(true);
        let caret = ico(icon::CARET_DOWN).color(p().muted);
        let mut parts = egui::Atoms::default();
        if self.model == AUTO {
            parts.push_right(ico(icon::SHUFFLE).color(p().muted));
            parts.push_right(name);
        } else {
            parts.push_right(provider_logo(self.provider, 14.0));
            parts.push_right(name);
            parts.push_right(RichText::new(&level).color(p().muted));
        }
        if let Some(fast) = &fast {
            parts.push_right(ico(icon::LIGHTNING).color(p().muted));
            level = format!("{level} · {fast}");
        }
        if let Some(word) = word {
            parts.push_right(RichText::new(word).color(p().faint));
        }
        parts.push_right(caret);
        let chip = ui.add(Button::new(parts).truncate().frame_when_inactive(false).corner_radius(8));
        chip.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, chip.enabled(), [Some("Choose model"), Some(label.as_str()), Some(level.as_str()).filter(|level| !level.is_empty()), word].into_iter().flatten().collect::<Vec<_>>().join(" · ")));
        self.hot.insert("model-chip", chip.rect);
        if chip.clicked() {
            let view = View { auto: self.model == AUTO, tab: Some(self.provider), focus: true, ..Default::default() };
            ui.data_mut(|d| d.insert_temp(chip.id, view));
            if codex_enabled && allowed.contains(&Provider::Codex) {
                crate::codex::load_models(&self.core);
            }
            if allowed.contains(&Provider::Copilot) && self.core.lock().settings.copilot.enabled {
                self.core.load_usage(Provider::ALL.map(|p| p == Provider::Copilot));
            }
            if agy_enabled && allowed.contains(&Provider::Agy) {
                crate::agy::load_models(&self.core);
            }
        }
        let open = egui::Popup::menu(&chip)
            .frame(Frame::popup(ui.style()).inner_margin(8))
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
            .show(|ui| self.picker_panel(ui, chip.id, approve, busy, allowed))
            .is_some();
        if !open {
            chip.on_hover_text(label);
        }
    }

    fn picker_panel(&mut self, ui: &mut Ui, id: egui::Id, approve: Approve, busy: bool, allowed: &[Provider]) {
        let (mut models, mut settings, own) = {
            let st = self.core.lock();
            let thread = self.thread.as_ref().filter(|_| !self.show_settings).and_then(|id| st.thread(id));
            (catalog(&st), st.settings.clone(), thread.map(|t| (t.provider, t.model.clone())))
        };
        for by in Provider::ALL {
            if !allowed.contains(&by) {
                settings.prefs_mut(by).enabled = false;
            }
        }
        models.retain(|(by, ..)| settings.prefs(*by).enabled);
        let in_use = |by: Provider, id: &str| self.provider == by && self.model == id || own.as_ref().is_some_and(|(p, m)| *p == by && m == id);
        let (hidden, models): (Vec<Model>, Vec<Model>) = models.into_iter().partition(|(by, id, _)| settings.left_out(*by, id) && !in_use(*by, id));
        let mut view: View = ui.data(|d| d.get_temp(id)).unwrap_or_default();
        menu_rows(ui);
        let width = (ui.ctx().content_rect().width() - 48.0).clamp(240.0, WIDTH);
        ui.set_width(width);
        let leveled = self.levels_for(approve, &models, &settings, &view).is_some();
        let height = (ui.ctx().content_rect().height() - 200.0).clamp(STACKED, HEIGHT);
        let (beside, stacked) = (width >= BESIDE && leveled, width < BESIDE && leveled);
        let side = if beside { LEVELS + GUTTER } else { 0.0 };
        let choose = ui.add_enabled_ui(!busy, |ui| {
            ui.horizontal_top(|ui| {
                ui.set_height(if stacked { STACKED } else { height });
                ui.vertical(|ui| {
                    ui.set_width(RAIL);
                    self.picker_rail(ui, &settings, &mut view);
                });
                ui.separator();
                ui.vertical(|ui| {
                    ui.set_width(width - RAIL - GUTTER - side);
                    self.picker_list(ui, &models, &hidden, &settings, &mut view);
                });
                if beside {
                    ui.separator();
                    ui.vertical(|ui| {
                        ui.set_width(LEVELS);
                        if let Some(provider) = self.levels_for(approve, &models, &settings, &view) {
                            self.picker_levels(ui, approve, &models, &settings, provider);
                        }
                    });
                }
            });
            if let Some(provider) = self.levels_for(approve, &models, &settings, &view).filter(|_| !beside) {
                ui.separator();
                ui.allocate_ui(egui::vec2(width, height - STACKED + 2.0 * LEVEL_ROW), |ui| self.picker_levels(ui, approve, &models, &settings, provider));
            }
        });
        choose.response.on_disabled_hover_text("Change the model after this turn");
        if approve != Approve::Hidden {
            ui.separator();
            ui.add_space(2.0);
            self.picker_approvals(ui, approve, settings.autonomous, width);
        }
        ui.data_mut(|d| d.insert_temp(id, view));
    }

    fn drafted(&self, approve: Approve) -> Option<bool> {
        self.project.as_ref().filter(|_| approve.drafting()).and_then(|id| self.approval_picks.get(id).copied())
    }

    fn picker_approvals(&mut self, ui: &mut Ui, approve: Approve, everywhere: bool, width: f32) {
        let (own, off, walled, project) = {
            let st = self.core.lock();
            let thread = match approve {
                Approve::Thread(id) => Some(id),
                _ => self.thread.as_deref().filter(|_| !self.show_settings),
            }
            .and_then(|id| st.thread(id));
            let project = match approve {
                Approve::Thread(_) => thread.map(|t| t.project.as_str()),
                _ => self.project.as_deref().filter(|_| !self.show_settings),
            };
            let walled = thread.is_some_and(|t| t.walled || t.project.is_empty()) || approve.drafting() && self.project.as_deref() == Some("");
            let own = match approve {
                Approve::Thread(_) => thread.filter(|t| !t.is_worker()).map(|t| t.approvals),
                Approve::Draft | Approve::Second => Some(self.drafted(approve)),
                _ => None,
            };
            let asks = project.filter(|id| st.project_asks(id)).map(|_| "This project asks first");
            let off = thread.and_then(|t| st.own_rules(t)).or(asks);
            (own, off, walled, project.filter(|_| !walled).and_then(|id| st.over(id, |o| o.autonomous)))
        };
        let note = match project {
            Some(true) => "This project runs freely",
            Some(false) => "This project asks first",
            None if everywhere && !walled => "Asks before a command that could lose work",
            None => "Risky commands wait for you",
        };
        let Some(own) = own else {
            ui.horizontal(|ui| {
                ui.add_space(8.0);
                ui.add(text("Approvals, all threads", p().muted));
                if project.is_none() {
                    info(ui, note);
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| self.approvals_everywhere(ui, everywhere));
            });
            if project.is_some() {
                ui.label(tag(note));
            }
            return;
        };
        let mut mode = own.filter(|free| !free || off.is_none());
        let this_label = |ui: &mut Ui| {
            ui.add_space(8.0);
            ui.add(text("This thread", p().muted));
            info(ui, "Ask first waits for risky commands, not for every one");
        };
        let mut this_thread = |app: &mut Self, ui: &mut Ui| {
            if walled {
                ui.add(text("Always asks", p().text));
                return;
            }
            let options = [(None, "Same"), (Some(false), "Ask first"), (Some(true), "Run freely")];
            let area = ui.scope(|ui| segmented_without(ui, &mut mode, &options, "Approvals for this thread", off.map(|why| (Some(true), why))));
            app.hot.insert("picker-thread-approvals", area.response.rect);
            if !area.inner {
                return;
            }
            match (approve, mode, app.project.clone()) {
                (Approve::Thread(id), ..) => {
                    app.core.set_approvals(id, mode);
                }
                (_, Some(free), Some(project)) => {
                    app.approval_picks.insert(project, free);
                }
                (_, None, Some(project)) => {
                    app.approval_picks.remove(&project);
                }
                _ => {}
            }
        };
        let all_threads = |app: &mut Self, ui: &mut Ui| {
            if project.is_some() {
                ui.add(text(note, p().faint).truncate());
            } else {
                app.approvals_everywhere(ui, everywhere);
            }
        };
        if width >= ONE_LINE {
            ui.horizontal(|ui| {
                this_label(ui);
                this_thread(self, ui);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    all_threads(self, ui);
                    ui.add(text("All threads", p().muted));
                });
            });
            return;
        }
        ui.horizontal(|ui| {
            this_label(ui);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| this_thread(self, ui));
        });
        ui.horizontal(|ui| {
            ui.add_space(8.0);
            ui.add(text("All threads", p().muted));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| all_threads(self, ui));
        });
    }

    fn approvals_everywhere(&mut self, ui: &mut Ui, mut autonomous: bool) {
        let area = ui.scope(|ui| segmented(ui, &mut autonomous, &[(false, "Ask first"), (true, "Run freely")], Some("Approvals for all threads")));
        self.hot.insert("picker-approvals", area.response.rect);
        if area.inner {
            self.change_settings(|s| s.autonomous = autonomous);
        }
    }

    fn levels_for(&self, approve: Approve, models: &[Model], settings: &crate::state::Settings, view: &View) -> Option<Provider> {
        self.provider_in_view(view).filter(|&provider| {
            let model = self.effort_model(models, settings, provider);
            !self.core.lock().efforts(provider, &model).is_empty() || !self.offered(approve, provider, &model).is_empty()
        })
    }

    fn provider_in_view(&self, view: &View) -> Option<Provider> {
        let searching = !view.query.trim().is_empty();
        if view.auto && !searching {
            return None;
        }
        view.tab.filter(|_| !view.favorites && !searching).or((self.model != AUTO).then_some(self.provider))
    }

    fn chosen(&self, provider: Provider) -> bool {
        self.model != AUTO && self.provider == provider
    }

    fn pick_auto(&mut self, settings: &crate::state::Settings) {
        if let Some(&first) = settings.auto_providers().first() {
            (self.provider, self.model) = (first, AUTO.into());
            self.effort = self.core.lock().fit_effort(first, AUTO, &self.effort);
        }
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
                self.pick_auto(settings);
                ui.close();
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
                Provider::Copilot => "picker-copilot",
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

    fn picker_list(&mut self, ui: &mut Ui, models: &[Model], hidden: &[Model], settings: &crate::state::Settings, view: &mut View) {
        let search = ui.horizontal(|ui| {
            ui.add_space(8.0);
            ui.add(Label::new(ico(icon::MAGNIFYING_GLASS).color(p().muted)).selectable(false));
            ui.add(egui::TextEdit::singleline(&mut view.query).frame(Frame::NONE).hint_text("Search models").desired_width(f32::INFINITY))
        }).inner;
        ui.separator();
        if ui.is_enabled() && std::mem::take(&mut view.focus) {
            search.request_focus();
        }
        if view.auto && view.query.trim().is_empty() {
            self.picker_auto(ui, settings);
            return;
        }
        let shown = visible(models, view, &settings.favorite_models);
        let numbered = KEYS.iter().take(if ui.is_enabled() { shown.len() } else { 0 }).position(|&key| ui.input_mut(|i| i.consume_key(Modifiers::COMMAND, key)));
        if let Some(index) = numbered {
            self.pick_model(shown[index]);
            ui.close();
        }
        egui::ScrollArea::vertical().auto_shrink(false).max_height(ui.available_height()).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = ROW_GAP;
            let lost = hidden_matches(hidden, &view.query);
            if shown.is_empty() && lost.is_none() {
                let why = if !view.query.trim().is_empty() {
                    "No model matches"
                } else if view.favorites {
                    "Star a model to keep it here"
                } else if view.tab.is_some_and(|tab| hidden.iter().any(|(by, ..)| *by == tab)) {
                    "Every model is hidden in Settings"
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
                let hidden = settings.hidden(*provider, id);
                let mut star = false;
                let row = row_of(ui, MENU_ROW, name, selected, 0.0, |ui| {
                    ui.add(provider_logo(*provider, 14.0));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let tip = if hidden { "Hidden in Settings" } else if favorite { "Remove from favorites" } else { "Add to favorites" };
                        let glyph = ico(icon::STAR).color(if favorite { p().warn } else { p().faint });
                        ui.spacing_mut().button_padding = egui::vec2(5.0, 4.0);
                        ui.spacing_mut().interact_size.y = 26.0;
                        let button = ui.add_enabled(!hidden, Button::new(glyph).frame_when_inactive(false)).on_hover_text(tip).on_disabled_hover_text(tip);
                        button.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, !hidden, format!("{tip} · {name}")));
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
                    (view.auto, view.tab) = (false, Some(*provider));
                }
                if index == 0 {
                    self.hot.insert("picker-model", row.rect);
                }
            }
            if let Some(lost) = lost {
                ui.horizontal(|ui| {
                    ui.add_space(8.0);
                    ui.add(text(&lost, p().faint).wrap());
                });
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
            self.pick_auto(settings);
            ui.close();
        }
    }

    fn level_list(&self, settings: &crate::state::Settings, provider: Provider, model: &str) -> (Vec<Choice>, String) {
        let own = &settings.prefs(provider).effort;
        let own = if own.is_empty() && provider == settings.provider() { &settings.effort } else { own };
        let st = self.core.lock();
        (st.offer(provider, model).efforts, st.fit_effort(provider, model, own))
    }

    fn picker_levels(&mut self, ui: &mut Ui, approve: Approve, models: &[Model], settings: &crate::state::Settings, provider: Provider) {
        let model = self.effort_model(models, settings, provider);
        let (efforts, default) = self.level_list(settings, provider, &model);
        let (ultra, offered): (Vec<_>, Vec<_>) = self.offered(approve, provider, &model).into_iter().partition(|(extra, _)| extra.id == options::ULTRACODE);
        let ultra = ultra.into_iter().next();
        let ultra_on = ultra.as_ref().is_some_and(|(_, value)| value == options::ON);
        ui.horizontal(|ui| {
            ui.add_space(8.0);
            ui.add(text(if efforts.is_empty() { "Options" } else { "Reasoning" }, p().muted));
        });
        ui.separator();
        let mut picked: Option<(String, String)> = None;
        let mut level = None;
        let unset = matches!(approve, Approve::Thread(id) if self.core.lock().thread(id).is_some_and(|t| t.effort.is_none()));
        let pinned = egui::Id::new("picker-pinned-options");
        let below: f32 = ui.data(|d| d.get_temp(pinned)).filter(|_| !offered.is_empty()).unwrap_or_default();
        egui::ScrollArea::vertical().id_salt("picker-levels").auto_shrink([false, true]).max_height((ui.available_height() - below).max(LEVEL_ROW)).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = ROW_GAP;
            let area = ui.scope(|ui| {
                for effort in &efforts {
                    let on = self.chosen(provider) && !ultra_on && self.effort == effort.id;
                    if level_row(ui, effort, on, if effort.id == default { "Default" } else { "" }, None).clicked() && (!on || unset) {
                        level = Some(effort.id.clone());
                    }
                }
            });
            if !efforts.is_empty() {
                self.hot.insert("picker-efforts", area.response.rect);
            }
            if let Some((extra, _)) = &ultra {
                let on = self.chosen(provider) && ultra_on;
                let row = level_row(ui, &Choice::new(&extra.id, &extra.label, &extra.note), on, "Extra High", Some(icon::TREE_STRUCTURE));
                self.hot.insert("picker-ultracode", row.rect);
                if row.clicked() && !on {
                    picked = Some((extra.id.clone(), options::ON.into()));
                }
            }
        });
        let options = ui.scope(|ui| {
            if !offered.is_empty() && !efforts.is_empty() {
                ui.separator();
            }
            for (extra, value) in &offered {
                picked = self.option_row(ui, extra, value).map(|value| (extra.id.clone(), value)).or(picked.take());
            }
        });
        let height = options.response.rect.height() + ui.spacing().item_spacing.y;
        if !offered.is_empty() && height != below {
            ui.data_mut(|d| d.insert_temp(pinned, height));
            ui.ctx().request_repaint();
        }
        if level.is_none() && picked.is_none() || !self.chosen(provider) && !self.pick_listed(models, provider, &model) {
            return;
        }
        let closes = level.is_some() || picked.as_ref().is_some_and(|(option, _)| option == options::ULTRACODE);
        let leveled = level.is_some();
        if let Some(level) = level {
            self.effort = level;
            picked = ultra_on.then(|| (options::ULTRACODE.into(), String::new()));
        }
        self.keep_picks(approve, leveled, picked);
        if closes {
            ui.close();
        }
    }

    fn offered(&self, approve: Approve, provider: Provider, model: &str) -> Vec<(Extra, String)> {
        if model == AUTO {
            return vec![];
        }
        let foreign = matches!(approve, Approve::Draft | Approve::Second) && self.picked().is_some_and(|picked| picked.from.fork);
        let st = self.core.lock();
        let (extras, picks) = match approve {
            Approve::Draft => (st.offer(provider, model).extras, st.last_picks(model)),
            Approve::Second => {
                let extras = st.offer(provider, model).extras;
                drop(st);
                (extras, self.second_options(model))
            }
            Approve::Thread(id) => match st.thread(id) {
                Some(t) => (st.extras_with(t, provider, model), st.picks_on(id, provider, model)),
                None => return vec![],
            },
            _ => return vec![],
        };
        extras
            .into_iter()
            .filter(|extra| extra.choices.len() != 1 && !(foreign && matches!(extra.id.as_str(), options::ULTRACODE | options::CYBER)))
            .map(|extra| {
                let value = extra.value(&picks);
                (extra, value)
            })
            .collect()
    }

    fn level_and_speed(&self, approve: Approve) -> (String, Option<String>) {
        if self.model == AUTO {
            return Default::default();
        }
        let (mut level, mut fast) = (effort_label(&self.effort), None);
        for (extra, value) in self.offered(approve, self.provider, &self.model).into_iter().filter(|(extra, value)| *value != extra.default) {
            match extra.id.as_str() {
                options::ULTRACODE => level = extra.label,
                options::SPEED => fast = extra.choices.into_iter().find(|c| c.id == value).map(|c| c.label),
                _ => {}
            }
        }
        (level, fast)
    }

    fn option_row(&mut self, ui: &mut Ui, extra: &Extra, value: &str) -> Option<String> {
        let choices = extra.choices.iter().filter(|c| !c.note.is_empty()).map(|c| format!("{}: {}", c.label, c.note));
        let notes: Vec<String> = Some(extra.note.clone()).filter(|note| !note.is_empty()).into_iter().chain(choices).collect();
        let size = |words: &str| ui.painter().layout_no_wrap(words.into(), medium(13.0), p().muted).size().x;
        let control = extra.choices.iter().map(|c| size(&c.label) + 16.0).sum::<f32>() + 6.0;
        let name = 8.0 + size(&extra.label) + if notes.is_empty() { 8.0 } else { 30.0 };
        let fits = name + control <= ui.available_width();
        let line = ui.horizontal(|ui| {
            ui.add_space(8.0);
            ui.add(text(&extra.label, p().muted));
            if !notes.is_empty() {
                info(ui, &notes.join("\n"));
            }
            fits.then(|| ui.with_layout(Layout::right_to_left(Align::Center), |ui| self.option_control(ui, extra, value, true)).inner)
        });
        line.inner.unwrap_or_else(|| self.option_control(ui, extra, value, false))
    }

    fn option_control(&mut self, ui: &mut Ui, extra: &Extra, value: &str, small: bool) -> Option<String> {
        let mut chosen = value;
        let area = ui.scope(|ui| match extra.choices.as_slice() {
            [] => {
                let mut on = value == options::ON;
                let changed = switch(ui, &extra.label, &mut on);
                chosen = if on { options::ON } else { "" };
                changed
            }
            choices => {
                let list: Vec<(&str, &str)> = choices.iter().map(|c| (c.id.as_str(), c.label.as_str())).collect();
                segmented(ui, &mut chosen, &list, small.then_some(extra.label.as_str()))
            }
        });
        if let Some(name) = option_hot(&extra.id) {
            self.hot.insert(name, area.response.rect);
        }
        area.inner.then(|| chosen.to_string())
    }

    pub(super) fn second_options(&self, model: &str) -> options::Picks {
        let own = self.second_picks.as_ref().filter(|(of, _)| of == model).map(|(_, picks)| picks.clone());
        own.unwrap_or_else(|| self.core.lock().last_picks(model))
    }

    fn keep_picks(&mut self, approve: Approve, leveled: bool, picked: Option<(String, String)>) {
        let model = self.model.clone();
        if let Approve::Thread(id) = approve {
            let (mut picks, unset) = {
                let st = self.core.lock();
                let here = st.thread(id).filter(|t| t.provider == self.provider && t.model == model);
                (st.picks_on(id, self.provider, &model), here.is_some_and(|t| t.effort.is_none()))
            };
            picks.extend(picked.clone());
            let effort = (leveled || !unset).then(|| self.effort.clone());
            if !self.core.set_choice(id, self.provider, &model, effort.as_deref(), picks) {
                return;
            }
        }
        let Some((option, value)) = picked else { return };
        if approve == Approve::Second {
            let mut picks = self.second_options(&model);
            picks.insert(option, value);
            self.second_picks = Some((model, picks));
        } else {
            if let Some((_, other, _)) = self.second.clone().filter(|_| approve == Approve::Draft) {
                self.second_picks = Some((other.clone(), self.second_options(&other)));
            }
            self.change_settings(|s| drop(s.model_options.entry(model).or_default().insert(option, value)));
        }
    }

    fn pick_listed(&mut self, models: &[Model], provider: Provider, model: &str) -> bool {
        let listed = models.iter().find(|m| m.0 == provider && m.1 == model);
        listed.inspect(|model| self.pick_model(model)).is_some()
    }

    fn pick_model(&mut self, (provider, id, _): &Model) {
        self.provider = *provider;
        self.model = id.clone();
        self.effort = self.core.lock().fit_effort(*provider, id, &self.effort);
    }

    fn effort_model(&self, models: &[Model], settings: &crate::state::Settings, provider: Provider) -> String {
        if self.chosen(provider) {
            return self.model.clone();
        }
        let preferred = &settings.prefs(provider).model;
        let mut own = models.iter().filter(|model| model.0 == provider);
        own.clone().find(|model| model.1 == *preferred).or_else(|| own.next()).map_or_else(String::new, |model| model.1.clone())
    }

    fn change_settings(&self, change: impl FnOnce(&mut crate::state::Settings)) {
        let mut settings = self.core.lock().settings.clone();
        change(&mut settings);
        self.core.save_settings(settings);
    }
}

fn level_row(ui: &mut Ui, level: &Choice, on: bool, tag: &str, glyph: Option<&str>) -> egui::Response {
    let row = row_of(ui, LEVEL_ROW, &level.label, on, 0.0, |ui| {
        if let Some(glyph) = glyph {
            ui.add(Label::new(ico(glyph).color(p().muted)).selectable(false));
        }
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if on {
                ui.add(Label::new(ico(icon::CHECK).color(p().muted)).selectable(false));
            }
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                ui.add(text(&level.label, p().text).truncate());
                if !tag.is_empty() {
                    ui.add(text(tag, p().faint).truncate());
                }
            });
        });
    });
    if level.note.is_empty() { row } else { row.on_hover_text(&level.note) }
}

fn option_hot(id: &str) -> Option<&'static str> {
    Some(match id {
        options::SPEED => "picker-speed",
        options::CYBER => "picker-cyber",
        options::CONTEXT => "picker-context",
        _ => return None,
    })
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

    #[test]
    fn hidden_models_leave_the_list_but_not_the_ones_in_use() {
        let model = |provider, id: &str, name: &str| (provider, id.to_string(), name.to_string());
        let lost = [model(Provider::Claude, "b", "Sonnet"), model(Provider::Codex, "c", "Luna")];
        assert_eq!(hidden_matches(&lost, " "), None);
        assert_eq!(hidden_matches(&lost, "opus"), None);
        assert_eq!(hidden_matches(&lost, "lun").as_deref(), Some("1 hidden model matches"));
        assert_eq!(hidden_matches(&lost, "n").as_deref(), Some("2 hidden models match"));

        let mut settings = crate::state::Settings { model: "a".into(), favorite_models: vec!["b".into()], ..Default::default() };
        settings.codex.model = "c".into();
        for (by, id) in [(Provider::Codex, "a"), (Provider::Codex, "b"), (Provider::Codex, "c")] {
            settings.hide_model(by, id, true);
            settings.hide_model(by, id, true);
        }
        assert_eq!(settings.hidden_models.len(), 3);
        assert!(settings.favorite_models.is_empty(), "hiding removes the star");
        assert!(settings.left_out(Provider::Codex, "b") && !settings.left_out(Provider::Claude, "b"), "hidden by agent and id");
        assert!(!settings.left_out(Provider::Codex, "a") && !settings.left_out(Provider::Codex, "c"), "a default always shows");
        settings.hide_model(Provider::Codex, "b", false);
        assert!(!settings.hidden(Provider::Codex, "b"));
        assert!(serde_json::from_str::<crate::state::Settings>("{}").unwrap().hidden_models.is_empty());
    }

    struct Picker {
        app: App,
        ctx: egui::Context,
        time: f64,
        _dir: std::sync::Arc<crate::core::tests::TestDir>,
    }

    impl Picker {
        fn new() -> Self {
            let dir = crate::core::tests::TestDir::new();
            let store = crate::store::Store::open(dir.0.clone());
            let lock = store.lock().unwrap();
            let core = Core::new(store, || {});
            core.update(|st| {
                for prefs in [&mut st.settings.claude, &mut st.settings.codex, &mut st.settings.agy, &mut st.settings.copilot] {
                    prefs.path = "/bin/echo".into();
                }
            });
            let folder = dir.0.join("project");
            std::fs::create_dir_all(&folder).unwrap();
            let project = core.open_project(&folder.to_string_lossy());
            let mut app = App::new(core, lock, Default::default());
            app.signed_in = [true; Provider::ALL.len()];
            (app.project, app.composing) = (Some(project), true);
            let ctx = egui::Context::default();
            crate::theme::install(&ctx);
            Picker { app, ctx, time: 0.0, _dir: dir }
        }

        fn frame(&mut self, events: Vec<egui::Event>) {
            self.frame_at(1300.0, events);
        }

        fn frame_at(&mut self, width: f32, events: Vec<egui::Event>) {
            self.time += 0.05;
            let screen = Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(width, 900.0)));
            let input = egui::RawInput { screen_rect: screen, time: Some(self.time), predicted_dt: 0.05, events, focused: true, ..Default::default() };
            self.app.hot.retain(|name, _| !["picker-efforts", "picker-speed", "picker-cyber", "picker-ultracode"].contains(name));
            let app = &mut self.app;
            let mut out = self.ctx.run_ui(input, |ui| eframe::App::ui(app, ui, &mut eframe::Frame::_new_kittest()));
            out.textures_delta.clear();
        }

        fn settle(&mut self) {
            for _ in 0..8 {
                self.frame(vec![]);
            }
        }

        fn click(&mut self, name: &str) {
            self.click_at(self.app.hot.get(name).unwrap_or_else(|| panic!("{name} is not on screen")).center());
        }

        fn click_at(&mut self, pos: egui::Pos2) {
            let button = |pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
            self.frame(vec![egui::Event::PointerMoved(pos)]);
            self.frame(vec![button(true)]);
            self.frame(vec![button(false)]);
            self.settle();
        }

        fn reasoning_shown(&self) -> bool {
            self.app.hot.contains_key("picker-efforts")
        }
    }

    #[test]
    fn one_click_on_the_auto_icon_selects_auto() {
        let mut picker = Picker::new();
        picker.settle();
        picker.click("model-chip");
        assert_ne!(picker.app.model, AUTO);
        picker.click("picker-auto");
        assert_eq!(picker.app.model, AUTO);
        assert!(!egui::Popup::is_any_open(&picker.ctx), "the picker closes");
    }

    #[test]
    fn the_levels_stand_beside_the_models_and_go_under_them_in_a_narrow_window() {
        let mut picker = Picker::new();
        picker.settle();
        picker.click("model-chip");
        let (models, levels) = (picker.app.hot["picker-model"], picker.app.hot["picker-efforts"]);
        assert!(levels.left() > models.right() && levels.top() < models.bottom(), "{levels:?} {models:?}");
        assert!(picker.app.hot["picker-approvals"].top() > levels.bottom());
        for _ in 0..8 {
            picker.frame_at(430.0, vec![]);
        }
        if let Some(levels) = picker.app.hot.get("picker-efforts") {
            assert!(levels.top() > picker.app.hot["picker-model"].bottom() && levels.right() <= 430.0, "{levels:?}");
        }
    }

    #[test]
    fn a_new_thread_starts_with_the_approvals_picked_for_it() {
        let mut picker = Picker::new();
        picker.app.core.update(|st| st.settings.autonomous = false);
        picker.settle();
        picker.click("model-chip");
        let all = picker.app.hot["picker-thread-approvals"];
        let free = egui::Rect::from_min_max(egui::pos2(all.right() - 24.0, all.top()), all.max);
        picker.click_at(free.center());
        let project = picker.app.project.clone().unwrap();
        assert_eq!(picker.app.approval_picks.get(&project), Some(&true));
        assert!(!picker.app.core.lock().settings.autonomous, "the choice for every thread stays");
        picker.app.core.update(|st| st.projects.iter_mut().for_each(|p| p.overrides.autonomous = Some(false)));
        picker.app.approval_picks.clear();
        picker.settle();
        picker.click_at(free.center());
        assert!(picker.app.approval_picks.is_empty(), "a project that asks first cannot be loosened");
    }

    #[test]
    fn the_options_follow_the_model_and_are_remembered_for_it() {
        let mut picker = Picker::new();
        let offer = crate::options::Offer {
            efforts: ["low", "max", "ultra", "persistent"].map(|id| Choice::level(id, "")).into(),
            default: "low".into(),
            extras: vec![Extra { id: options::SPEED.into(), label: "Speed".into(), choices: vec![Choice::new("default", "Standard", ""), Choice::new("priority", "Fast", "")], default: "default".into(), ..Default::default() }],
        };
        picker.app.core.update(|st| {
            st.codex_models = vec![("astra".into(), "Astra".into())];
            st.offers.insert("astra".into(), offer);
        });
        (picker.app.provider, picker.app.model, picker.app.effort) = (Provider::Codex, "astra".into(), "persistent".into());
        picker.settle();
        picker.click("model-chip");
        assert_eq!(picker.app.effort, "persistent", "a level only this model has is kept");
        assert!(!picker.app.hot.contains_key("picker-ultracode"));
        let speed = picker.app.hot["picker-speed"];
        picker.click_at(speed.right_center() - egui::vec2(16.0, 0.0));
        let last = |picker: &Picker| picker.app.core.lock().last_picks("astra");
        assert_eq!(last(&picker).get(options::SPEED).map(String::as_str), Some("priority"));
        let project = picker.app.project.clone().unwrap();
        let id = picker.app.core.new_thread(&project, Provider::Codex, "astra", None);
        picker.app.core.use_last_options(&id);
        let kept = picker.app.core.lock().thread(&id).unwrap().options.clone();
        assert_eq!(kept, last(&picker));
        (picker.app.provider, picker.app.model) = (Provider::Claude, "claude-opus-5-6".into());
        picker.click("picker-claude");
        assert!(!picker.app.hot.contains_key("picker-speed") && picker.app.hot.contains_key("picker-ultracode"));
        assert!(picker.app.hot["picker-ultracode"].top() >= picker.app.hot["picker-efforts"].bottom(), "the last level");
        picker.click("picker-ultracode");
        let on = |picker: &Picker| picker.app.core.lock().last_picks("claude-opus-5-6").get(options::ULTRACODE).cloned().unwrap_or_default();
        assert_eq!((on(&picker).as_str(), picker.app.level_and_speed(Approve::Draft).0.as_str()), (options::ON, "Ultracode"));
        assert!(!egui::Popup::is_any_open(&picker.ctx), "a level closes the menu");
        picker.click("model-chip");
        picker.click_at(picker.app.hot["picker-efforts"].left_top() + egui::vec2(20.0, LEVEL_ROW / 2.0));
        assert_eq!((on(&picker).as_str(), picker.app.level_and_speed(Approve::Draft).0.as_str()), ("", "Low"), "a plain level leaves Ultracode");
    }

    #[test]
    fn an_open_thread_takes_the_level_and_speed_clicked_under_another_provider() {
        let mut picker = Picker::new();
        let speed = Extra { id: options::SPEED.into(), label: "Speed".into(), choices: vec![Choice::new("default", "Standard", ""), Choice::new("priority", "Fast", "")], default: "default".into(), ..Default::default() };
        picker.app.core.update(|st| {
            st.codex_models = vec![("astra".into(), "Astra".into())];
            st.offers.insert("astra".into(), options::Offer { efforts: vec![Choice::level("low", "")], default: "low".into(), extras: vec![speed] });
        });
        let project = picker.app.project.clone().unwrap();
        let id = picker.app.core.new_thread(&project, Provider::Codex, "astra", None);
        (picker.app.thread, picker.app.composing) = (Some(id.clone()), false);
        picker.settle();
        let now = |picker: &Picker| {
            let st = picker.app.core.lock();
            let t = st.thread(&id).unwrap();
            (t.provider, st.level_word(t).unwrap_or_default(), st.picks_for(t).get(options::SPEED).cloned())
        };
        picker.click("model-chip");
        picker.click("picker-claude");
        picker.click("picker-ultracode");
        assert_eq!(now(&picker), (Provider::Claude, "Ultracode".into(), None));
        picker.click("model-chip");
        picker.click("picker-codex");
        let fast = picker.app.hot["picker-speed"].right_center() - egui::vec2(16.0, 0.0);
        picker.click_at(fast);
        assert_eq!(now(&picker), (Provider::Codex, "Low".into(), Some("priority".into())));
        picker.click("picker-claude");
        picker.click_at(picker.app.hot["picker-efforts"].left_top() + egui::vec2(20.0, LEVEL_ROW / 2.0));
        assert_eq!(now(&picker), (Provider::Claude, "Low".into(), None), "a plain level leaves the Ultracode used last");
        picker.app.core.edit(&id, |t| t.effort = None);
        picker.settle();
        picker.click("model-chip");
        picker.click_at(picker.app.hot["picker-efforts"].left_top() + egui::vec2(20.0, LEVEL_ROW * 2.5 + ROW_GAP * 2.0));
        assert_eq!(picker.app.core.lock().thread(&id).unwrap().effort.as_deref(), Some("high"), "High looked chosen but was never sent");
        picker.app.core.edit(&id, |t| t.effort = None);
        picker.settle();
        picker.click("model-chip");
        picker.click("picker-ultracode");
        picker.click("model-chip");
        picker.click_at(picker.app.hot["picker-efforts"].left_top() + egui::vec2(20.0, LEVEL_ROW * 2.5 + ROW_GAP * 2.0));
        assert_eq!(picker.app.core.lock().thread(&id).unwrap().effort.as_deref(), Some("high"), "a clicked High is sent, not left to Claude's own default");
    }

    #[test]
    fn each_side_of_try_two_keeps_its_own_options() {
        let mut picker = Picker::new();
        let model = "claude-opus-5-6";
        (picker.app.provider, picker.app.model, picker.app.effort) = (Provider::Claude, model.into(), "high".into());
        picker.app.keep_picks(Approve::Second, false, Some((options::ULTRACODE.into(), options::ON.into())));
        let word = |picker: &Picker, side| picker.app.level_and_speed(side).0;
        assert_eq!((word(&picker, Approve::Draft).as_str(), word(&picker, Approve::Second).as_str()), ("High", "Ultracode"));
        assert!(picker.app.core.lock().last_picks(model).is_empty());
        (picker.app.second, picker.app.second_picks) = (Some((Provider::Claude, model.into(), "low".into())), None);
        picker.app.keep_picks(Approve::Draft, false, Some((options::ULTRACODE.into(), options::ON.into())));
        assert_eq!(word(&picker, Approve::Draft), "Ultracode");
        assert!(!options::ultracode(&picker.app.second_options(model)), "the second side was not asked to run it");
        let from = |fork| crate::state::BranchFrom { name: "b".into(), pull: Some(7), fork, url: String::new(), ticket: String::new() };
        let project = picker.app.project.clone().unwrap();
        for (fork, offers) in [(false, 1), (true, 0)] {
            picker.app.picked.insert(project.clone(), crate::github::Picked { title: String::new(), block: String::new(), from: from(fork), here: false });
            assert_eq!(picker.app.offered(Approve::Draft, Provider::Claude, model).len(), offers, "fork: {fork}");
        }
    }

    #[test]
    fn the_levels_and_options_are_those_of_the_provider_clicked() {
        let mut picker = Picker::new();
        let speed = Extra { id: options::SPEED.into(), label: "Speed".into(), choices: vec![Choice::new("default", "Standard", ""), Choice::new("priority", "Fast", "")], default: "default".into(), ..Default::default() };
        let cyber = Extra { id: options::CYBER.into(), label: "Cyber access".into(), choices: vec![Choice::new("standard", "Standard", "")], default: "standard".into(), ..Default::default() };
        let levels = |ids: &[&str]| ids.iter().map(|id| Choice::level(id, "")).collect::<Vec<_>>();
        picker.app.core.update(|st| {
            st.settings.agy.enabled = true;
            st.codex_models = vec![("astra".into(), "Astra".into())];
            st.agy_models = vec![("gemini".into(), "Gemini".into())];
            st.offers.insert("astra".into(), options::Offer { efforts: levels(&["low", "persistent"]), default: "low".into(), extras: vec![speed, cyber] });
            st.offers.insert("gemini".into(), options::Offer { efforts: levels(&["low", "medium", "high"]), ..Default::default() });
        });
        (picker.app.provider, picker.app.model, picker.app.effort) = (Provider::Codex, "astra".into(), "persistent".into());
        picker.settle();
        picker.click("model-chip");
        let shown = |picker: &Picker| ["picker-speed", "picker-cyber", "picker-ultracode"].map(|name| picker.app.hot.contains_key(name));
        assert_eq!(shown(&picker), [true, false, false], "one choice is no choice");
        picker.click("picker-claude");
        assert_eq!(shown(&picker), [false, false, true]);
        let claude = picker.app.hot["picker-efforts"].height();
        picker.click("picker-agy");
        assert_eq!(shown(&picker), [false; 3], "Antigravity has levels and nothing else");
        assert!(picker.app.hot["picker-efforts"].height() < claude);
        assert_eq!((picker.app.provider, picker.app.model.as_str()), (Provider::Codex, "astra"), "looking changes nothing");
        picker.click("picker-claude");
        picker.click("picker-ultracode");
        let model = picker.app.model.clone();
        assert!(picker.app.provider == Provider::Claude && model.starts_with("claude"), "{model}");
        assert_eq!(picker.app.core.lock().last_picks(&model).get(options::ULTRACODE).map(String::as_str), Some(options::ON));
        picker.click("model-chip");
        picker.click("picker-agy");
        let first = picker.app.hot["picker-efforts"].left_top() + egui::vec2(20.0, LEVEL_ROW / 2.0);
        picker.click_at(first);
        assert_eq!((picker.app.provider, picker.app.effort.as_str()), (Provider::Agy, "low"));
    }

    #[test]
    fn reasoning_levels_come_back_after_leaving_auto() {
        let mut picker = Picker::new();
        picker.settle();
        picker.app.model = AUTO.into();
        picker.settle();
        picker.click("model-chip");
        picker.click("picker-claude");
        assert!(picker.reasoning_shown(), "browsing Claude while on Auto");
        picker.click("picker-efforts");
        assert!(picker.app.model.starts_with("claude"), "{}", picker.app.model);
        assert_eq!((picker.app.provider, picker.app.effort.as_str()), (Provider::Claude, "high"));
    }

    #[test]
    fn reasoning_levels_follow_a_model_found_by_searching_from_auto() {
        let mut picker = Picker::new();
        picker.app.model = AUTO.into();
        picker.settle();
        picker.click("model-chip");
        picker.settle();
        picker.frame(vec![egui::Event::Text("sonnet".into())]);
        picker.settle();
        picker.click("picker-model");
        assert!(picker.app.model.contains("sonnet"), "{}", picker.app.model);
        assert!(picker.reasoning_shown());
    }

    #[test]
    fn auto_on_a_thread_is_saved_with_one_click_and_left_by_picking_a_model() {
        let mut picker = Picker::new();
        let project = picker.app.project.clone().unwrap();
        let id = picker.app.core.new_thread(&project, Provider::Claude, "claude-opus-5-6", None);
        (picker.app.thread, picker.app.composing) = (Some(id.clone()), false);
        picker.settle();
        picker.click("model-chip");
        picker.click("picker-auto");
        assert!(picker.app.core.lock().thread(&id).unwrap().auto);
        picker.click("model-chip");
        picker.click("picker-claude");
        assert!(picker.reasoning_shown());
        picker.click("picker-model");
        assert!(!picker.app.core.lock().thread(&id).unwrap().auto);
        assert!(picker.reasoning_shown());
    }

}
