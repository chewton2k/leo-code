use super::*;
use std::cell::RefCell;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::ops::Range;

type Pastes = HashMap<String, String>;

const PAUSE: Duration = Duration::from_millis(500);
const LONG: usize = 20_000;
const BEFORE: &str = "\"'“‘([*¿¡—–…";
const AFTER: &str = "\"'”’)]*,.;:!?—–…";
const WITHIN: &str = "'’-,;!?—–…\"";

#[derive(Default)]
struct Heard {
    wrong: HashSet<String>,
    accepted: HashSet<String>,
    version: u64,
}

impl Heard {
    fn hear(&mut self, asked: &[(Range<usize>, String)], flagged: &[Range<usize>]) {
        for (at, word) in asked {
            if flagged.iter().any(|f| f.start <= at.start && at.end <= f.end) {
                self.wrong.insert(word.clone());
            } else {
                self.wrong.remove(word);
            }
        }
        self.version += 1;
    }
}

struct Fix {
    edit_id: egui::Id,
    at: Range<usize>,
    word: String,
    rect: egui::Rect,
    guesses: Vec<String>,
}

#[derive(Default)]
pub(super) struct Speller {
    pub(super) on: bool,
    heard: Arc<Mutex<Heard>>,
    asked: HashSet<u64>,
    settling: HashMap<egui::Id, (u64, Option<Instant>)>,
    marks: RefCell<(u64, Vec<Range<usize>>)>,
    fix: Option<Fix>,
}

fn hash_of(value: impl Hash) -> u64 {
    let mut hasher = DefaultHasher::new();
    value.hash(&mut hasher);
    hasher.finish()
}

fn place(part: &str, text: &str) -> usize {
    part.as_ptr() as usize - text.as_ptr() as usize
}

fn words(text: &str, pastes: &Pastes) -> Vec<Range<usize>> {
    let mut found = Vec::new();
    let mut fenced = false;
    for line in text.lines() {
        let start = line.trim_start();
        if let Some(rest) = start.strip_prefix("```") {
            fenced ^= !rest.contains("```");
            continue;
        }
        if fenced || start.starts_with("$ ") {
            continue;
        }
        for token in line.split('`').step_by(2).flat_map(str::split_whitespace) {
            let core = token.trim_start_matches(|c: char| BEFORE.contains(c)).trim_end_matches(|c: char| AFTER.contains(c));
            if core.starts_with('-') || !core.chars().all(|c| c.is_alphabetic() || WITHIN.contains(c)) {
                continue;
            }
            let pieces = || {
                core.split(|c: char| !c.is_alphabetic() && !matches!(c, '\'' | '’'))
                    .map(|piece| piece.trim_matches(['\'', '’']))
                    .filter(|piece| piece.chars().nth(1).is_some())
            };
            if pieces().any(|piece| piece.chars().skip(1).any(char::is_uppercase)) {
                continue;
            }
            found.extend(pieces().map(|piece| place(piece, text)..place(piece, text) + piece.len()));
        }
    }
    let chips = composer::chip_ranges(text, pastes);
    found.retain(|word| !chips.iter().any(|&(start, end, ..)| word.start < end && start < word.end));
    found
}

fn from_utf16(text: &str, flagged: &[(usize, usize)]) -> Vec<Range<usize>> {
    let mut bytes = Vec::with_capacity(text.len() + 1);
    for (at, c) in text.char_indices() {
        bytes.extend(std::iter::repeat_n(at, c.len_utf16()));
    }
    bytes.push(text.len());
    flagged.iter().filter_map(|&(start, len)| Some(*bytes.get(start)?..*bytes.get(start.checked_add(len)?)?)).collect()
}

fn underline(job: &mut egui::text::LayoutJob, marks: &[Range<usize>]) {
    if marks.is_empty() {
        return;
    }
    for section in std::mem::take(&mut job.sections) {
        let (start, end): (usize, usize) = (section.byte_range.start.into(), section.byte_range.end.into());
        let mut at = start;
        let mut push = |range: Range<usize>, marked: bool| {
            let mut part = section.clone();
            part.byte_range = range.start.into()..range.end.into();
            if marked {
                part.format.underline = Stroke::new(1.5, p().bad);
            }
            job.sections.push(part);
        };
        for mark in marks {
            let (from, to) = (mark.start.max(at), mark.end.min(end));
            if from < to {
                if at < from {
                    push(at..from, false);
                }
                push(from..to, true);
                at = to;
            }
        }
        if at < end || start == end {
            push(at..end, false);
        }
    }
}

impl Speller {
    fn heard(&self) -> std::sync::MutexGuard<'_, Heard> {
        self.heard.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn marks(&self, text: &str, pastes: &Pastes) -> Vec<Range<usize>> {
        let heard = self.heard();
        if !self.on || heard.wrong.is_empty() {
            return vec![];
        }
        let key = hash_of((text, pastes.len(), heard.version));
        let mut kept = self.marks.borrow_mut();
        if kept.0 != key {
            let wrong = |at: &Range<usize>| heard.wrong.contains(&text[at.clone()]) && !heard.accepted.contains(&text[at.clone()]);
            *kept = (key, words(text, pastes).into_iter().filter(wrong).collect());
        }
        kept.1.clone()
    }

    fn shown(&self, text: &str, pastes: &Pastes, after_cursor: Option<usize>) -> Vec<Range<usize>> {
        let typing = after_cursor.and_then(|bytes| text.len().checked_sub(bytes));
        let mut marks = self.marks(text, pastes);
        marks.retain(|mark| Some(mark.end) != typing);
        marks
    }

    pub(super) fn underline(&self, job: &mut egui::text::LayoutJob, pastes: &Pastes, after_cursor: Option<usize>) {
        let marks = self.shown(&job.text, pastes, after_cursor);
        underline(job, &marks);
    }

    pub(super) fn check(&mut self, ctx: &egui::Context, edit_id: egui::Id, text: &str, pastes: &Pastes, composing: bool) {
        if !self.on || text.is_empty() {
            return;
        }
        let seen = hash_of(text);
        let settling = self.settling.entry(edit_id).or_default();
        if settling.0 != seen {
            *settling = (seen, Some(Instant::now()));
        }
        let Some(changed) = settling.1.filter(|_| !composing) else { return };
        if let Some(left) = PAUSE.checked_sub(changed.elapsed()).filter(|left| !left.is_zero()) {
            ctx.request_repaint_after(left);
            return;
        }
        settling.1 = None;
        let cursor = composer::byte_at_char(text, composer::cursor_in(ctx, edit_id, text));
        let (request, asked) = self.request(text, pastes, cursor);
        if asked.is_empty() {
            return;
        }
        let (heard, ctx, sent) = (self.heard.clone(), ctx.clone(), request.clone());
        crate::mac::check_spelling(&request, move |flagged| {
            heard.lock().unwrap_or_else(|e| e.into_inner()).hear(&asked, &from_utf16(&sent, flagged));
            ctx.request_repaint();
        });
    }

    fn request(&mut self, text: &str, pastes: &Pastes, cursor: usize) -> (String, Vec<(Range<usize>, String)>) {
        let words = words(text, pastes);
        let (mut request, mut asked) = (String::new(), Vec::new());
        for line in text.lines() {
            let start = place(line, text);
            let end = start + line.len();
            let here = &words[words.partition_point(|word| word.start < start)..words.partition_point(|word| word.start < end)];
            let near = text.len() <= LONG || (start..=end).contains(&cursor);
            if here.is_empty() || !near || !self.asked.insert(hash_of((line, here.len()))) {
                continue;
            }
            let moved = request.len();
            asked.extend(here.iter().map(|word| (word.start - start + moved..word.end - start + moved, text[word.clone()].to_owned())));
            request.push_str(line);
            request.push('\n');
        }
        (request, asked)
    }

    pub(super) fn menu(&mut self, ui: &Ui, edit_id: egui::Id, output: &egui::widgets::text_edit::TextEditOutput, text: &mut String, pastes: &Pastes) -> bool {
        let id = edit_id.with("spelling");
        let response = &output.response.response;
        if response.secondary_clicked()
            && let Some(pointer) = ui.input(|i| i.pointer.interact_pos()).filter(|at| output.text_clip_rect.contains(*at))
        {
            let cursor = ui.memory(|m| m.has_focus(edit_id)).then(|| after_cursor(ui.ctx(), edit_id, text));
            let rect_of = |mark: &Range<usize>| {
                let edge = |byte: usize| output.galley.pos_from_cursor(egui::text::CCursor::new(text[..byte].chars().count()));
                edge(mark.start).union(edge(mark.end)).translate(output.galley_pos.to_vec2())
            };
            let hit = self.shown(text, pastes, cursor).into_iter().map(|mark| (rect_of(&mark), mark)).find(|(rect, _)| rect.contains(pointer));
            if let Some((rect, at)) = hit {
                let word = text[at.clone()].to_owned();
                let mut guesses = crate::mac::spelling_guesses(&word);
                guesses.truncate(5);
                self.fix = Some(Fix { edit_id, at, word, rect, guesses });
                egui::Popup::open_id(ui.ctx(), id);
            }
        }
        let Some(fix) = self.fix.take_if(|fix| fix.edit_id == edit_id) else { return false };
        if !egui::Popup::is_id_open(ui.ctx(), id) || text.get(fix.at.clone()) != Some(fix.word.as_str()) {
            egui::Popup::close_id(ui.ctx(), id);
            return false;
        }
        let (mut picked, mut learn, mut ignore) = (None, false, false);
        egui::Popup::new(id, ui.ctx().clone(), fix.rect, ui.layer_id())
            .kind(egui::PopupKind::Menu)
            .open_memory(None)
            .align(egui::RectAlign::TOP_START)
            .gap(6.0)
            .show(|ui| {
                menu_list(ui);
                for guess in &fix.guesses {
                    if ui.add(egui::Button::new(guess.as_str()).truncate()).clicked() {
                        picked = Some(guess.clone());
                    }
                }
                if fix.guesses.is_empty() {
                    ui.add_enabled(false, egui::Button::new(RichText::new("No suggestions").color(p().faint)));
                }
                ui.separator();
                learn = ui.button("Learn spelling").clicked();
                ignore = ui.button("Ignore").clicked();
            });
        let open = egui::Popup::is_id_open(ui.ctx(), id);
        let done = learn || ignore || picked.is_some() || !open && ui.input(|i| i.key_pressed(Key::Escape));
        if learn {
            crate::mac::learn_spelling(&fix.word);
        }
        if learn || ignore {
            let mut heard = self.heard();
            heard.accepted.insert(fix.word.clone());
            heard.version += 1;
        } else if let Some(word) = picked {
            let mut after = text.clone();
            after.replace_range(fix.at.clone(), &word);
            let at = text[..fix.at.start].chars().count() + word.chars().count();
            super::drafts::remember_undo(ui.ctx(), edit_id, text, &after, at);
            *text = after;
        } else if open {
            self.fix = Some(fix);
        }
        done
    }
}

pub(super) fn after_cursor(ctx: &egui::Context, edit_id: egui::Id, text: &str) -> usize {
    text.len() - composer::byte_at_char(text, composer::cursor_in(ctx, edit_id, text))
}

#[cfg(test)]
pub(super) fn teach(speller: &Speller, words: &[&str]) {
    let mut heard = speller.heard();
    heard.wrong.extend(words.iter().map(|word| word.to_string()));
    heard.version += 1;
}

#[cfg(test)]
pub(super) fn offer(speller: &mut Speller, guess: &str) {
    speller.fix.as_mut().unwrap().guesses = vec![guess.into()];
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(text: &str) -> Vec<&str> {
        words(text, &HashMap::new()).into_iter().map(|at| &text[at]).collect()
    }

    #[test]
    fn code_paths_commands_and_names_are_never_checked() {
        assert_eq!(read("Fix teh button, (please) don't “wait”…"), ["Fix", "teh", "button", "please", "don't", "wait"]);
        assert_eq!(read("**bold** and well-known"), ["bold", "and", "well", "known"]);
        for skipped in [
            "src/ui/mod.rs", "main.rs", "@src/main.rs", "/review", "~/lib", "C:\\temp", "snake_case", "camelCase", "JSON", "x86", "std::fs", "foo()", "foo(bar)",
            "--flag", "-v", "$HOME", "#tag", "a=b", "https://example.com", "me@example.com", ".gitignore", "`teh`", "`teh cod",
        ] {
            assert_eq!(read(skipped), [] as [&str; 0], "{skipped}");
        }
        assert_eq!(read("one\n```\nlet teh = 1\n```\ntwo\n$ cargo chekc\nthree"), ["one", "two", "three"]);
        assert_eq!(read("```teh``` \nnext"), ["next"]);
    }

    #[test]
    fn chips_are_never_checked() {
        let chip = "[Pasted lines of]".to_owned();
        let text = format!("see {chip} now");
        let pastes = HashMap::from([(chip, "teh".to_owned())]);
        assert_eq!(words(&text, &pastes).into_iter().map(|at| &text[at]).collect::<Vec<_>>(), ["see", "now"]);
    }

    #[test]
    fn mac_positions_land_on_the_right_word_after_an_emoji() {
        let text = "👩‍💻 é teh end";
        let start = text.encode_utf16().collect::<Vec<_>>().windows(3).position(|w| w == "teh".encode_utf16().collect::<Vec<_>>()).unwrap();
        let found = from_utf16(text, &[(start, 3), (900, 2), (usize::MAX, 2)]);
        assert_eq!(found.len(), 1);
        assert_eq!(&text[found[0].clone()], "teh");
    }

    #[test]
    fn a_later_check_takes_back_an_earlier_mark() {
        let mut heard = Heard::default();
        let asked = [(0..6, "maison".to_owned()), (7..10, "teh".to_owned())];
        heard.hear(&asked, &[0..6, 7..10]);
        heard.hear(&asked, std::slice::from_ref(&(7..10)));
        assert_eq!(heard.wrong, HashSet::from(["teh".to_owned()]));
    }

    #[test]
    fn only_changed_paragraphs_are_asked_about_and_only_the_near_one_when_long() {
        let none = HashMap::new();
        let mut speller = Speller::default();
        let (request, asked) = speller.request("👋 teh one\nsecond line", &none, 0);
        assert!(asked.iter().all(|(at, word)| request[at.clone()] == *word));
        assert_eq!(asked.len(), 4);
        assert_eq!(speller.request("👋 teh one\nsecond lines", &none, 0).0, "second lines\n");
        let long = format!("first words\n{}\nlast words", "word ".repeat(LONG / 4));
        assert_eq!(speller.request(&long, &none, 3).0, "first words\n");
    }

    #[test]
    fn underlines_split_sections_without_changing_the_text() {
        let text = "a teh b";
        let mut job = egui::text::LayoutJob::simple(text.into(), writing(14.0), Color32::WHITE, 100.0);
        underline(&mut job, std::slice::from_ref(&(2..5)));
        let parts: Vec<(&str, bool)> = job
            .sections
            .iter()
            .map(|s| (&text[s.byte_range.start.into()..s.byte_range.end.into()], s.format.underline.width > 0.0))
            .collect();
        assert_eq!(parts, [("a ", false), ("teh", true), (" b", false)]);
    }
}
