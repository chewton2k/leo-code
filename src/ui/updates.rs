use super::*;
use crate::core::programs::{How, ORDER, Program, Stage};
use egui::{Button, Label};

const WIDTH: f32 = 344.0;
const TRY_EVERY: Duration = Duration::from_secs(1);
const LOOK_EVERY: Duration = Duration::from_secs(6 * 3600);

#[derive(Default)]
pub(super) struct Updates {
    wanted: Vec<Provider>,
    all: bool,
    leo: bool,
    leo_failed: bool,
    pub(super) show: bool,
    running: bool,
    tried: Option<Instant>,
    pub(super) looked: Option<Instant>,
}

impl Updates {
    pub(super) fn leo_failed(&mut self) {
        (self.leo, self.leo_failed) = (false, true);
    }

    fn going(&self, core: &Core) -> bool {
        self.leo || !self.wanted.is_empty() || ORDER.iter().any(|&p| core.program_stage(p) == Some(Stage::Updating))
    }
}

pub(super) enum Ask {
    See,
    Update(Provider),
}

enum Act {
    Agent(Provider),
    Leo,
    All,
}

fn outdated(core: &Core, provider: Provider) -> Option<Program> {
    let enabled = core.lock().settings.prefs(provider).enabled;
    core.program(provider).filter(|program| enabled && program.outdated())
}

pub(super) fn by_hand(how: &How) -> Option<String> {
    match how {
        How::App(app) => Some(format!("Update it in the {app} app")),
        How::Unknown => Some("Update it the way you installed it".into()),
        _ => None,
    }
}

fn agents_at_work(core: &Core) -> usize {
    core.lock().threads.iter().filter(|t| t.busy()).count()
}

fn update_row(ui: &mut Ui, name: &str, note: &str, bad: bool, mark: impl FnOnce(&mut Ui), right: impl FnOnce(&mut Ui)) {
    ui.allocate_ui_with_layout(egui::vec2(ui.available_width(), 50.0), Layout::left_to_right(Align::Center), |ui| {
        ui.add_space(8.0);
        ui.spacing_mut().item_spacing.x = 10.0;
        mark(ui);
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.add_space(6.0);
            right(ui);
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 1.0;
                    ui.add_space(6.0);
                    ui.add(Label::new(RichText::new(name).color(p().text)).truncate().selectable(false));
                    ui.add(Label::new(RichText::new(note).size(12.5).color(if bad { p().bad } else { p().faint })).truncate().selectable(false)).on_hover_text(note);
                });
            });
        });
    });
}

fn working(ui: &mut Ui, text: &str) {
    ui.add(Label::new(RichText::new(text).size(12.5).color(p().running)).selectable(false));
    loading_spinner(ui, 13.0);
}

impl App {
    fn leo_update(&self) -> Option<(String, Option<PathBuf>)> {
        match &self.updates.as_ref()?.state {
            UpdateState::Checked(Ok(Outcome::Ready(version, bundle))) => Some((version.clone(), Some(bundle.clone()))),
            UpdateState::Checked(Ok(Outcome::Available(version))) => Some((version.clone(), None)),
            UpdateState::Checking if self.programs.leo => Some((String::new(), None)),
            _ => None,
        }
    }

    pub(super) fn program_update(&self, provider: Provider) -> bool {
        outdated(&self.core, provider).is_some()
    }

    pub(super) fn look_for_updates(&mut self) {
        self.programs.looked = Some(Instant::now());
        self.core.look_for_updates();
    }

    pub(super) fn update_waits(&self, provider: Provider) -> bool {
        self.programs.wanted.contains(&provider)
    }

    pub(super) fn answer_updates(&mut self, ask: Ask) {
        match ask {
            Ask::Update(provider) => self.want_update(provider),
            Ask::See => {
                (self.show_settings, self.sidebar_hidden) = (false, false);
                self.programs.show = true;
            }
        }
    }

    fn want_update(&mut self, provider: Provider) {
        if !self.programs.wanted.contains(&provider) {
            self.programs.wanted.push(provider);
            self.programs.tried = None;
        }
    }

    pub(super) fn follow_updates(&mut self, ctx: &egui::Context) {
        if update::enabled() && !self.first_frame && self.programs.looked.is_none_or(|at| at.elapsed() >= LOOK_EVERY) {
            self.look_for_updates();
        }
        let asked = !self.programs.wanted.is_empty() || self.programs.leo || self.programs.all || self.programs.running;
        if !asked {
            return;
        }
        ctx.request_repaint_after(TRY_EVERY);
        if self.programs.tried.is_some_and(|at| at.elapsed() < TRY_EVERY) {
            return;
        }
        self.programs.tried = Some(Instant::now());
        let updating = ORDER.iter().any(|&p| self.core.program_stage(p) == Some(Stage::Updating));
        if !updating {
            self.recheck_providers_due |= std::mem::take(&mut self.programs.running);
            let next = ORDER.into_iter().find(|p| self.programs.wanted.contains(p) && self.core.update_program(*p));
            self.programs.wanted.retain(|p| Some(*p) != next && self.core.program(*p).is_some_and(|program| program.can_update()));
            if next.is_some() {
                self.programs.running = true;
                return;
            }
        }
        if updating || !self.programs.wanted.is_empty() {
            return;
        }
        if self.programs.leo {
            self.restart_when_idle(ctx);
            return;
        }
        if std::mem::take(&mut self.programs.all) {
            let failed = ORDER.iter().any(|&p| self.core.program_stage(p) == Some(Stage::Failed)) || self.programs.leo_failed;
            if !failed {
                self.toast("Everything is up to date");
            }
        }
    }

    fn restart_when_idle(&mut self, ctx: &egui::Context) {
        let Some(watch) = &mut self.updates else {
            self.programs.leo = false;
            return;
        };
        match &watch.state {
            UpdateState::Checked(Ok(Outcome::Ready(_, bundle))) => {
                let bundle = bundle.clone();
                if agents_at_work(&self.core) == 0 {
                    self.programs.leo = false;
                    self.restart_into(ctx, bundle);
                }
            }
            UpdateState::Checked(Ok(Outcome::Available(_))) if !self.update_wanted => {
                if watch.check.try_send(true).is_ok() {
                    self.update_wanted = true;
                    watch.state = UpdateState::Checking;
                }
            }
            UpdateState::Checked(Ok(Outcome::Current) | Err(_)) => self.programs.leo = false,
            _ => {}
        }
    }

    pub(super) fn update_button(&mut self, ui: &mut Ui) {
        let leo = self.leo_update();
        let agents: Vec<(Provider, Program)> = ORDER.into_iter().filter_map(|p| {
            let touched = self.core.program_stage(p).is_some() || self.programs.wanted.contains(&p);
            let program = if touched { self.core.program(p) } else { outdated(&self.core, p) };
            Some((p, program?))
        }).collect();
        let going = self.programs.going(&self.core);
        let left = leo.is_some() || agents.iter().any(|(_, program)| program.outdated() && program.can_update());
        let id = egui::Id::new("updates-popup");
        let asked = std::mem::take(&mut self.programs.show);
        if !left && !going && !asked && !egui::Popup::is_id_open(ui.ctx(), id) {
            return;
        }
        let text = RichText::new("Update").size(12.0).color(p().text);
        let button = ui.add(Button::new((ico(icon::DOWNLOAD_SIMPLE).size(13.0).color(p().text), text)));
        button.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, if going { "Update, in progress" } else { "Update" }));
        self.hot.insert("update", button.rect);
        if going {
            loading_spinner(ui, 13.0);
        }
        if asked {
            egui::Popup::open_id(ui.ctx(), id);
        }
        let mut act = None;
        let popup = egui::Popup::menu(&button)
            .id(id)
            .frame(Frame::popup(ui.style()).inner_margin(8))
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
            .show(|ui| {
                ui.set_width(WIDTH.min(ui.ctx().content_rect().width() - 48.0));
                act = self.updates_list(ui, &agents, leo.as_ref(), left, going);
            });
        if popup.is_none() {
            button.on_hover_text("See updates");
        }
        match act {
            Some(Act::Agent(provider)) => self.want_update(provider),
            Some(Act::Leo) => (self.programs.leo, self.programs.leo_failed, self.programs.tried) = (true, false, None),
            Some(Act::All) => {
                for (provider, _) in agents.iter().filter(|(_, program)| program.outdated() && program.can_update()) {
                    self.want_update(*provider);
                }
                (self.programs.all, self.programs.leo, self.programs.leo_failed, self.programs.tried) = (true, leo.is_some(), false, None);
            }
            None => {}
        }
    }

    fn updates_list(&mut self, ui: &mut Ui, agents: &[(Provider, Program)], leo: Option<&(String, Option<PathBuf>)>, left: bool, going: bool) -> Option<Act> {
        let mut act = None;
        let behind = left || going || agents.iter().any(|(_, program)| program.outdated());
        ui.horizontal(|ui| {
            ui.set_min_height(30.0);
            ui.add_space(8.0);
            ui.add(Label::new(RichText::new(if behind { "Updates" } else { "Everything is up to date" }).color(p().text)).selectable(false));
        });
        let one = |ui: &mut Ui, name: &str, label: &str| {
            let button = ui.add(secondary_button(label)).on_hover_text(format!("Update {name} only"));
            button.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, format!("{label} · {name}")));
            button
        };
        for (provider, program) in agents {
            let (stage, waits) = (self.core.program_stage(*provider), self.programs.wanted.contains(provider));
            let busy = waits && self.core.provider_busy(*provider);
            let name = provider.label();
            let change = program.newest.as_ref().filter(|_| program.outdated()).map_or_else(|| program.version.clone(), |newest| format!("{} → {newest}", program.version));
            let note = match stage {
                Some(Stage::Updating) => change,
                _ if busy => format!("Waits until {} is idle", provider.spoken()),
                Some(Stage::Failed) if !waits => "Did not download".into(),
                _ => by_hand(&program.how).unwrap_or(change),
            };
            update_row(ui, name, &note, stage == Some(Stage::Failed) && !waits, |ui| {
                ui.add(provider_logo(*provider, 18.0));
            }, |ui| {
                if stage == Some(Stage::Updating) {
                    working(ui, "Updating");
                } else if busy {
                    ui.label(ico(icon::CLOCK).color(p().faint));
                } else if waits {
                    ui.label(tag("Next"));
                } else if stage == Some(Stage::Failed) && program.can_update() {
                    if one(ui, name, "Try again").clicked() {
                        act = Some(Act::Agent(*provider));
                    }
                } else if !program.outdated() {
                    ui.label(ico(icon::CHECK).color(p().good)).on_hover_text("Up to date");
                } else if program.can_update() {
                    let button = one(ui, name, "Update");
                    self.hot.insert("update-agent", button.rect);
                    if button.clicked() {
                        act = Some(Act::Agent(*provider));
                    }
                }
            });
        }
        if let Some((version, _)) = leo {
            let ready = matches!(self.updates.as_ref().map(|watch| &watch.state), Some(UpdateState::Checked(Ok(Outcome::Ready(..)))));
            let wanted = self.programs.leo;
            let at_work = if wanted { agents_at_work(&self.core) } else { 0 };
            let before = !self.programs.wanted.is_empty() || ORDER.iter().any(|&p| self.core.program_stage(p) == Some(Stage::Updating));
            let failed = self.programs.leo_failed && !wanted;
            let note = if at_work > 0 {
                format!("Waits for {at_work} agent{} to finish", if at_work == 1 { "" } else { "s" })
            } else if failed {
                "Did not download".into()
            } else if version.is_empty() {
                env!("CARGO_PKG_VERSION").into()
            } else {
                format!("{} → {version}", env!("CARGO_PKG_VERSION"))
            };
            update_row(ui, "Leo Code", &note, failed, |ui| app_mark(ui, 18.0), |ui| {
                if at_work > 0 {
                    ui.label(ico(icon::CLOCK).color(p().faint));
                } else if wanted && before {
                    ui.label(tag("Next"));
                } else if wanted {
                    working(ui, if ready { "Restarting" } else { "Updating" });
                } else {
                    let button = ui.add(secondary_button(if failed { "Try again" } else { "Update" })).on_hover_text("Installs it and restarts Leo Code");
                    button.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, "Update Leo Code and restart"));
                    self.hot.insert("update-leo", button.rect);
                    if button.clicked() {
                        act = Some(Act::Leo);
                    }
                }
            });
        }
        if left || going {
            ui.add_space(6.0);
            let button = ui.add_enabled(!going, primary_button(if going { "Updating…" } else { "Update all" }).min_size(egui::vec2(ui.available_width(), 36.0)));
            self.hot.insert("update-all", button.rect);
            if button.clicked() {
                act = Some(Act::All);
            }
        }
        act
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app(dir: &crate::core::tests::TestDir) -> App {
        let store = crate::store::Store::open(dir.0.clone());
        let lock = store.lock().unwrap();
        App::new(Core::new(store, || {}), lock, Default::default())
    }

    fn program(how: How, newest: &str) -> Program {
        Program { binary: "/bin/echo".into(), version: "1.0.0".into(), newest: Some(newest.into()), how }
    }

    #[test]
    fn the_updates_list_fits_and_offers_only_what_leo_can_update() {
        let dir = crate::core::tests::TestDir::new();
        let mut app = app(&dir);
        let ctx = egui::Context::default();
        crate::theme::install(&ctx);
        for (how, offered) in [(How::Own, true), (How::App("Claude".into()), false), (How::Unknown, false)] {
            app.hot.clear();
            let agents = [(Provider::Claude, program(how, "1.1.0"))];
            let _ = ctx.run_ui(Default::default(), |ui| {
                ui.set_width(300.0);
                assert!(app.updates_list(ui, &agents, None, offered, false).is_none());
                assert!(ui.min_rect().width() <= 300.5, "{:?}", ui.min_rect());
            });
            assert_eq!((app.hot.contains_key("update-agent"), app.hot.contains_key("update-all")), (offered, offered));
        }
        assert_eq!(by_hand(&How::App("Claude".into())).as_deref(), Some("Update it in the Claude app"));
    }

    #[test]
    fn a_working_agent_keeps_its_update_waiting() {
        let dir = crate::core::tests::TestDir::new();
        let mut app = app(&dir);
        let project = app.core.open_project(dir.0.to_str().unwrap());
        let id = app.core.new_thread(&project, Provider::Claude, "default", None);
        app.core.set_program(Provider::Claude, program(How::Own, "1.1.0"));
        app.core.set_program(Provider::Codex, program(How::Unknown, "1.1.0"));
        app.core.edit(&id, |t| (t.turn, t.status) = (1, Status::Running));
        app.want_update(Provider::Claude);
        app.want_update(Provider::Codex);
        app.follow_updates(&egui::Context::default());
        assert_eq!(app.programs.wanted, [Provider::Claude], "nothing runs for an unknown install");
        assert!(app.core.program_stage(Provider::Claude).is_none() && app.programs.going(&app.core));
        (app.show_settings, app.sidebar_hidden) = (true, true);
        app.answer_updates(Ask::See);
        assert!(app.programs.show && !app.show_settings && !app.sidebar_hidden);
    }
}
