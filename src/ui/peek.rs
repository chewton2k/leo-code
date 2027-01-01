use super::*;

const WIDTH: f32 = 300.0;
const PULLS: usize = 6;
const GIST: usize = 220;

#[derive(Default)]
struct Peek<'a> {
    title: &'a str,
    status: (String, Color32),
    facts: String,
    project: Option<&'a Project>,
    project_name: &'a str,
    mac: Option<&'a str>,
    branch: Option<String>,
    folder: Option<String>,
    model: Option<(Provider, String)>,
    said: String,
    changed: Option<(usize, usize, usize)>,
    pulls: Vec<String>,
}

fn gist(text: &str) -> String {
    let (mut code, mut out) = (false, String::new());
    for line in crate::github::shown(text).lines().map(str::trim) {
        if line.starts_with("```") {
            code = !code;
            continue;
        }
        let line = match line.split_once(' ') {
            Some((mark, rest)) if mark.chars().all(|c| "#>-*+".contains(c)) => rest.trim_start(),
            _ => line,
        };
        if code || line.is_empty() || line.starts_with('|') {
            continue;
        }
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(&composer::unmarked(line));
        if out.chars().count() > GIST {
            return out.chars().take(GIST).collect::<String>().trim_end().to_owned() + "…";
        }
    }
    out
}

fn fact(ui: &mut Ui, mark: impl FnOnce(&mut Ui), text: &str) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        ui.allocate_ui_with_layout(egui::Vec2::splat(16.0), Layout::centered_and_justified(egui::Direction::LeftToRight), mark);
        ui.add(egui::Label::new(RichText::new(text).size(12.5).color(p().muted)).truncate());
    });
}

fn ago(now: i64, busy: bool, turn: u64, at: i64) -> Option<String> {
    let age = compact_age(now, at);
    (!busy && turn > 0).then(|| if age == "now" { "just now".into() } else { format!("{age} ago") })
}

fn card_beside(resp: &egui::Response) -> Option<egui::Tooltip<'_>> {
    let mut tip = egui::Tooltip::for_enabled(resp);
    if !tip.popup.is_open() || egui::DragAndDrop::has_any_payload(&resp.ctx) {
        return None;
    }
    tip.popup = tip.popup.align(egui::RectAlign::RIGHT_START).width(WIDTH).frame(Frame::popup(&resp.ctx.global_style()).inner_margin(12));
    Some(tip.gap(10.0))
}

fn rule(ui: &mut Ui) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 9.0), Sense::hover());
    ui.painter().hline(rect.x_range(), rect.center().y, Stroke::new(1.0, p().line));
}

impl App {
    pub(super) fn peek_thread(&mut self, resp: &egui::Response, t: &Thread, project: Option<&Project>) {
        let Some(tip) = card_beside(resp) else { return };
        let ctx = resp.ctx.clone();
        let said = if t.busy() {
            self.cached_child_line(&ctx, &t.id, t.rev).to_owned()
        } else {
            let st = self.core.lock();
            gist(st.thread(&t.id).and_then(|t| t.final_text.as_deref()).unwrap_or_default())
        };
        let now = crate::core::unix_now();
        let status = match t.status {
            _ if t.archived => ("Archived".to_string(), p().faint),
            Status::WaitingApproval => ("Needs you".into(), p().warn),
            Status::Running | Status::Stopping => {
                let since = self.core.turn_started_at(&t.id, t.turn).map(|(at, _)| sidebar::working_time(at.elapsed()).0);
                (since.map_or_else(|| "Working".into(), |since| format!("Working {since}")), p().running)
            }
            Status::Failed => ("Failed".into(), p().bad),
            _ if t.snooze.is_some() => ("Snoozed".into(), p().faint),
            _ if t.settled => ("Settled".into(), p().faint),
            _ if t.status == Status::Cancelled || t.last_turn_stopped => ("Stopped".into(), p().faint),
            _ if t.turn == 0 => (if t.imported.is_some() { "Imported" } else { "New" }.into(), p().faint),
            _ => ("Done".into(), p().faint),
        };
        let turns = match t.usage.turns {
            0 => None,
            1 => Some("1 turn".to_string()),
            n => Some(format!("{n} turns")),
        };
        let pulls = self.links_of(&ctx, t);
        let (branch, model) = {
            let st = self.core.lock();
            (sidebar::worktree_branch(&st, t), model_label(&st, &t.model))
        };
        let effort = t.effort.as_deref().map(|effort| format!(" {}", crate::state::effort_label(effort))).unwrap_or_default();
        let peek = Peek {
            title: &t.title,
            status,
            facts: turns.into_iter().chain(ago(now, t.busy(), t.turn, t.last_active)).map(|fact| format!(" · {fact}")).collect(),
            project,
            project_name: project.map_or("", |project| &project.name),
            mac: None,
            folder: t.cwd.as_ref().filter(|_| branch.is_some()).map(|cwd| import::short_name(Path::new(cwd))),
            branch,
            model: Some((t.provider, format!("{model}{effort}"))),
            said,
            changed: t.harness.changed.filter(|changed| changed.files > 0).map(|changed| (changed.files, changed.added, changed.removed)),
            pulls,
        };
        let dir = project.map_or("", |project| &project.path);
        tip.show(|ui| self.peek_card(ui, &peek, dir));
    }

    pub(super) fn peek_remote_thread(&mut self, resp: &egui::Response, mac: &crate::remote::LinkedMac, t: &remote_view::RemoteThreadSummary, (word, ink): (&str, Color32)) {
        let Some(tip) = card_beside(resp) else { return };
        let effort = t.effort_label.as_deref().map(|effort| format!(" {effort}")).unwrap_or_default();
        let peek = Peek {
            title: &t.title,
            status: (word.into(), ink),
            facts: ago(crate::core::unix_now(), t.busy, t.turn, t.last_active).map(|ago| format!(" · {ago}")).unwrap_or_default(),
            mac: Some(&mac.name),
            branch: t.branch.clone(),
            model: Some((t.provider, format!("{}{effort}", t.model_label))),
            ..Default::default()
        };
        tip.show(|ui| self.peek_card(ui, &peek, ""));
    }

    fn peek_card(&mut self, ui: &mut Ui, peek: &Peek, dir: &str) {
        ui.set_width(WIDTH);
        ui.spacing_mut().item_spacing.y = 5.0;
        let mut title = egui::text::LayoutJob::simple(peek.title.to_owned(), medium(13.5), p().text, WIDTH);
        title.wrap.max_rows = 3;
        ui.label(title);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 0.0;
            ui.label(RichText::new(&peek.status.0).size(12.0).color(peek.status.1));
            ui.label(RichText::new(&peek.facts).size(12.0).color(p().faint));
        });
        ui.add_space(3.0);
        if !peek.project_name.is_empty() {
            fact(ui, |ui| match peek.project {
                Some(project) => { self.project_badge(ui, project, 16.0, Sense::hover()); }
                None => { ui.label(ico(icon::FOLDER_SIMPLE).size(14.0).color(p().faint)); }
            }, peek.project_name);
        }
        for (glyph, text) in [(icon::LAPTOP, peek.mac), (icon::GIT_BRANCH, peek.branch.as_deref()), (icon::FOLDER_SIMPLE, peek.folder.as_deref())] {
            if let Some(text) = text {
                fact(ui, |ui| { ui.label(ico(glyph).size(14.0).color(p().faint)); }, text);
            }
        }
        if let Some((provider, model)) = &peek.model {
            fact(ui, |ui| { ui.add(provider_logo(*provider, 14.0)); }, model);
        }
        if !peek.said.is_empty() || peek.changed.is_some() {
            rule(ui);
        }
        if !peek.said.is_empty() {
            let mut said = egui::text::LayoutJob::simple(peek.said.clone(), egui::FontId::proportional(12.5), p().muted, WIDTH);
            said.wrap.max_rows = 4;
            ui.label(said);
        }
        if let Some((files, added, removed)) = peek.changed {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                ui.label(RichText::new(format!("Last turn changed {files} {}", if files == 1 { "file" } else { "files" })).size(12.0).color(p().faint));
                ui.label(RichText::new(format!("+{added}")).font(mono(11.5)).color(p().added()));
                ui.label(RichText::new(format!("−{removed}")).font(mono(11.5)).color(p().removed()));
            });
        }
        if peek.pulls.is_empty() {
            return;
        }
        rule(ui);
        for url in peek.pulls.iter().take(PULLS) {
            let (title, glyph, color, _) = self.pull_brief(ui.ctx(), dir, url);
            fact(ui, |ui| { ui.label(ico(glyph).size(14.0).color(color)); }, &title);
        }
        if peek.pulls.len() > PULLS {
            ui.label(RichText::new(format!("+{} more", peek.pulls.len() - PULLS)).size(12.0).color(p().faint));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_last_reply_is_shown_as_plain_words() {
        assert_eq!(gist("## Done\n\n- **Fixed** the `login` test\n```rust\nfn a() {}\n```\n| a | b |\nAll pass."), "Done Fixed the login test All pass.");
        assert_eq!(gist(""), "");
        assert_eq!(gist("**All** good\n---"), "All good ---");
        let long = gist(&"word ".repeat(200));
        assert!(long.ends_with('…') && long.chars().count() <= GIST + 1);
    }

    #[test]
    fn resting_on_a_thread_shows_what_it_did_and_leaving_hides_it() {
        let dir = crate::core::tests::TestDir::new();
        let store = crate::store::Store::open(dir.0.join("data"));
        let lock = store.lock().unwrap();
        let mut app = App::new(Core::new(store, || {}), lock, Default::default());
        let folder = dir.0.join("campus");
        std::fs::create_dir_all(&folder).unwrap();
        let project = app.core.open_project(folder.to_str().unwrap());
        let id = app.core.new_thread(&project, Provider::Codex, "default", None);
        let urls: Vec<String> = (1..=9).map(|n| format!("https://github.com/o/r/pull/{n}")).collect();
        app.core.edit(&id, |t| {
            (t.title, t.turn, t.usage.turns, t.last_active) = ("Fix the login test".into(), 3, 3, crate::core::unix_now() - 7200);
            t.final_text = Some("**Fixed** the clock.".into());
            t.harness.changed = Some(crate::state::TurnChanged { turn: 3, files: 2, added: 41, removed: 7 });
            t.items.push(Item { done: true, ..Item::new(Kind::Assistant, urls.join("\n")) });
        });
        for url in &urls {
            app.known_brief(url, "Say when it is late", "MERGED");
        }
        let ctx = egui::Context::default();
        crate::theme::install(&ctx);
        ctx.enable_accesskit();
        let mut time = 0.0;
        let mut frame = |app: &mut App, to: Option<egui::Pos2>| {
            time += 0.3;
            let screen = Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(900.0, 700.0)));
            let input = egui::RawInput { screen_rect: screen, time: Some(time), events: to.map(egui::Event::PointerMoved).into_iter().collect(), ..Default::default() };
            let out = ctx.run_ui(input, |ui| {
                ui.scope_builder(egui::UiBuilder::new().max_rect(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(296.0, 700.0))), |ui| app.sidebar(ui));
            });
            let nodes = out.platform_output.accesskit_update.map(|update| update.nodes).unwrap_or_default();
            nodes.iter().filter_map(|(_, node)| node.value().or(node.label()).map(str::to_owned)).collect::<Vec<_>>()
        };
        let away = egui::pos2(800.0, 600.0);
        for _ in 0..3 {
            frame(&mut app, Some(away));
        }
        let row = app.slots.iter().find(|slot| slot.held == carry::Held::Thread(id.clone())).unwrap().head.center();
        let has = |seen: &[String], text: &str| seen.iter().any(|label| label == text);
        frame(&mut app, Some(row));
        let mut seen = vec![];
        for _ in 0..6 {
            seen = frame(&mut app, None);
        }
        for text in ["Fixed the clock.", "Last turn changed 2 files", "+41", "−7", " · 3 turns · 2h ago", "#9 Say when it is late", "+3 more"] {
            assert!(has(&seen, text), "{text}: {seen:?}");
        }
        for _ in 0..3 {
            seen = frame(&mut app, Some(away));
        }
        assert!(!has(&seen, "Fixed the clock."));
    }
}
