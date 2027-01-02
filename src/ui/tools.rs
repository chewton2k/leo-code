use super::settings::{quiet, tip_icon_button};
use super::*;
use crate::tools::{self, Draft, Fault, Own, Tool};
use std::sync::atomic::{AtomicBool, Ordering};

const LABEL: f32 = 130.0;

const ROW: f32 = 46.0;
const ADDRESS: f32 = 290.0;
const CONTROLS: f32 = 172.0;

struct Form {
    draft: Draft,
    editing: Option<String>,
    error: String,
    soft: bool,
    focus: bool,
    job: super::Trial<Tool, Fault>,
}

impl Drop for Form {
    fn drop(&mut self) {
        if let Some((stop, _)) = &self.job {
            stop.store(true, Ordering::SeqCst);
        }
    }
}

#[derive(Default)]
pub(super) struct Tools {
    form: Option<Form>,
    removing: Option<String>,
    leaving: Option<(Tool, Job<Result<(), String>>)>,
    own: Vec<Own>,
    reading: Option<Job<Vec<Own>>>,
    pub(super) read: bool,
    only: Option<Provider>,
}

fn done<T>(job: &Job<T>) -> Option<T> {
    job.lock().unwrap_or_else(|e| e.into_inner()).take()
}

fn counted(found: u32) -> String {
    format!("{found} {}", if found == 1 { "tool" } else { "tools" })
}

fn line<R>(ui: &mut Ui, label: &str, add: impl FnOnce(&mut Ui, Option<egui::Id>) -> R) -> R {
    let out = if ui.available_width() < 440.0 {
        let id = (!label.is_empty()).then(|| ui.label(RichText::new(label).size(13.0).color(p().faint)).id);
        if id.is_some() {
            ui.add_space(6.0);
        }
        add(ui, id)
    } else {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 12.0;
            let id = ui.allocate_ui_with_layout(egui::vec2(LABEL, 32.0), Layout::left_to_right(Align::Center), |ui| {
                ui.set_width(LABEL);
                (!label.is_empty()).then(|| ui.label(RichText::new(label).color(p().muted)).id)
            }).inner;
            add(ui, id)
        }).inner
    };
    ui.add_space(10.0);
    out
}

fn field(ui: &mut Ui, label: &str, hint: &str, value: &mut String, focus: bool) -> bool {
    line(ui, label, |ui, name| {
        let mut edit = egui::TextEdit::singleline(value).id(egui::Id::new(("shared-tool", label))).hint_text(hint.to_string()).password(label == "Secret");
        if matches!(label, "Web address" | "Command") {
            edit = edit.font(mono(13.0));
        }
        let mut response = ui.add(text_field(edit).desired_width(f32::INFINITY));
        if let Some(name) = name {
            response = response.labelled_by(name);
        }
        if focus {
            response.request_focus();
            response.scroll_to_me(None);
        }
        response.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter))
    })
}

fn rule(ui: &Ui) {
    let r = ui.cursor();
    ui.painter().hline(r.x_range(), r.min.y, Stroke::new(1.0, p().line));
}

pub(super) fn heading<R>(ui: &mut Ui, mark: Option<(&str, Color32)>, title: &str, note: &str, right: impl FnOnce(&mut Ui) -> R) -> R {
    ui.add_space(24.0);
    let out = ui.allocate_ui_with_layout(egui::vec2(ui.available_width(), 30.0), Layout::right_to_left(Align::Center), |ui| {
        let out = right(ui);
        ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = 7.0;
            if let Some((glyph, ink)) = mark {
                ui.label(ico(glyph).size(14.0).color(ink));
            }
            settings_label(ui, title);
            ui.add(egui::Label::new(RichText::new(note).size(12.0).color(p().faint)).truncate());
        });
        out
    });
    ui.add_space(4.0);
    out.inner
}

struct Entry<'a> {
    name: &'a str,
    note: &'a str,
    at: &'a str,
    ink: Color32,
}

fn entry(ui: &mut Ui, first: bool, shown: Entry, right: impl FnOnce(&mut Ui)) {
    if !first {
        rule(ui);
    }
    ui.allocate_ui_with_layout(egui::vec2(ui.available_width(), ROW), Layout::right_to_left(Align::Center), |ui| {
        ui.spacing_mut().item_spacing.x = 12.0;
        ui.allocate_ui_with_layout(egui::vec2(CONTROLS, ROW), Layout::right_to_left(Align::Center), |ui| {
            ui.set_width(CONTROLS);
            right(ui);
        });
        ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
            tool_logo(ui, shown.name, shown.at, 20.0);
            let width = ui.available_width();
            let named = if width < ADDRESS { width } else { width * 0.42 };
            ui.allocate_ui_with_layout(egui::vec2(named, ROW), Layout::left_to_right(Align::Center), |ui| {
                ui.set_width(named);
                let room = if shown.note.is_empty() { 0.0 } else { 26.0 };
                ui.scope(|ui| {
                    ui.set_max_width((named - room).max(40.0));
                    ui.add(egui::Label::new(RichText::new(shown.name).font(medium(13.5)).color(shown.ink)).truncate());
                });
                if room > 0.0 {
                    info(ui, shown.note);
                }
            });
            if named < width {
                ui.add(egui::Label::new(RichText::new(shown.at).font(mono(12.0)).color(p().faint)).truncate());
            }
        });
    });
}

impl App {
    fn poll_tools(&mut self, ctx: &egui::Context) {
        if let Some(own) = self.tools.reading.as_ref().and_then(done) {
            (self.tools.own, self.tools.reading) = (own, None);
        }
        if !self.tools.read {
            self.tools.read = true;
            self.read_own_tools(ctx);
        }
        let tried = self.tools.form.as_ref().and_then(|form| form.job.as_ref()).and_then(|(_, job)| done(job));
        if let Some(tried) = tried
            && let Some(mut form) = self.tools.form.take()
        {
            form.job = None;
            match tried {
                Ok(tool) => {
                    if let Some(found) = tool.found {
                        self.toast(format!("{} · {}", tool.name, counted(found)));
                    }
                    tools::put(&self.core, tool, form.editing.as_deref());
                }
                Err(fault) => {
                    (form.error, form.soft) = (fault.text, fault.soft);
                    self.tools.form = Some(form);
                }
            }
        }
        if let Some(left) = self.tools.leaving.as_ref().and_then(|(_, job)| done(job))
            && let Some((tool, _)) = self.tools.leaving.take()
        {
            match left {
                Ok(()) => {
                    tools::change(&self.core, |tools| tools.retain(|t| t.id != tool.id));
                    self.toast(format!("Removed {}", tool.name));
                }
                Err(why) => self.toast_as(Tone::Bad, why),
            }
        }
    }

    fn read_own_tools(&mut self, ctx: &egui::Context) {
        if !cfg!(test) && self.tools.reading.is_none() {
            self.tools.reading = Some(spawn_job(ctx, tools::own));
        }
    }

    pub(super) fn tools_section(&mut self, ui: &mut Ui) {
        self.poll_tools(ui.ctx());
        let list = self.core.lock().settings.tools.clone();
        let free = self.tools.form.is_none();
        let add = heading(ui, None, "Tools", "Every agent can use these", |ui| {
            let words = (ico(icon::PLUS).size(13.0).color(p().muted), RichText::new("Add a tool").size(12.5).color(p().text));
            ui.add_enabled(free, egui::Button::new(words).corner_radius(8).min_size(egui::vec2(0.0, 28.0)))
        }).clicked();
        if add {
            self.tools.form = Some(Form { draft: Draft::default(), editing: None, error: String::new(), soft: false, focus: true, job: None });
        }
        settings_rows(ui, |ui| {
            let editing = self.tools.form.as_ref().and_then(|form| form.editing.clone());
            for (i, tool) in list.iter().enumerate() {
                if editing.as_ref() == Some(&tool.id) {
                    if i > 0 {
                        rule(ui);
                    }
                    self.tool_form(ui, &list);
                } else {
                    self.shared_tool_row(ui, tool, i == 0);
                }
            }
            if self.tools.form.as_ref().is_some_and(|form| form.editing.is_none()) {
                if !list.is_empty() {
                    rule(ui);
                }
                self.tool_form(ui, &list);
            } else if list.is_empty() {
                ui.add_space(12.0);
                quiet(ui, "No tools yet.", p().faint);
                ui.add_space(12.0);
            }
        });
        self.own_tools(ui, &list);
        self.confirm_tool_removal(ui.ctx(), &list);
    }

    fn shared_tool_row(&mut self, ui: &mut Ui, tool: &Tool, first: bool) {
        let name = tools::slug(&tool.name);
        let having: Vec<&str> = self.tools.own.iter().filter(|own| tools::slug(&own.name) == name).flat_map(|own| &own.by).map(|p| p.label()).collect();
        let note = match having.as_slice() {
            [] => String::new(),
            [one] => format!("{one} keeps its own tool with this name."),
            many => format!("{} keep their own tool with this name.", many.join(" and ")),
        };
        let address = if tool.url.is_empty() { tools::shown(&tool.command, true) } else { tools::shown(&tool.url, false) };
        let (mut on, mut edit, mut remove) = (tool.on, false, false);
        let free = self.tools.leaving.is_none() && self.tools.form.is_none();
        let shown = Entry { name: &tool.name, note: &note, at: &address, ink: if tool.on { p().text } else { p().muted } };
        entry(ui, first, shown, |ui| {
            let more = tip_icon_button(ui, icon::DOTS_THREE, &format!("More for {}", tool.name), true);
            egui::Popup::menu(&more).show(|ui| {
                menu_list(ui);
                ui.add_enabled_ui(free, |ui| {
                    if menu_item(ui, icon::PENCIL_SIMPLE, "Edit", "", p().text).clicked() {
                        edit = true;
                        ui.close();
                    }
                    if menu_item(ui, icon::TRASH, "Remove", "", p().bad).clicked() {
                        remove = true;
                        ui.close();
                    }
                });
            });
            switch(ui, &tool.name, &mut on);
            let (words, ink) = tool.found.map_or(("Did not answer".into(), p().warn), |found| (counted(found), p().faint));
            ui.add(egui::Label::new(RichText::new(words).size(12.0).color(ink)).extend());
        });
        if on != tool.on {
            tools::change(&self.core, |tools| tools.iter_mut().filter(|t| t.id == tool.id).for_each(|t| t.on = on));
        }
        if edit {
            self.tools.form = Some(Form { draft: Draft::of(tool), editing: Some(tool.id.clone()), error: String::new(), soft: false, focus: true, job: None });
        }
        if remove {
            self.tools.removing = Some(tool.id.clone());
        }
    }

    fn tool_form(&mut self, ui: &mut Ui, list: &[Tool]) {
        let Some(form) = self.tools.form.as_mut() else { return };
        let busy = form.job.is_some();
        let kept = list.iter().any(|t| Some(&t.id) == form.editing.as_ref() && !t.secret_name.is_empty());
        let (mut go, mut anyway, mut cancel) = (false, false, false);
        ui.add_space(18.0);
        ui.scope(|ui| {
            ui.set_max_width(ui.available_width().min(640.0));
            ui.add_enabled_ui(!busy, |ui| {
                let draft = &mut form.draft;
                go |= field(ui, "Name", "Linear", &mut draft.name, std::mem::take(&mut form.focus));
                if line(ui, "Runs from", |ui, _| choice(ui, "Runs from", &mut draft.runs, &[(false, "Web address"), (true, "Command")])) {
                    draft.at.clear();
                    (form.error, form.soft) = (String::new(), false);
                }
                let (at, hint) = if draft.runs { ("Command", "npx -y my-tool") } else { ("Web address", "https://example.com/mcp") };
                go |= field(ui, at, hint, &mut draft.at, false);
                if draft.runs {
                    line(ui, "", |ui, _| {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 7.0;
                            ui.label(ico(icon::WARNING).size(14.0).color(p().warn));
                            quiet(ui, "Runs on your Mac with your access.", p().warn);
                        });
                    });
                }
                go |= field(ui, "Secret name", "Optional", &mut draft.secret_name, false);
                go |= field(ui, "Secret", if kept { "Saved" } else { "Optional" }, &mut draft.secret, false);
            });
            if !form.error.is_empty() {
                line(ui, "", |ui, _| quiet(ui, &form.error, p().bad));
            }
            line(ui, "", |ui, _| {
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    let label = if busy { "Trying it…" } else if form.soft { "Try again" } else { "Save" };
                    go |= ui.add_enabled(!busy, primary_button(label)).clicked();
                    if form.soft && !busy {
                        anyway = ui.add(secondary_button("Save anyway")).clicked();
                    }
                    cancel = ui.add(secondary_button("Cancel")).clicked();
                });
            });
        });
        ui.add_space(10.0);
        if cancel {
            self.tools.form = None;
        } else if (go || anyway) && !busy {
            (form.error, form.soft) = (String::new(), false);
            if let Err(why) = form.draft.check(list, form.editing.as_deref()) {
                form.error = why.into();
                return;
            }
            let stop = Arc::new(AtomicBool::new(false));
            let old = list.iter().find(|t| Some(&t.id) == form.editing.as_ref()).cloned();
            let (core, draft, stopped) = (self.core.clone(), form.draft.clone(), stop.clone());
            form.job = Some((stop, spawn_job(ui.ctx(), move || tools::save(&core, &draft, old.as_ref(), anyway, &stopped))));
        }
    }

    fn own_tools(&mut self, ui: &mut Ui, shared: &[Tool]) {
        let mut only = self.tools.only;
        heading(ui, None, "Found in your agents", "Add one to share it with every agent", |ui| {
            let (words, logo) = only.map_or(("All agents", None), |provider| (provider.label(), Some(provider)));
            let words = RichText::new(words).size(13.0).color(p().text);
            let parts: egui::Atoms = match logo {
                Some(provider) => egui::Atoms::new((provider_logo(provider, 15.0), words)),
                None => egui::Atoms::new(words),
            };
            drop_list(ui, "Found in", parts, |ui| {
                if menu_choice(ui, Some(ico(icon::ROBOT).size(15.0).color(p().muted).into()), "All agents", "", only.is_none()).clicked() {
                    only = None;
                }
                for provider in Provider::ALL {
                    if menu_choice(ui, Some(provider_logo(provider, 15.0).into()), provider.label(), "", only == Some(provider)).clicked() {
                        only = Some(provider);
                    }
                }
            })
        });
        self.tools.only = only;
        let free = self.tools.form.is_none();
        let mut share = None;
        settings_rows(ui, |ui| {
            let here: Vec<&Own> = self.tools.own.iter().filter(|own| only.is_none_or(|provider| own.by.contains(&provider))).collect();
            if here.is_empty() {
                ui.add_space(12.0);
                quiet(ui, if self.tools.reading.is_some() { "Looking…" } else { "Nothing set up yet." }, p().faint);
                ui.add_space(12.0);
            }
            for (i, own) in here.into_iter().enumerate() {
                let at = own.shown();
                entry(ui, i == 0, Entry { name: &own.name, note: "", at: &at, ink: p().text }, |ui| {
                    ui.allocate_ui_with_layout(egui::vec2(58.0, 30.0), Layout::right_to_left(Align::Center), |ui| {
                        ui.set_width(58.0);
                        if shared.iter().any(|tool| tools::slug(&tool.name) == tools::slug(&own.name)) {
                            quiet(ui, "Shared", p().faint);
                        } else if !own.at.is_empty() && ui.add_enabled(free, secondary_button("Add")).on_hover_text(format!("Share {} with every agent", own.name)).clicked() {
                            share = Some(own.draft());
                        }
                    });
                    ui.allocate_ui_with_layout(egui::vec2(82.0, 30.0), Layout::left_to_right(Align::Center), |ui| {
                        ui.set_width(82.0);
                        ui.spacing_mut().item_spacing.x = 6.0;
                        for &provider in &own.by {
                            ui.add(provider_logo(provider, 16.0).alt_text(provider.label())).on_hover_text(provider.label());
                        }
                    });
                });
            }
            ui.add_space(24.0);
        });
        if let Some((draft, left_out)) = share {
            let error = if left_out { "Leo left its key out. Add it under Secret.".into() } else { String::new() };
            self.tools.form = Some(Form { draft, editing: None, error, soft: false, focus: true, job: None });
        }
    }

    fn confirm_tool_removal(&mut self, ctx: &egui::Context, list: &[Tool]) {
        let Some(id) = &self.tools.removing else { return };
        let Some(tool) = list.iter().find(|t| t.id == *id) else {
            self.tools.removing = None;
            return;
        };
        let body = if tool.secret_name.is_empty() { "New turns stop getting it." } else { "Its secret is deleted too." };
        let Some(go) = schedules::confirm(ctx, "tool-remove", &format!("Remove {}?", tool.name), body, "Remove", p().danger) else { return };
        self.tools.removing = None;
        if go {
            let id = tool.id.clone();
            self.tools.leaving = Some((tool.clone(), spawn_job(ctx, move || crate::keychain::forget(&id))));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shown(app: &mut App, ctx: &egui::Context, width: f32) -> String {
        let input = || egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(width, 900.0))), ..Default::default() };
        let _ = ctx.run_ui(input(), |ui| app.tools_section(ui));
        let out = ctx.run_ui(input(), |ui| app.tools_section(ui));
        out.shapes.iter().filter_map(|s| if let egui::Shape::Text(t) = &s.shape { Some(t.galley.text().to_string()) } else { None }).collect::<Vec<_>>().join("\n")
    }

    #[test]
    fn the_form_offers_to_save_a_silent_tool_and_never_shows_the_secret() {
        let dir = crate::core::tests::TestDir::new();
        let core = dir.core();
        let mut app = App::new(core.clone(), core.store.lock().unwrap(), Default::default());
        let ctx = egui::Context::default();
        crate::theme::install(&ctx);
        assert!(shown(&mut app, &ctx, 760.0).contains("No tools yet."));
        let draft = Draft { name: "Course checker".into(), runs: true, at: "npx -y checker".into(), secret_name: "KEY".into(), secret: "hush".into() };
        let result = |r: Result<Tool, Fault>| Some((Default::default(), Arc::new(Mutex::new(Some(r)))));
        let silent = Fault { text: "It did not answer.".into(), soft: true };
        app.tools.form = Some(Form { draft, editing: None, error: String::new(), soft: false, focus: false, job: result(Err(silent)) });
        for width in [360.0, 760.0] {
            let text = shown(&mut app, &ctx, width);
            for words in ["It did not answer.", "Try again", "Save anyway", "Runs on your Mac with your access.", "npx -y checker"] {
                assert!(text.contains(words), "{words}: {text}");
            }
            assert!(!text.contains("hush"), "{text}");
        }
        let stop = Arc::new(AtomicBool::new(false));
        app.tools.form.as_mut().unwrap().job = Some((stop.clone(), Default::default()));
        let text = shown(&mut app, &ctx, 760.0);
        assert!(text.contains("Trying it…") && !text.contains("Save anyway"), "{text}");
        app.tools.form = None;
        assert!(stop.load(Ordering::SeqCst), "closing the form must stop the trial");
    }

    #[test]
    fn a_saved_tool_replaces_the_one_edited_and_shows_who_has_its_own() {
        let dir = crate::core::tests::TestDir::new();
        let core = dir.core();
        let mut app = App::new(core.clone(), core.store.lock().unwrap(), Default::default());
        let ctx = egui::Context::default();
        crate::theme::install(&ctx);
        let tool = |id: &str, found: Option<u32>| Tool { id: id.into(), name: "Linear".into(), url: "https://example.com/mcp".into(), on: true, found, ..Default::default() };
        core.update(|st| st.settings.tools = vec![tool("old", None)]);
        assert!(shown(&mut app, &ctx, 760.0).contains("Did not answer"));
        let saved = Arc::new(Mutex::new(Some(Ok(tool("new", Some(12))))));
        app.tools.form = Some(Form { draft: Draft::default(), editing: Some("old".into()), error: String::new(), soft: false, focus: false, job: Some((Default::default(), saved)) });
        app.tools.own = vec![Own { name: "Figma".into(), at: "https://mcp.figma.com/mcp".into(), by: vec![Provider::Codex], ..Default::default() }];
        let text = shown(&mut app, &ctx, 760.0);
        assert!(text.contains("12 tools") && text.contains("Found in your agents") && text.contains("Figma") && text.contains("https://mcp.figma.com/mcp"), "{text}");
        assert_eq!(core.lock().settings.tools.iter().map(|t| t.id.as_str()).collect::<Vec<_>>(), ["new"]);
        app.tools.leaving = Some((tool("new", None), Arc::new(Mutex::new(Some(Ok(()))))));
        assert!(shown(&mut app, &ctx, 760.0).contains("No tools yet."));
    }
}
