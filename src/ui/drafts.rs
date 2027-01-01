use super::*;
use crate::memory::{find_secrets, secret_label, strip_secrets};
use crate::store::MessageDraft;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::ops::Range;

type Pastes = HashMap<String, String>;

const SIDE: &str = "side:";
const MAX_DRAFTS: usize = 200;
const MAX_DRAFT_BYTES: usize = 1 << 20;
const SAVE_EVERY: Duration = Duration::from_secs(1);
pub(super) const CHOOSE_FIRST: &str = "Choose Remove or Keep first";

#[derive(Default)]
pub(super) struct Desk {
    kept: HashMap<String, HashSet<u64>>,
    scans: HashMap<String, (u64, Vec<String>)>,
    focus: Option<String>,
    buttons: Option<[egui::Id; 2]>,
    restored: HashMap<String, (u64, i64)>,
    times: HashMap<String, (u64, i64)>,
    seen: u64,
    owners: (Option<String>, Option<String>),
    due: Option<Instant>,
    told: bool,
    long: bool,
}

fn hash_of(value: impl Hash) -> u64 {
    let mut hasher = DefaultHasher::new();
    value.hash(&mut hasher);
    hasher.finish()
}

fn mark_of(text: &str, pastes: &Pastes) -> u64 {
    let chips = pastes.iter().fold(0u64, |sum, (name, full)| sum ^ hash_of((name, full.len(), full.as_ptr() as usize)));
    hash_of((text, chips))
}

fn used_chips(text: &str, pastes: &Pastes) -> Pastes {
    composer::chip_ranges(text, pastes).into_iter().filter_map(|(.., name)| pastes.get(&name).map(|full| (name.clone(), full.clone()))).collect()
}

fn draft_from(at: i64, now: i64) -> String {
    use crate::core::{clock, day_start, local_tm, weekday};
    let today = day_start(now);
    if at >= today {
        return format!("Draft from {}", clock(at));
    }
    if at >= day_start(today - 1) {
        return "Draft from yesterday".into();
    }
    let tm = local_tm(at);
    format!("Draft from {} {} {}", schedules::DAY_NAMES[weekday(at)], tm.tm_mday, schedules::MONTHS[tm.tm_mon.rem_euclid(12) as usize])
}

pub(super) fn remember_undo(ctx: &egui::Context, edit_id: egui::Id, before: &str, after: &str, at: usize) {
    let Some(mut state) = egui::TextEdit::load_state(ctx, edit_id) else { return };
    let one = |at: usize| egui::text::CCursorRange::one(egui::text::CCursor::new(at));
    let mut undoer = state.undoer();
    undoer.add_undo(&(state.cursor.char_range().unwrap_or_else(|| one(before.chars().count())), before.to_owned()));
    undoer.add_undo(&(one(at), after.to_owned()));
    state.set_undoer(undoer);
    state.cursor.set_char_range(Some(one(at)));
    state.store(ctx, edit_id);
}

impl Desk {
    pub(super) fn found(&mut self, owner: &str, text: &str, pastes: &Pastes) -> &[String] {
        let mark = mark_of(text, pastes);
        if self.scans.get(owner).is_none_or(|(seen, _)| *seen != mark) {
            let mut found: Vec<String> = Vec::new();
            let mut scan = |part: &str| {
                for Range { start, end } in find_secrets(part) {
                    if !found.iter().any(|known| *known == part[start..end]) {
                        found.push(part[start..end].to_owned());
                    }
                }
            };
            let mut plain = 0;
            for (start, end, _, _, name) in composer::chip_ranges(text, pastes) {
                scan(&text[plain..start]);
                scan(pastes.get(&name).map_or("", String::as_str));
                plain = end;
            }
            scan(&text[plain..]);
            if let Some(kept) = self.kept.get(owner) {
                found.retain(|secret| !kept.contains(&hash_of(secret)));
            }
            if self.scans.len() > 8 {
                self.scans.clear();
            }
            self.scans.insert(owner.to_owned(), (mark, found));
        }
        &self.scans[owner].1
    }

    pub(super) fn holds(&mut self, owner: &str, text: &str, pastes: &Pastes) -> bool {
        let held = !self.found(owner, text, pastes).is_empty();
        if held {
            self.focus = Some(owner.to_owned());
        }
        held
    }

    pub(super) fn forget(&mut self, owner: &str) {
        self.kept.remove(owner);
        self.scans.remove(owner);
        self.restored.remove(owner);
    }

    pub(super) fn focused_button(&self, ctx: &egui::Context) -> Option<egui::Id> {
        ctx.memory(|m| m.focused()).filter(|id| self.buttons.is_some_and(|buttons| buttons.contains(id)))
    }

    pub(super) fn secret_row(&mut self, ui: &mut Ui, owner: &str, edit_id: egui::Id, draft: &mut String, pastes: &mut Pastes, escaped: Option<egui::Id>) -> bool {
        let found = self.found(owner, draft, pastes).to_vec();
        let Some(first) = found.first() else { return false };
        let title = if found.len() == 1 { "This looks like a secret key".to_string() } else { format!("{} things look like secret keys", found.len()) };
        let words = |ui: &mut Ui| {
            ui.label(ico(icon::WARNING).size(17.0).color(p().warn));
            ui.add(egui::Label::new(RichText::new(&title).color(p().text)).truncate());
            if found.len() == 1 {
                ui.add(egui::Label::new(RichText::new(secret_label(first)).font(mono(12.0)).color(p().faint)).truncate());
            }
        };
        let [remove, keep] = ui.scope(|ui| {
            ui.spacing_mut().item_spacing = egui::vec2(8.0, 8.0);
            if ui.available_width() < 460.0 {
                ui.horizontal(words);
                return ui.horizontal_wrapped(|ui| [ui.add(primary_button("Remove")), ui.add(secondary_button("Keep"))]).inner;
            }
            let size = egui::vec2(ui.available_width(), 28.0);
            ui.allocate_ui_with_layout(size, Layout::right_to_left(Align::Center), |ui| {
                let keep = ui.add(secondary_button("Keep"));
                let remove = ui.add(primary_button("Remove"));
                ui.with_layout(Layout::left_to_right(Align::Center), words);
                [remove, keep]
            })
            .inner
        })
        .inner;
        ui.add_space(4.0);
        super::checks::hairline(ui);
        ui.add_space(4.0);
        self.buttons = Some([remove.id, keep.id]);
        if self.focus.as_deref() == Some(owner) {
            self.focus = None;
            remove.request_focus();
        }
        let (removed, held) = (remove.on_hover_text("Take the key out of your message").clicked(), keep.on_hover_text("Leave it in and send it").clicked());
        if removed {
            let used = used_chips(draft, pastes);
            let kept = self.kept.get(owner);
            let (text, chips) = strip_secrets(draft, &used, "[key removed]", |secret| kept.is_some_and(|kept| kept.contains(&hash_of(secret))));
            remember_undo(ui.ctx(), edit_id, draft, &text, text.chars().count());
            *draft = text;
            pastes.extend(chips);
        } else if held {
            self.kept.entry(owner.to_owned()).or_default().extend(found.iter().map(hash_of));
            self.scans.remove(owner);
        }
        let on_button = ui.memory(|m| m.focused()).or(escaped).is_some_and(|id| self.buttons.is_some_and(|buttons| buttons.contains(&id)));
        let typing = on_button && ui.input(|i| i.events.iter().any(|e| matches!(e, egui::Event::Text(text) if text != " ") || matches!(e, egui::Event::Paste(_))));
        if removed || held || typing || on_button && escaped.is_some() {
            if removed || held {
                ui.input_mut(|i| {
                    i.events.retain(|e| {
                        !matches!(e, egui::Event::Key { key: Key::Enter | Key::Space, .. }) && !matches!(e, egui::Event::Text(text) if text == " ")
                    });
                });
            }
            ui.memory_mut(|m| m.request_focus(edit_id));
            ui.ctx().request_repaint();
        }
        !removed && !held
    }

    pub(super) fn opened(&mut self, ui: &mut Ui, owner: &str, text: &str, pastes: &Pastes) {
        let Some((mark, at)) = self.restored.get(owner) else { return };
        if *mark != mark_of(text, pastes) {
            self.restored.remove(owner);
            return;
        }
        ui.label(RichText::new(draft_from(*at, crate::core::unix_now())).size(12.0).color(p().faint));
        ui.add_space(4.0);
    }
}

impl App {
    pub(super) fn draft_held(&mut self) -> bool {
        let Some(owner) = self.draft_owner.as_deref() else { return false };
        self.desk.holds(owner, &self.draft, &self.pastes)
    }

    pub(super) fn restore_drafts(&mut self) {
        for MessageDraft { key, text, pastes, images, at } in self.core.store.load_message_drafts() {
            for image in images.into_iter().filter(|path| path.is_file()) {
                composer::add_image(&key, image);
            }
            let mark = mark_of(&text, &pastes);
            self.desk.restored.insert(key.clone(), (mark, at));
            self.desk.times.insert(key.clone(), (mark, at));
            if self.draft_owner.as_ref() == Some(&key) {
                (self.draft, self.pastes) = (text, pastes);
            } else if let Some(thread) = key.strip_prefix(SIDE) {
                self.side_drafts.insert(thread.to_owned(), (text, pastes));
            } else {
                self.drafts.insert(Some(key), (text, pastes));
            }
        }
        (self.desk.seen, self.desk.owners) = (self.drafts_mark(), (self.draft_owner.clone(), self.side_draft_owner.clone()));
    }

    fn drafts_mark(&self) -> u64 {
        hash_of((
            (&self.draft_owner, mark_of(&self.draft, &self.pastes), self.drafts.len()),
            (&self.side_draft_owner, mark_of(&self.side_draft, &self.side_pastes), self.side_drafts.len()),
            (composer::images().iter().fold(0u64, |sum, pictures| sum ^ hash_of(pictures)), self.links.len()),
            self.other_drafts().map(|draft| draft.map(|(text, pastes)| mark_of(text, pastes))),
        ))
    }

    pub(super) fn tick_drafts(&mut self, ctx: &egui::Context) {
        let seen = self.drafts_mark();
        let now = Instant::now();
        if seen != self.desk.seen {
            self.desk.seen = seen;
            let owners = (self.draft_owner.clone(), self.side_draft_owner.clone());
            if owners != self.desk.owners {
                self.desk.owners = owners;
                self.desk.due = Some(now);
            }
            self.desk.due.get_or_insert(now + SAVE_EVERY);
        }
        match self.desk.due {
            Some(due) if due <= now => {
                self.desk.due = None;
                self.save_drafts();
            }
            Some(due) => ctx.request_repaint_after(due - now),
            None => {}
        }
        if !self.desk.told && self.core.store.message_drafts_failed() {
            self.desk.told = true;
            self.toast_as(Tone::Bad, "Couldn't save your draft");
        }
    }

    pub(super) fn save_drafts(&mut self) {
        let none = Pastes::new();
        let images: HashMap<String, Vec<PathBuf>> = composer::images().iter().filter(|(_, paths)| !paths.is_empty()).map(|(owner, paths)| (owner.clone(), paths.clone())).collect();
        let mut texts: HashMap<String, (&str, &Pastes)> = HashMap::new();
        for (owner, (text, pastes)) in &self.drafts {
            texts.extend(owner.clone().map(|owner| (owner, (text.as_str(), pastes))));
        }
        for (owner, (text, pastes)) in &self.side_drafts {
            texts.insert(format!("{SIDE}{owner}"), (text.as_str(), pastes));
        }
        texts.extend(self.draft_owner.clone().map(|owner| (owner, (self.draft.as_str(), &self.pastes))));
        texts.extend(self.side_draft_owner.as_ref().map(|owner| (format!("{SIDE}{owner}"), (self.side_draft.as_str(), &self.side_pastes))));
        for owner in images.keys().chain(self.links.keys()) {
            texts.entry(owner.clone()).or_insert(("", &none));
        }
        {
            let st = self.core.lock();
            texts.retain(|owner, _| {
                let id = owner.strip_prefix(SIDE).unwrap_or(owner);
                owner.is_empty() || st.thread(id).is_some() || st.project(id).is_some()
            });
        }
        let now = crate::core::unix_now();
        let mut long = false;
        let mut out = Vec::new();
        let mut times = HashMap::new();
        for (key, (text, pastes)) in texts {
            let images = images.get(&key).cloned().unwrap_or_default();
            let mark = mark_of(text, pastes);
            let text = self.links.get(&key).map_or_else(|| text.to_owned(), |link| link.put_back(text));
            let pastes = used_chips(&text, pastes);
            if text.trim().is_empty() && images.is_empty() {
                continue;
            }
            if text.len() + pastes.values().map(String::len).sum::<usize>() > MAX_DRAFT_BYTES {
                long = true;
                continue;
            }
            let at = self.desk.times.get(&key).filter(|(seen, _)| *seen == mark).map_or(now, |(_, at)| *at);
            times.insert(key.clone(), (mark, at));
            out.push(MessageDraft { key, text, pastes, images, at });
        }
        self.desk.times = times;
        out.sort_by_key(|draft| std::cmp::Reverse(draft.at));
        out.truncate(MAX_DRAFTS);
        self.core.store.save_message_drafts(out);
        if long && !std::mem::replace(&mut self.desk.long, long) {
            self.toast_as(Tone::Warn, "This draft is too long to keep after quitting");
        }
        self.desk.long = long;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::tests::TestDir;
    use crate::store::Store;

    fn open(dir: &TestDir) -> App {
        let store = Store::open(dir.0.clone());
        let lock = store.lock().unwrap();
        App::new(Core::new(store, || {}), lock, Default::default())
    }

    #[test]
    fn drafts_come_back_after_a_restart_with_chips_and_pictures() {
        let dir = TestDir::new();
        let mut app = open(&dir);
        let project = app.core.open_project(&dir.0.to_string_lossy());
        let [first, second] = [(); 2].map(|_| app.core.new_thread(&project, Provider::Claude, "default", None));
        let picture = Store::save_attachment(&dir.0, b"picture").unwrap();
        app.open_thread(project.clone(), first.clone());
        app.sync_draft();
        app.draft = "look at [Pasted 50 lines]".into();
        app.pastes = HashMap::from([("[Pasted 50 lines]".into(), "long text".into()), ("[Pasted 9 lines]".into(), "gone".into())]);
        app.side_draft = "aside".into();
        composer::add_image(&first, picture.clone());
        app.open_thread(project.clone(), second.clone());
        app.sync_draft();
        app.draft = "  ".into();
        let ctx = egui::Context::default();
        app.tick_drafts(&ctx);
        app.core.store.flush();
        composer::take_images(Some(&first));
        drop(app);

        let mut app = open(&dir);
        app.open_thread(project.clone(), second);
        app.sync_draft();
        assert_eq!(app.draft, "");
        app.open_thread(project, first.clone());
        app.sync_draft();
        assert_eq!(app.draft, "look at [Pasted 50 lines]");
        assert_eq!(app.pastes, HashMap::from([("[Pasted 50 lines]".to_string(), "long text".to_string())]));
        assert_eq!(app.side_draft, "aside");
        assert_eq!(composer::take_images(Some(&first)), [picture]);
        app.clear_draft();
        app.side_draft.clear();
        app.save_drafts();
        app.core.store.flush();
        assert!(app.core.store.load_message_drafts().is_empty());
    }

    #[test]
    fn typing_is_saved_within_a_second_and_a_deleted_thread_is_not() {
        let dir = TestDir::new();
        let mut app = open(&dir);
        let project = app.core.open_project(&dir.0.to_string_lossy());
        let id = app.core.new_thread(&project, Provider::Claude, "default", None);
        app.open_thread(project, id.clone());
        app.sync_draft();
        let ctx = egui::Context::default();
        app.tick_drafts(&ctx);
        app.draft = "half a mess".into();
        app.drafts.insert(Some("no-such-thread".into()), ("old".into(), HashMap::new()));
        app.tick_drafts(&ctx);
        let due = app.desk.due.expect("a save is waiting");
        assert!(due <= Instant::now() + SAVE_EVERY);
        app.draft.push_str("age");
        app.tick_drafts(&ctx);
        assert_eq!(app.desk.due, Some(due));
        app.desk.due = Some(Instant::now());
        app.tick_drafts(&ctx);
        app.core.store.flush();
        let saved = app.core.store.load_message_drafts();
        assert_eq!(saved.iter().map(|d| (d.key.as_str(), d.text.as_str())).collect::<Vec<_>>(), [(id.as_str(), "half a message")]);
    }

    #[test]
    fn the_note_says_when_the_draft_is_from() {
        let now = crate::core::unix_now();
        let today = crate::core::day_start(now);
        assert_eq!(draft_from(today, now), format!("Draft from {}", crate::core::clock(today)));
        assert_eq!(draft_from(today - 60, now), "Draft from yesterday");
        let old = today - 5 * 86_400;
        assert!(draft_from(old, now).starts_with(&format!("Draft from {} ", schedules::DAY_NAMES[crate::core::weekday(old)])));
    }
}
