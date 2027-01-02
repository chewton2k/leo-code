use super::filters::{self, Name, Piece};
use super::settings::quiet;
use super::tools::heading;
use super::*;
use crate::gate::{self, Deed, Rule, Say, Verdict};
use crate::tools;

const PLACES: [(Say, &str, &str); 3] =
    [(Say::Ask, "Needs my OK", "The agent stops and asks"), (Say::Block, "Blocked", "Never runs, and the agent is told why"), (Say::Allow, "Allowed", "Runs without asking")];
const ROW: f32 = 46.0;
const WIDE: f32 = 560.0;
const LONGEST: usize = 200;

struct Adding {
    say: Say,
    app: bool,
    text: String,
    act: Option<(String, String)>,
    error: &'static str,
    focus: bool,
}

#[derive(Default)]
pub(super) struct Rules {
    project: String,
    adding: Option<Adding>,
    learning: Option<Job<()>>,
}

struct Line {
    deed: Deed,
    say: Say,
    changed: bool,
    added: bool,
}

fn mark(say: Say) -> (&'static str, Color32) {
    match say {
        Say::Ask => (icon::HAND_PALM, p().warn),
        Say::Block => (icon::PROHIBIT, p().bad),
        Say::Allow => (icon::CHECK_CIRCLE, p().good),
    }
}

fn place(say: Say) -> &'static str {
    PLACES.iter().find(|(at, ..)| *at == say).map_or("", |(_, name, _)| name)
}

fn readable(action: &str) -> String {
    let words = action.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).collect::<Vec<_>>().join(" ").to_lowercase();
    let mut letters = words.chars();
    letters.next().map_or_else(String::new, |first| first.to_uppercase().chain(letters).collect())
}

fn title(deed: &Deed) -> String {
    match deed {
        Deed::PushMain => "Push to main".into(),
        Deed::Merge => "Merge pull requests".into(),
        Deed::Push => "Push other branches".into(),
        Deed::OpenPull => "Open pull requests".into(),
        Deed::Install => "Install packages".into(),
        Deed::Connected => "Change things in connected apps".into(),
        Deed::Command(text) => text.clone(),
        Deed::App(_, action) => readable(action),
        Deed::Shipped(_) => gate::shipped(deed).map_or_else(String::new, |group| group.title.into()),
    }
}

fn lines(above: &[Rule], own: &[Rule], asks_first: bool) -> Vec<Line> {
    let mut deeds: Vec<Deed> = Deed::BUILT_IN.to_vec();
    for rule in above.iter().chain(own) {
        if rule.deed.is_own() && !deeds.contains(&rule.deed) {
            deeds.push(rule.deed.clone());
        }
    }
    deeds.extend(gate::SHIPPED.iter().map(gate::Shipped::deed));
    let line = |deed: Deed| {
        let (mine, theirs) = (gate::said(own, &deed), gate::said(above, &deed));
        let added = mine.is_some() && theirs.is_none() && deed.is_own();
        Line { say: mine.or(theirs).unwrap_or_else(|| deed.usual(asks_first)), changed: mine.is_some() && !added, added, deed }
    };
    deeds.into_iter().map(line).collect()
}

fn start(deed: &Deed, asks_first: bool) -> Option<Say> {
    let usual = deed.usual(asks_first);
    (!deed.is_own() && usual == deed.usual(!asks_first)).then_some(usual)
}

fn wanted(text: &str, say: Say, rules: &[Rule]) -> Result<String, &'static str> {
    let text = text.trim().trim_start_matches("$ ").split_whitespace().collect::<Vec<_>>().join(" ");
    if text.is_empty() {
        return Err("Type a command");
    }
    if text.len() > LONGEST {
        return Err("Use a shorter command");
    }
    if text.contains([';', '|', '&', '<', '>', '`', '$', '(', '\n']) {
        return Err("Add one command at a time");
    }
    let blocked = |rules: &[Rule]| matches!(gate::under(&gate::Picks::new(rules, false), || gate::judge_command(&text, "/")), Verdict::Block(_));
    if say == Say::Allow && blocked(rules) {
        let open: Vec<Rule> = gate::SHIPPED.iter().filter(|group| group.takes(Say::Allow)).map(|group| Rule { deed: group.deed(), say: Say::Allow }).collect();
        return Err(if blocked(&open) { "Leo always blocks this one" } else { "This is under Blocked. Move that rule first" });
    }
    Ok(text)
}

impl App {
    fn rule_lists(&self) -> (Vec<Rule>, Vec<Rule>, bool) {
        let st = self.core.lock();
        match st.project(&self.rules.project) {
            Some(project) => (st.rules(project.parent.as_deref().unwrap_or_default()), project.overrides.rules.clone(), st.asks_first(&project.id)),
            None => (vec![], st.settings.rules.clone(), !st.settings.autonomous),
        }
    }

    fn place_rule(&self, deed: &Deed, say: Option<Say>) {
        let (above, _, asks_first) = self.rule_lists();
        let everywhere = self.rules.project.is_empty();
        let usual = gate::said(&above, deed).filter(|_| !everywhere).or_else(|| start(deed, asks_first));
        let say = say.filter(|say| usual != Some(*say));
        self.core.update(|st| {
            let rules = if everywhere { Some(&mut st.settings.rules) } else { st.projects.iter_mut().find(|p| p.id == self.rules.project).map(|p| &mut p.overrides.rules) };
            if let Some(rules) = rules {
                gate::set(rules, deed, say);
            }
            self.core.store.save_meta(st);
        });
    }

    fn rule_scope(&mut self, ui: &mut Ui) {
        let projects: Vec<Project> = self.core.lock().projects.iter().filter(|p| !p.archived).cloned().collect();
        let picked = projects.iter().find(|p| p.id == self.rules.project).cloned();
        if picked.is_none() {
            self.rules.project.clear();
        }
        ui.add_space(20.0);
        ui.allocate_ui_with_layout(egui::vec2(ui.available_width(), filters::HEIGHT), Layout::left_to_right(Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = 10.0;
            ui.label(RichText::new("For").color(p().muted));
            let pieces = match &picked {
                Some(project) => vec![Piece::Project(Box::new(project.clone())), Piece::Words(project.name.clone())],
                None => vec![Piece::Icon(icon::STACK, p().muted), Piece::Words("All projects".into())],
            };
            let button = self.filter_button(ui, Name { label: "Rules for", hint: "Choose a project", drops: true }, &pieces);
            self.hot.insert("rules-scope", button.rect);
            let mut next = None;
            egui::Popup::menu(&button).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside).show(|ui| {
                menu_list(ui);
                filters::names(ui, button.id.with("find"), "Search projects", button.clicked(), |ui, query| {
                    if query.is_empty() && menu_choice(ui, Some(ico(icon::STACK).size(15.0).color(p().muted).into()), "All projects", "", picked.is_none()).clicked() {
                        next = Some(String::new());
                    }
                    for project in projects.iter().filter(|p| p.name.to_lowercase().contains(query)) {
                        let row = menu_row(ui, &format!("Rules for {}", project.name), project.id == self.rules.project, |ui| {
                            self.project_badge(ui, project, 16.0, Sense::hover());
                            filters::words(ui, &project.name);
                        });
                        if row.clicked() {
                            next = Some(project.id.clone());
                        }
                    }
                });
                if next.is_some() {
                    ui.close();
                }
            });
            if let Some(next) = next {
                (self.rules.project, self.rules.adding) = (next, None);
            }
        });
    }

    pub(super) fn rules_page(&mut self, ui: &mut Ui) {
        if self.rules.learning.as_ref().is_some_and(|job| job.lock().unwrap_or_else(|e| e.into_inner()).is_some()) {
            self.rules.learning = None;
        }
        self.rule_scope(ui);
        let (above, own, asks_first) = self.rule_lists();
        let lines = lines(&above, &own, asks_first);
        let mut moved = None;
        for (say, name, note) in PLACES {
            let (glyph, ink) = mark(say);
            let add = heading(ui, Some((glyph, ink)), name, note, |ui| super::settings::tip_icon_button(ui, icon::PLUS, &format!("Add to {name}"), true));
            if add.clicked() {
                self.rules.adding = Some(Adding { say, app: false, text: String::new(), act: None, error: "", focus: true });
            }
            let here: Vec<&Line> = lines.iter().filter(|line| line.say == say).collect();
            let adding = self.rules.adding.as_ref().is_some_and(|adding| adding.say == say);
            settings_rows(ui, |ui| {
                if adding {
                    self.add_rule(ui);
                }
                for (at, line) in here.iter().enumerate() {
                    if let Some(to) = self.rule_row(ui, line, at == 0 && !adding) {
                        moved = Some((line.deed.clone(), to));
                    }
                }
                if here.is_empty() && !adding {
                    ui.add_space(10.0);
                    quiet(ui, "Nothing here.", p().faint);
                    ui.add_space(10.0);
                }
            });
        }
        if let Some((deed, to)) = moved {
            self.place_rule(&deed, to);
        }
        ui.add_space(24.0);
        quiet(ui, "Codex works inside its own sandbox, so there it asks only to leave it, or when you change a rule here.", p().faint);
        ui.add_space(24.0);
    }

    fn rule_row(&self, ui: &mut Ui, line: &Line, first: bool) -> Option<Option<Say>> {
        if !first {
            let r = ui.cursor();
            ui.painter().hline(r.x_range(), r.min.y, Stroke::new(1.0, p().line));
        }
        let (name, everywhere) = (title(&line.deed), self.rules.project.is_empty());
        let mut moved = None;
        ui.allocate_ui_with_layout(egui::vec2(ui.available_width(), ROW), Layout::right_to_left(Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = 10.0;
            let (glyph, ink) = mark(line.say);
            let shipped = gate::shipped(&line.deed);
            if shipped.is_some_and(gate::Shipped::locked) {
                ui.add_space(8.0);
                ui.label(ico(icon::LOCK_SIMPLE).size(14.0).color(p().faint)).on_hover_text("Always blocked. This one can't be changed");
            } else {
                drop_list(ui, &format!("Move {name}"), (ico(glyph).size(14.0).color(ink), RichText::new(place(line.say)).size(13.0).color(p().text)), |ui| {
                    for (say, place, _) in PLACES.into_iter().filter(|(say, ..)| shipped.is_none_or(|group| group.takes(*say))) {
                        let (glyph, ink) = mark(say);
                        if menu_choice(ui, Some(ico(glyph).size(15.0).color(ink).into()), place, "", say == line.say).clicked() {
                            moved = Some(Some(say));
                        }
                    }
                    if line.added {
                        ui.separator();
                        if menu_item(ui, icon::TRASH, "Remove", "", p().bad).clicked() {
                            moved = Some(None);
                        }
                    }
                });
            }
            let back = if everywhere { "Put it back" } else { "Use the rule for all projects" };
            if line.changed && super::settings::tip_icon_button(ui, icon::ARROW_COUNTER_CLOCKWISE, back, true).clicked() {
                moved = Some(None);
            }
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                let note = match &line.deed {
                    _ if line.added && !everywhere => "Only this project",
                    Deed::Merge if line.say == Say::Ask => "unless my message asks for it",
                    Deed::Shipped(_) => shipped.map_or("", |group| group.example),
                    _ => "",
                };
                if let Deed::App(app, _) = &line.deed {
                    self.app_logo(ui, app, 18.0).on_hover_text(app);
                }
                let font = if matches!(line.deed, Deed::Command(_)) { mono(12.5) } else { medium(13.5) };
                let room = if note.is_empty() { 0.0 } else { ui.painter().layout_no_wrap(note.into(), egui::FontId::proportional(12.0), p().faint).size().x + 10.0 };
                let noted = ui.available_width() - room >= 120.0;
                ui.scope(|ui| {
                    ui.set_max_width((ui.available_width() - if noted { room } else { 0.0 }).max(40.0));
                    ui.add(egui::Label::new(RichText::new(&name).font(font).color(p().text)).truncate());
                });
                if noted && !note.is_empty() {
                    ui.label(RichText::new(note).size(12.0).color(p().faint));
                }
            });
        });
        moved
    }

    fn app_logo(&self, ui: &mut Ui, app: &str, size: f32) -> egui::Response {
        let at = self.core.lock().settings.tools.iter().find(|t| tools::slug(&t.name) == tools::slug(app)).map(|t| t.url.clone()).unwrap_or_default();
        tool_logo(ui, app, &at, size)
    }

    fn add_rule(&mut self, ui: &mut Ui) {
        let Some(mut adding) = self.rules.adding.take() else { return };
        let (mut add, mut cancel) = (false, !egui::Popup::is_any_open(ui.ctx()) && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::Escape)));
        let ready = if adding.app { adding.act.is_some() } else { !adding.text.trim().is_empty() };
        ui.add_space(8.0);
        let wide = ui.available_width() >= WIDE;
        let buttons = |ui: &mut Ui, add: &mut bool, cancel: &mut bool| {
            *add |= ui.add_enabled(ready, primary_button("Add")).clicked();
            *cancel |= ui.add(secondary_button("Cancel")).clicked();
        };
        ui.allocate_ui_with_layout(egui::vec2(ui.available_width(), 34.0), Layout::right_to_left(Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            if wide {
                buttons(ui, &mut add, &mut cancel);
            }
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                if choice(ui, "Rule for", &mut adding.app, &[(false, "Command"), (true, "App action")]) {
                    (adding.error, adding.focus) = ("", !adding.app);
                    if adding.app && self.rules.learning.is_none() {
                        let core = self.core.clone();
                        self.rules.learning = Some(spawn_job(ui.ctx(), move || tools::learn_actions(&core)));
                    }
                }
                if adding.app {
                    self.pick_action(ui, &mut adding);
                } else {
                    let edit = egui::TextEdit::singleline(&mut adding.text).id(egui::Id::new("rule-command")).font(mono(12.5)).hint_text("docker push");
                    let field = ui.add(text_field(edit.desired_width(f32::INFINITY)));
                    self.hot.insert("rule-command", field.rect);
                    if std::mem::take(&mut adding.focus) {
                        field.request_focus();
                    }
                    if field.changed() {
                        adding.error = "";
                    }
                    add |= ready && field.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
                }
            });
        });
        if !wide {
            ui.add_space(8.0);
            ui.allocate_ui_with_layout(egui::vec2(ui.available_width(), 34.0), Layout::right_to_left(Align::Center), |ui| buttons(ui, &mut add, &mut cancel));
        }
        if !adding.error.is_empty() {
            ui.add_space(6.0);
            quiet(ui, adding.error, p().bad);
        }
        ui.add_space(10.0);
        if add {
            let (above, own, _) = self.rule_lists();
            let deed = if adding.app { adding.act.clone().map(|(app, action)| Deed::App(app, action)).ok_or("") } else { wanted(&adding.text, adding.say, &[own, above].concat()).map(Deed::Command) };
            match deed {
                Ok(deed) => {
                    self.place_rule(&deed, Some(adding.say));
                    return;
                }
                Err(why) => (adding.error, adding.focus) = (why, true),
            }
        }
        if !cancel {
            self.rules.adding = Some(adding);
        }
    }

    fn pick_action(&mut self, ui: &mut Ui, adding: &mut Adding) {
        let known: Vec<tools::Tool> = self.core.lock().settings.tools.iter().filter(|t| !t.actions.is_empty()).cloned().collect();
        if known.is_empty() {
            if self.rules.learning.is_some() {
                quiet(ui, "Asking your tools what they can do…", p().faint);
            } else if !self.core.lock().settings.tools.is_empty() {
                quiet(ui, "Your tools did not say what they can do.", p().warn);
            } else if ui.add(secondary_button("Add a tool first")).clicked() {
                self.open_connectors();
            }
            return;
        }
        let shown = adding.act.as_ref().map_or_else(|| "Choose an action".to_string(), |(app, action)| format!("{app} · {}", readable(action)));
        let button = drop_button(ui, "Action", RichText::new(shown).size(13.0).color(p().text));
        self.hot.insert("rule-action", button.rect);
        egui::Popup::menu(&button).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside).show(|ui| {
            menu_list(ui);
            ui.set_width(260.0);
            filters::names(ui, button.id.with("find"), "Search actions", button.clicked(), |ui, query| {
                for tool in &known {
                    for action in tool.actions.iter().filter(|action| tool.name.to_lowercase().contains(query) || readable(action).to_lowercase().contains(query)) {
                        let on = adding.act.as_ref().is_some_and(|(app, act)| *app == tool.name && act == action);
                        let row = menu_row(ui, action, on, |ui| {
                            tool_logo(ui, &tool.name, &tool.url, 16.0);
                            filters::words(ui, &readable(action));
                        });
                        if row.clicked() {
                            adding.act = Some((tool.name.clone(), action.clone()));
                            ui.close();
                        }
                    }
                }
            });
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_rule_moves_everywhere_or_for_one_project_and_goes_back() {
        let dir = crate::core::tests::TestDir::new();
        let (core, id) = crate::core::tests::thread(&dir);
        let project = core.lock().thread(&id).unwrap().project.clone();
        let mut app = App::new(core.clone(), core.store.lock().unwrap(), Default::default());
        let says = |deed: &Deed| gate::said(&core.lock().rules(&project), deed);
        let deploy = Deed::Command("aws deploy".into());
        app.place_rule(&deploy, Some(Say::Block));
        app.place_rule(&Deed::Push, Some(Say::Ask));
        assert_eq!((says(&deploy), says(&Deed::Push)), (Some(Say::Block), Some(Say::Ask)));
        app.place_rule(&Deed::Push, Some(Say::Allow));
        assert_eq!(core.lock().settings.rules.len(), 1, "a rule put back where it starts is not kept");
        app.rules.project = project.clone();
        app.place_rule(&deploy, Some(Say::Allow));
        app.place_rule(&Deed::PushMain, Some(Say::Block));
        assert_eq!((says(&deploy), says(&Deed::PushMain)), (Some(Say::Allow), Some(Say::Block)));
        let (above, own, asks) = app.rule_lists();
        assert!(lines(&above, &own, asks).iter().filter(|line| line.changed).map(|line| &line.deed).eq([&Deed::PushMain, &deploy]));
        app.place_rule(&deploy, Some(Say::Block));
        app.place_rule(&Deed::PushMain, None);
        assert!(core.lock().project(&project).unwrap().overrides.rules.is_empty());
        assert_eq!(says(&deploy), Some(Say::Block));
    }

    #[test]
    fn a_shipped_rule_goes_back_to_what_leo_ships() {
        let dir = crate::core::tests::TestDir::new();
        let (core, id) = crate::core::tests::thread(&dir);
        let project = core.lock().thread(&id).unwrap().project.clone();
        let mut app = App::new(core.clone(), core.store.lock().unwrap(), Default::default());
        let [root, rebase] = ["root", "rebase"].map(|key| Deed::Shipped(key.into()));
        let says = |deed: &Deed| gate::said(&core.lock().rules(&project), deed);
        app.place_rule(&root, Some(Say::Ask));
        assert_eq!(says(&root), Some(Say::Ask));
        app.place_rule(&root, Some(Say::Block));
        assert!(core.lock().settings.rules.is_empty(), "a rule put back where it starts is not kept");
        for say in [Say::Ask, Say::Allow] {
            app.place_rule(&rebase, Some(say));
            assert_eq!(says(&rebase), Some(say), "a pick holds whichever way command approvals are set later");
        }
        app.rules.project = project.clone();
        app.place_rule(&rebase, Some(Say::Block));
        assert_eq!(says(&rebase), Some(Say::Block));
        app.place_rule(&rebase, None);
        assert_eq!(says(&rebase), Some(Say::Allow), "a project goes back to the rule for all projects");
    }

    #[test]
    fn a_typed_command_is_tidied_or_refused_with_a_reason() {
        assert_eq!(wanted("  $ docker   push ", Say::Ask, &[]), Ok("docker push".into()));
        for (text, say) in [("", Say::Ask), ("a && b", Say::Block), ("sudo rm", Say::Allow), ("x $(y)", Say::Ask)] {
            assert!(wanted(text, say, &[]).is_err(), "{text}");
        }
        assert!(wanted("sudo", Say::Block, &[]).is_ok());
        assert_eq!(wanted("sudo ls", Say::Allow, &[]), Err("This is under Blocked. Move that rule first"));
        assert_eq!(wanted("cp x ~/.ssh/config", Say::Allow, &[]), Err("Leo always blocks this one"));
        let root = Rule { deed: Deed::Shipped("root".into()), say: Say::Allow };
        assert!(wanted("sudo ls", Say::Allow, std::slice::from_ref(&root)).is_ok() && wanted("sudo rm -rf ~", Say::Allow, &[root]).is_err());
    }

    #[test]
    fn the_page_sorts_every_rule_under_what_happens() {
        let dir = crate::core::tests::TestDir::new();
        let core = dir.core();
        core.update(|st| {
            st.settings.rules = vec![Rule { deed: Deed::Command("aws deploy".into()), say: Say::Block }, Rule { deed: Deed::App("Linear".into(), "create_issue".into()), say: Say::Ask }];
        });
        let mut app = App::new(core.clone(), core.store.lock().unwrap(), Default::default());
        app.rules.adding = Some(Adding { say: Say::Allow, app: false, text: "sudo ls".into(), act: None, error: "Leo always blocks this one", focus: true });
        let ctx = egui::Context::default();
        crate::theme::install(&ctx);
        for width in [380.0, 800.0] {
            let input = || egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(width, 3000.0))), ..Default::default() };
            let _ = ctx.run_ui(input(), |ui| app.rules_page(ui));
            let out = ctx.run_ui(input(), |ui| app.rules_page(ui));
            let text: Vec<String> = out.shapes.iter().filter_map(|s| if let egui::Shape::Text(t) = &s.shape { Some(t.galley.text().to_string()) } else { None }).collect();
            let at = |words: &str| text.iter().position(|t| t == words).unwrap_or_else(|| panic!("{words} at {width}: {text:?}"));
            assert!(at("Needs my OK") < at("Push to main") && at("Push to main") < at("Create issue") && at("Create issue") < at("aws deploy"));
            assert!(at("aws deploy") < at("Push other branches") && at("Leo always blocks this one") < at("Push other branches"));
        }
        let menu = egui::Id::new("a-menu");
        let mut escape = |open: bool| {
            let events = vec![egui::Event::Key { key: Key::Escape, physical_key: None, pressed: true, repeat: false, modifiers: Default::default() }];
            let _ = ctx.run_ui(egui::RawInput { events, ..Default::default() }, |ui| {
                if open {
                    egui::Popup::open_id(ui.ctx(), menu);
                }
                app.rules_page(ui);
            });
            app.rules.adding.is_some()
        };
        assert!(escape(true));
        let _ = ctx.run_ui(Default::default(), |_| {});
        assert!(!escape(false));
    }
}
