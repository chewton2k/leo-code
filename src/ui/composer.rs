use super::*;
use crate::skills;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering::Relaxed;

const MENU_ROWS: usize = 8;
const NEW_THREAD_TOOLS: f32 = 168.0;
const EFFORT_SETTLES: Duration = Duration::from_millis(600);
const EFFORT_NOTE: Duration = Duration::from_secs(2);
const IMAGE_EXT: [&str; 5] = ["png", "jpg", "jpeg", "gif", "webp"];

/// The native paste callback can finish writing after the active draft changes.
static IMAGES: std::sync::LazyLock<Mutex<HashMap<String, Vec<PathBuf>>>> = std::sync::LazyLock::new(Default::default);
/// Pasted images still being written to disk; a send waits for them so they ride this message, not the next.
pub(super) static PASTING: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
static FILES: skills::Slots<String> = skills::Slots::new();

pub(super) fn images() -> std::sync::MutexGuard<'static, HashMap<String, Vec<PathBuf>>> {
    IMAGES.lock().unwrap_or_else(|e| e.into_inner())
}

/// "[Pasted 1,234 lines]", numbered when that text is already a chip in the draft.
pub(super) fn paste_chip(text: &str, taken: &HashMap<String, String>) -> String {
    let (count, unit) = match text.lines().count() {
        1 => (text.chars().count(), "characters"),
        lines => (lines, "lines"),
    };
    let digits = count.to_string();
    let mut grouped = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i) % 3 == 0 {
            grouped.push(',');
        }
        grouped.push(c);
    }
    (1..)
        .map(|k| if k == 1 { format!("[Pasted {grouped} {unit}]") } else { format!("[Pasted {grouped} {unit} #{k}]") })
        .find(|chip| !taken.contains_key(chip))
        .unwrap_or_default()
}

pub(super) fn fold_pastes(ui: &Ui, pastes: &mut HashMap<String, String>) {
    ui.input_mut(|i| {
        for event in &mut i.events {
            if let egui::Event::Paste(text) = event
                && (text.chars().count() > 2000 || text.lines().count() > 40)
            {
                let chip = paste_chip(text, pastes);
                pastes.insert(chip.clone(), std::mem::replace(text, chip));
            }
        }
    });
}

pub(super) fn cite_chip(text: &str, taken: &HashMap<String, String>) -> String {
    let first = unmarked(text.lines().map(str::trim).find(|line| !line.is_empty()).unwrap_or_default());
    let multi = text.lines().filter(|line| !line.trim().is_empty()).count() > 1;
    let mut chars = first.chars();
    let mut head: String = chars.by_ref().take(40).collect();
    let next = chars.next();
    let clipped = next.is_some();
    if next.is_some_and(|c| !c.is_whitespace()) && let Some(space) = head.rfind(' ') {
        head.truncate(space);
    }
    let preview = if clipped || multi { format!("{head}…") } else { head };
    (1..)
        .map(|k| {
            if k == 1 {
                format!("{} {preview}", icon::QUOTES)
            } else {
                format!("{} {preview} #{k}", icon::QUOTES)
            }
        })
        .find(|chip| !taken.contains_key(chip))
        .unwrap_or_default()
}

pub(super) fn unmarked(line: &str) -> String {
    let chars: Vec<char> = line.chars().collect();
    let mut code = false;
    let kept = chars.iter().enumerate().filter(|&(i, &c)| {
        if c == '`' {
            code = !code;
            return false;
        }
        if code || !matches!(c, '*' | '_') {
            return true;
        }
        let before = i.checked_sub(1).map_or(' ', |j| chars[j]);
        let after = chars.get(i + 1).copied().unwrap_or(' ');
        before.is_alphanumeric() && after.is_alphanumeric() || before.is_whitespace() && after.is_whitespace()
    });
    kept.map(|(_, c)| *c).collect()
}

pub(super) fn insert_cite(draft: &mut String, pastes: &mut HashMap<String, String>, text: &str) -> Option<String> {
    let full = super::thread::quoted_all(text);
    (!full.is_empty()).then(|| insert_chip(draft, pastes, text, full))
}

/// A chip named after `text` that sends `full` in its place.
pub(super) fn insert_chip(draft: &mut String, pastes: &mut HashMap<String, String>, text: &str, full: String) -> String {
    let chip = cite_chip(text, pastes);
    pastes.insert(chip.clone(), full);
    let before = draft.trim_end();
    let gap = if before.is_empty() { "" } else { "\n\n" };
    *draft = format!("{before}{gap}{chip}\n\n");
    chip
}

pub(super) fn place_chip(draft: &mut String, pastes: &mut HashMap<String, String>, at: usize, label: &str, full: String) -> usize {
    let chip = (1..)
        .map(|k| if k == 1 { format!("{} {label}", icon::QUOTES) } else { format!("{} {label} #{k}", icon::QUOTES) })
        .find(|chip| !pastes.contains_key(chip))
        .unwrap_or_default();
    let at = chip_ranges(draft, pastes).into_iter().find(|&(_, _, start, end, _)| start < at && at < end).map_or(at, |chip| chip.3);
    let split = byte_at_char(draft, at);
    let (before, after) = draft.split_at(split);
    let lead = if before.is_empty() || before.ends_with("\n\n") { "" } else if before.ends_with('\n') { "\n" } else { "\n\n" };
    let tail = if after.starts_with('\n') { "" } else { "\n\n" };
    let placed = format!("{lead}{chip}{tail}");
    let cursor = before.chars().count() + placed.chars().count();
    draft.insert_str(split, &placed);
    pastes.insert(chip, full);
    cursor
}

pub(super) fn cited(draft: &str, pastes: &HashMap<String, String>, chip: &str) -> Option<usize> {
    draft.match_indices(chip).map(|(at, _)| at).find(|&at| chip_at(draft, at, pastes).is_some_and(|(len, _)| len == chip.len()))
}

pub(super) fn remove_cite(draft: &mut String, pastes: &mut HashMap<String, String>, chip: &str) {
    if let Some(at) = cited(draft, pastes, chip) {
        let rest = draft[at + chip.len()..].trim_start_matches('\n').to_owned();
        draft.truncate(at);
        draft.push_str(&rest);
        if draft.trim().is_empty() {
            draft.clear();
        }
    }
    pastes.remove(chip);
}

pub(super) fn chip_ranges(text: &str, pastes: &HashMap<String, String>) -> Vec<(usize, usize, usize, usize, String)> {
    let mut out = Vec::new();
    let mut byte = 0;
    let mut ch = 0;
    while byte < text.len() {
        if let Some((len, _)) = chip_at(text, byte, pastes) {
            let chip = &text[byte..byte + len];
            let end_ch = ch + chip.chars().count();
            out.push((byte, byte + len, ch, end_ch, chip.to_owned()));
            byte += len;
            ch = end_ch;
        } else {
            let c = text[byte..].chars().next().unwrap();
            byte += c.len_utf8();
            ch += 1;
        }
    }
    out
}

pub(super) fn byte_at_char(text: &str, target: usize) -> usize {
    text.char_indices().nth(target).map_or(text.len(), |(b, _)| b)
}

fn extend_newlines(draft: &str, end: usize) -> usize {
    end + draft[end..].bytes().take(2).take_while(|&b| b == b'\n').count()
}

fn chip_delete_edit(
    draft: &str,
    pastes: &HashMap<String, String>,
    sel_lo: usize,
    sel_hi: usize,
    key: Key,
) -> Option<(usize, usize, Vec<String>)> {
    let chips = chip_ranges(draft, pastes);
    if chips.is_empty() {
        return None;
    }
    if sel_lo != sel_hi {
        let hit: Vec<_> = chips.iter().filter(|&&(_, _, cs, ce, _)| sel_lo < ce && sel_hi > cs).collect();
        if hit.is_empty() {
            return None;
        }
        let lo = byte_at_char(draft, sel_lo).min(hit.first().unwrap().0);
        let mut hi = byte_at_char(draft, sel_hi).max(hit.last().unwrap().1);
        let keys = hit.into_iter().map(|c| c.4.clone()).collect();
        if hi == draft.len() || draft[hi..].starts_with('\n') {
            hi = extend_newlines(draft, hi);
        }
        return Some((lo, hi, keys));
    }
    let c = sel_lo;
    let target = match key {
        Key::Backspace => {
            let c_byte = byte_at_char(draft, c);
            chips.iter().rev().find(|&&(_, be, cs, ce, _)| {
                (cs < c && c <= ce)
                    || (c > ce && c_byte > be && draft[be..c_byte].len() <= 2 && draft[be..c_byte].bytes().all(|b| b == b'\n'))
            })
        }
        Key::Delete => chips.iter().find(|&&(_, _, cs, ce, _)| cs <= c && c < ce),
        _ => None,
    }?;
    let hi = match key {
        Key::Backspace if c > target.3 => byte_at_char(draft, c),
        _ => extend_newlines(draft, target.1),
    };
    Some((target.0, hi, vec![target.4.clone()]))
}

pub(super) fn handle_chip_keys(
    ui: &Ui,
    edit_id: egui::Id,
    draft: &mut String,
    pastes: &mut HashMap<String, String>,
    composing: bool,
) -> bool {
    if composing || pastes.is_empty() || !ui.memory(|m| m.has_focus(edit_id)) {
        return false;
    }
    let Some(mut state) = egui::TextEdit::load_state(ui.ctx(), edit_id) else {
        return false;
    };
    let Some(range) = state.cursor.char_range() else {
        return false;
    };
    let mut changed = false;
    let (mut sel_lo, mut sel_hi): (usize, usize) = {
        let (a, b): (usize, usize) = (range.primary.index.into(), range.secondary.index.into());
        (a.min(b), a.max(b))
    };
    ui.input_mut(|input| {
        let mut out = Vec::with_capacity(input.events.len());
        let mut stop = false;
        for event in input.events.drain(..) {
            if stop {
                out.push(event);
                continue;
            }
            let key = match &event {
                egui::Event::Key { key: k @ (Key::Backspace | Key::Delete), pressed: true, modifiers, .. } if modifiers.is_none() => Some(*k),
                _ => None,
            };
            let Some(key) = key else {
                out.push(event);
                continue;
            };
            let Some((del_lo, del_hi, removed_keys)) = chip_delete_edit(draft, pastes, sel_lo, sel_hi, key) else {
                out.push(event);
                stop = true;
                continue;
            };
            let new_cursor = draft[..del_lo].chars().count();
            draft.replace_range(del_lo..del_hi, "");
            for key in removed_keys {
                if cited(draft, pastes, &key).is_none() {
                    pastes.remove(&key);
                }
            }
            sel_lo = new_cursor;
            sel_hi = new_cursor;
            changed = true;
        }
        input.events = out;
    });
    if changed {
        state.cursor.set_char_range(Some(egui::text::CCursorRange::one(egui::text::CCursor::new(sel_lo))));
        state.store(ui.ctx(), edit_id);
    }
    changed
}

pub(super) fn picture_name(path: &Path) -> String {
    let ext = path.extension().unwrap_or_default().to_string_lossy().to_lowercase();
    match path.file_stem().and_then(|stem| uuid::Uuid::parse_str(stem.to_str()?).ok()) {
        Some(_) => format!("image.{ext}"),
        None => path.file_name().unwrap_or(path.as_os_str()).to_string_lossy().into_owned(),
    }
}

fn picture_chip<'a>(draft: &str, pastes: &'a HashMap<String, String>, path: &Path) -> Option<&'a String> {
    pastes.iter().find(|(chip, full)| chip.starts_with(icon::IMAGE) && Path::new(full) == path && cited(draft, pastes, chip).is_some()).map(|(chip, _)| chip)
}

fn name_picture(draft: &mut String, pastes: &mut HashMap<String, String>, at: usize, path: &Path) -> usize {
    if picture_chip(draft, pastes, path).is_some() {
        return at;
    }
    let name = picture_name(path);
    let (stem, ext) = name.rsplit_once('.').unwrap_or((&name, ""));
    let chip = (1..)
        .map(|k| if k == 1 { format!("{} {name}", icon::IMAGE) } else { format!("{} {stem} {k}.{ext}", icon::IMAGE) })
        .find(|chip| cited(draft, pastes, chip).is_none())
        .unwrap_or_default();
    let at = chip_ranges(draft, pastes).into_iter().find(|&(_, _, start, end, _)| start < at && at < end).map_or(at, |chip| chip.3);
    let split = byte_at_char(draft, at);
    let lead = if draft[..split].chars().next_back().is_none_or(char::is_whitespace) { "" } else { " " };
    let tail = if draft[split..].starts_with(char::is_whitespace) { "" } else { " " };
    let placed = format!("{lead}{chip}{tail}");
    draft.insert_str(split, &placed);
    pastes.insert(chip, path.to_string_lossy().into_owned());
    at + placed.chars().count()
}

fn unname_picture(draft: &mut String, pastes: &mut HashMap<String, String>, path: &Path) {
    let Some(chip) = picture_chip(draft, pastes, path).cloned() else { return };
    if let Some(at) = cited(draft, pastes, &chip) {
        let end = at + chip.len();
        draft.replace_range(at..end + usize::from(draft[end..].starts_with(' ')), "");
    }
    pastes.remove(&chip);
}

pub(super) fn command_first(draft: &mut String, pastes: &HashMap<String, String>) {
    let mut end = 0;
    while let Some((len, _)) = draft[end..].starts_with(icon::IMAGE).then(|| chip_at(draft, end, pastes)).flatten() {
        end += len;
        end += draft[end..].len() - draft[end..].trim_start().len();
    }
    if end > 0 && draft[end..].starts_with('/') {
        *draft = format!("{} {}", draft[end..].trim_end(), draft[..end].trim());
    }
}

fn chip_at<'a>(text: &str, at: usize, pastes: &'a HashMap<String, String>) -> Option<(usize, &'a str)> {
    let rest = &text[at..];
    if rest.starts_with(icon::QUOTES) {
        let mut best: Option<(usize, &'a str)> = None;
        for (key, value) in pastes {
            let end = key.len();
            if key.starts_with(icon::QUOTES) && rest.starts_with(key.as_str()) && best.is_none_or(|(len, _)| end > len) {
                best = Some((end, value.as_str()));
            }
        }
        return best;
    }
    if rest.starts_with(icon::IMAGE) {
        let chip = pastes.keys().filter(|key| key.starts_with(icon::IMAGE) && rest.starts_with(key.as_str())).max_by_key(|key| key.len())?;
        return Some((chip.len(), chip[icon::IMAGE.len()..].trim_start()));
    }
    if rest.starts_with("[Pasted ") {
        let end = rest.find(']')? + 1;
        let value = pastes.get(&rest[..end])?;
        return Some((end, value.as_str()));
    }
    None
}

pub(super) fn expand_pastes(text: &str, pastes: &HashMap<String, String>) -> String {
    let mut result = String::with_capacity(text.len());
    let mut i = 0;
    while i < text.len() {
        if let Some((len, full)) = chip_at(text, i, pastes) {
            result.push_str(full);
            i += len;
        } else {
            let ch = text[i..].chars().next().unwrap();
            result.push(ch);
            i += ch.len_utf8();
        }
    }
    result
}

/// Text copied from GitHub goes back into a draft as chips, so the person never edits the raw copy.
pub(super) fn fold_data(text: &str, pastes: &mut HashMap<String, String>) -> String {
    if !crate::github::has_data(text) {
        return text.to_string();
    }
    let chip = |part: crate::github::Part, pastes: &mut HashMap<String, String>| match part {
        crate::github::Part::Text(t) => t.trim().to_string(),
        crate::github::Part::Data { title, raw, .. } => {
            let chip = format!("{} {title}", icon::QUOTES);
            pastes.insert(chip.clone(), raw.to_string());
            chip
        }
    };
    crate::github::parts(text).into_iter().map(|part| chip(part, pastes)).collect::<Vec<_>>().join("\n\n")
}

type Answer = (Vec<String>, String);

pub(super) fn pending_approval(t: &Thread) -> Option<&Item> {
    (t.status == Status::WaitingApproval)
        .then(|| t.items.iter().find(|i| i.text != QUESTION && matches!(i.kind, Kind::Approval { answer: None, .. })))
        .flatten()
}

pub(super) fn approval_key(ui: &Ui) -> Option<(Key, egui::Modifiers)> {
    ui.input(|i| i.events.iter().find_map(|event| match event {
        egui::Event::Key { key: Key::Enter, pressed: true, repeat: false, modifiers, .. }
            if modifiers.matches_exact(egui::Modifiers::COMMAND) => Some((Key::Enter, *modifiers)),
        e if first_escape(e) => Some((Key::Escape, egui::Modifiers::NONE)),
        _ => None,
    }))
}

pub(super) fn pending_question(t: &Thread) -> Option<(&Item, Vec<Question>)> {
    let open = t.items.iter().rev().filter(|i| matches!(i.kind, Kind::Approval { answer: None, .. }));
    open.filter_map(|i| i.questions().filter(|asked| !asked.is_empty()).map(|asked| (i, asked))).next()
}

pub(super) fn draft_id() -> egui::Id {
    egui::Id::new("composer-draft")
}

pub(super) fn cursor_to_end(ctx: &egui::Context, edit_id: egui::Id, text: &str) {
    cursor_to(ctx, edit_id, text.chars().count());
}

pub(super) fn cursor_to(ctx: &egui::Context, edit_id: egui::Id, at: usize) {
    if let Some(mut state) = egui::TextEdit::load_state(ctx, edit_id) {
        state.cursor.set_char_range(Some(egui::text::CCursorRange::one(egui::text::CCursor::new(at))));
        state.store(ctx, edit_id);
    }
}

/// Files pasted with Cmd+V, attached on the composer's next frame.
static PASTED: Mutex<Vec<(String, PathBuf)>> = Mutex::new(Vec::new());

pub(super) fn take_pasted(owner: &str) -> Vec<PathBuf> {
    let mut pasted = PASTED.lock().unwrap_or_else(|e| e.into_inner());
    let mine: Vec<PathBuf> = pasted.extract_if(.., |(to, _)| to == owner).map(|(_, path)| path).collect();
    drop(pasted);
    let waiting = images().get(owner).cloned().unwrap_or_default();
    mine.into_iter().filter(|path| !is_image(path) || waiting.contains(path)).collect()
}

pub(super) fn paste_file(owner: String, path: PathBuf) {
    if is_image(&path) {
        add_image(&owner, path.clone());
    }
    PASTED.lock().unwrap_or_else(|e| e.into_inner()).push((owner, path));
}

pub(super) fn add_image(owner: &str, path: PathBuf) {
    let mut drafts = images();
    let draft = drafts.entry(owner.to_owned()).or_default();
    if !draft.contains(&path) {
        draft.push(path);
    }
}

pub(super) fn take_images(owner: Option<&str>) -> Vec<PathBuf> {
    owner.and_then(|owner| images().remove(owner)).unwrap_or_default()
}

/// leo's own commands run in the app and never reach the agent.
pub(super) fn is_leo_command(draft: &str) -> bool {
    let name = draft.trim_start().strip_prefix('/').and_then(|rest| rest.split_whitespace().next());
    name.is_some_and(|name| crate::skills::LEO_COMMANDS.iter().any(|(command, _)| *command == name))
}

pub(super) fn queue_button(ui: &mut Ui, content: egui::Button<'_>, name: &'static str, blocked: Option<&str>) -> bool {
    let enabled = blocked.is_none();
    let response = ui
        .add_enabled(enabled, content.small().frame_when_inactive(false).min_size(egui::Vec2::splat(24.0)))
        .on_hover_text(name)
        .on_disabled_hover_text(blocked.unwrap_or_default());
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, enabled, name));
    response.clicked()
}

pub(super) fn has_images(owner: Option<&str>) -> bool {
    owner.is_some_and(|owner| images().get(owner).is_some_and(|draft| !draft.is_empty()))
}

/// Frame number + 1 of the last frame a popup was open, so `shortcuts` leaves Esc to it.
fn menu_frame() -> egui::Id {
    egui::Id::new("menu-frame")
}

pub(super) fn menu_open(ctx: &egui::Context) -> bool {
    ctx.data(|d| d.get_temp::<u64>(menu_frame())).is_some_and(|until| ctx.cumulative_frame_nr() <= until)
}

pub(super) fn mark_menu_open(ctx: &egui::Context) {
    let until = ctx.cumulative_frame_nr() + 1;
    ctx.data_mut(|d| d.insert_temp(menu_frame(), until));
}

pub(super) fn cursor_in(ctx: &egui::Context, edit_id: egui::Id, draft: &str) -> usize {
    egui::TextEdit::load_state(ctx, edit_id).and_then(|s| s.cursor.char_range()).map_or(draft.chars().count(), |r| r.primary.index.into())
}

fn is_image(path: &Path) -> bool {
    path.extension().is_some_and(|e| IMAGE_EXT.iter().any(|x| e.eq_ignore_ascii_case(x)))
}

pub(super) enum ImagePreview {
    Loading(Job<Option<egui::ColorImage>>),
    Ready(Option<egui::TextureHandle>),
}

pub(super) const FILE_CAP: u64 = 50 * 1024 * 1024;

pub(super) static DECODING: Mutex<()> = Mutex::new(());
const CHIP_PIXELS: u32 = 256;
const TILE_PIXELS: u32 = 640;
const PICTURE: f32 = 60.0;
const PICTURE_EDGE: f32 = 8.0;

pub(super) fn decode_preview(path: &Path, max: u32) -> Option<egui::ColorImage> {
    let _decoding = DECODING.lock().unwrap_or_else(|e| e.into_inner());
    decode(picture_bytes(path)?, max)
}

pub(super) fn picture_bytes(path: &Path) -> Option<Vec<u8>> {
    if !std::fs::metadata(path).ok()?.is_file() {
        return None;
    }
    let mut bytes = Vec::new();
    std::io::Read::read_to_end(&mut std::io::Read::take(std::fs::File::open(path).ok()?, FILE_CAP + 1), &mut bytes).ok()?;
    (bytes.len() as u64 <= FILE_CAP).then_some(bytes)
}

pub(super) fn decode_bytes(bytes: Vec<u8>, max: u32) -> Option<egui::ColorImage> {
    let _decoding = DECODING.lock().unwrap_or_else(|e| e.into_inner());
    decode(bytes, max)
}

pub(super) fn upright(bytes: Vec<u8>, mut limits: image::Limits, most_pixels: u64) -> Option<(image::DynamicImage, Option<Vec<u8>>)> {
    use image::ImageDecoder;
    let mut reader = image::ImageReader::new(std::io::Cursor::new(bytes)).with_guessed_format().ok()?;
    reader.limits(limits.clone());
    let mut decoder = reader.into_decoder().ok()?;
    let (width, height) = decoder.dimensions();
    limits.reserve(decoder.total_bytes()).ok()?;
    if u64::from(width) * u64::from(height) > most_pixels {
        return None;
    }
    let colors = decoder.icc_profile().ok().flatten().filter(|profile| profile.get(16..20) == Some(b"RGB ".as_slice()));
    let turn = decoder.orientation().unwrap_or(image::metadata::Orientation::NoTransforms);
    let mut image = image::DynamicImage::from_decoder(decoder).ok()?;
    image.apply_orientation(turn);
    Some((image, colors))
}

pub(super) fn upright_size(bytes: &[u8]) -> Option<[u32; 2]> {
    use image::{ImageDecoder, metadata::Orientation as O};
    let mut decoder = image::ImageReader::new(std::io::Cursor::new(bytes)).with_guessed_format().ok()?.into_decoder().ok()?;
    let (width, height) = decoder.dimensions();
    let turned = matches!(decoder.orientation(), Ok(O::Rotate90 | O::Rotate270 | O::Rotate90FlipH | O::Rotate270FlipH));
    Some(if turned { [height, width] } else { [width, height] })
}

fn decode(bytes: Vec<u8>, max: u32) -> Option<egui::ColorImage> {
    // shortcut: GIF and WebP use system Preview until inline decoding is needed.
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(12_000);
    limits.max_image_height = Some(12_000);
    limits.max_alloc = Some(128 * 1024 * 1024);
    let (image, _) = upright(bytes, limits, u64::MAX)?;
    let image = if image.width() > max || image.height() > max { image.thumbnail(max, max) } else { image }.to_rgba8();
    Some(egui::ColorImage::from_rgba_unmultiplied([image.width() as usize, image.height() as usize], image.as_raw()))
}

#[derive(Clone)]
pub(super) struct Hit {
    group: Option<&'static str>,
    glyph: &'static str,
    name: String,
    hint: String,
    tag: &'static str,
    insert: String,
    tip: String,
}

const ROW_HEIGHT: f32 = MENU_ROW;

fn slash_group(name: &str, source: &str) -> (&'static str, u8) {
    match name {
        "clear" | "compact" | "leo:btw" => ("Conversation", 0),
        _ if name.starts_with("leo:pr-") => ("Pull request", 2),
        _ if matches!(source, "built-in" | "leo") => ("Work", 1),
        _ => ("Your skills", 3),
    }
}

fn slash_icon(name: &str) -> &'static str {
    match name {
        "clear" => icon::ERASER,
        "compact" => icon::ARROWS_IN,
        "leo:btw" => icon::CHAT_CIRCLE,
        "leo:review" => icon::EYE,
        "leo:until" => icon::CLOCK,
        "leo:goal" => icon::TARGET,
        "leo:pr-review" => icon::GIT_PULL_REQUEST,
        "leo:pr-ask" => icon::QUESTION,
        "leo:pr-explain" => icon::ARTICLE,
        "leo:pr-describe" => icon::PENCIL_SIMPLE,
        _ => icon::LIGHTNING,
    }
}

fn slash_source(provider: Provider, source: &str) -> &'static str {
    match (provider, source) {
        (_, "built-in" | "leo") => "",
        (Provider::Claude, "user") => "Claude",
        (Provider::Copilot, "user") => "Copilot",
        (Provider::Codex, "codex") => "Codex",
        (Provider::Agy, "agy") => "Agy",
        (_, "project") => "Project",
        (_, "plugin") => "Plugin",
        _ => "",
    }
}

pub(super) fn attachment_chip(ui: &mut Ui, glyph: &str, label: &str, tint: Color32, remove_label: &str) -> (egui::Response, bool) {
    chip(ui, |ui| _ = ui.label(ico(glyph).size(12.5).color(tint)), label, tint, remove_label)
}

pub(super) fn chip(ui: &mut Ui, lead: impl FnOnce(&mut Ui), label: &str, tint: Color32, remove_label: &str) -> (egui::Response, bool) {
    let max_label = (ui.available_width() - 56.0).clamp(40.0, 220.0);
    let mut remove_clicked = false;
    let shown = Frame::new()
        .fill(p().tint)
        .corner_radius(6)
        .inner_margin(Margin::symmetric(7, 3))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 5.0;
                lead(ui);
                let shown = ui.scope(|ui| {
                    ui.set_max_width(max_label);
                    ui.add(egui::Label::new(RichText::new(label).font(medium(12.0)).color(if tint == p().link { p().link } else { p().muted })).truncate().selectable(false).sense(Sense::click()))
                }).inner;
                let (close_rect, close) = ui.allocate_exact_size(egui::Vec2::splat(16.0), Sense::click());
                if close.hovered() || close.has_focus() {
                    ui.painter().rect_filled(close_rect, 4, p().soft());
                }
                if close.has_focus() {
                    ui.painter().rect_stroke(close_rect, 4, Stroke::new(1.5, p().text), egui::StrokeKind::Inside);
                }
                ui.painter().text(close_rect.center(), egui::Align2::CENTER_CENTER, icon::X, icon_font(11.0), p().muted);
                close.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, remove_label));
                remove_clicked = close.on_hover_text(remove_label).clicked();
                shown
            }).inner
        }).inner;
    (shown, remove_clicked)
}

pub(super) struct Menu {
    pub(super) key: String,
    pub(super) start: usize,
    pub(super) end: usize,
    pub(super) sel: usize,
    is_trigger: bool,
    rows: Vec<Hit>,
}

impl Menu {
    pub(super) fn len(&self) -> usize {
        self.rows.len()
    }

    pub(super) fn insert(&self, row: usize) -> &str {
        &self.rows[row].insert
    }
}

pub(super) fn ref_menu(entries: &[crate::github::Entry], start: usize, end: usize, query: &str, sel: usize) -> Option<Menu> {
    let q = query.to_lowercase();
    let rows: Vec<Hit> = entries
        .iter()
        .filter(|e| e.number.to_string().starts_with(&q) || e.title.to_lowercase().contains(&q))
        .take(6)
        .map(|e| Hit {
            group: None,
            glyph: if e.pull { icon::GIT_PULL_REQUEST } else { icon::RECORD },
            name: format!("#{}", e.number),
            hint: crate::github::one_line(&e.title, 100),
            tag: if e.pull { "PR" } else { "Issue" },
            insert: format!("#{} ", e.number),
            tip: String::new(),
        })
        .collect();
    (!rows.is_empty()).then(|| Menu { key: query.to_string(), start, end, sel: sel.min(rows.len() - 1), is_trigger: true, rows })
}

/// The `/` or `@` word the cursor is in: (trigger, start char, text after it).
fn token(draft: &str, cursor: usize) -> Option<(char, usize, String)> {
    let before: Vec<char> = draft.chars().take(cursor).collect();
    let start = before.iter().rposition(|c| c.is_whitespace()).map_or(0, |i| i + 1);
    let trigger = *before.get(start).filter(|c| matches!(c, '/' | '@'))?;
    Some((trigger, start, before[start + 1..].iter().collect()))
}

fn skill_spans(text: &str, names: &HashSet<&str>, allow_leading: bool) -> Vec<(Range<usize>, bool)> {
    let words = text.trim_start();
    let first = text.len() - words.len();
    let mut spans = Vec::new();
    let mut plain_start = 0;
    let mut start = first;
    for part in words.split_inclusive(char::is_whitespace) {
        let word = part.trim_end();
        if let Some(name) = word.strip_prefix('/')
            && !name.is_empty()
            && (names.contains(name)
                || allow_leading && start == first && name.chars().all(|c| c.is_alphanumeric() || matches!(c, '-' | '_' | ':')))
        {
            let end = start + word.len();
            if plain_start < start {
                spans.push((plain_start..start, false));
            }
            spans.push((start..end, true));
            plain_start = end;
        }
        start += part.len();
    }
    if plain_start < text.len() || spans.is_empty() {
        spans.push((plain_start..text.len(), false));
    }
    spans
}

pub(super) fn draft_layout(
    text: &str,
    pastes: &HashMap<String, String>,
    names: &HashSet<&str>,
    allow_leading: bool,
    ink: Color32,
    width: f32,
) -> egui::text::LayoutJob {
    let mut job = egui::text::LayoutJob::default();
    job.wrap.max_width = width;
    let font = writing(14.0);
    let icon_f = icon_font(14.0);
    let mut i = 0;
    let mut plain_start = 0;
    while i < text.len() {
        if let Some(glyph) = [icon::QUOTES, icon::IMAGE].into_iter().find(|glyph| text[i..].starts_with(glyph))
            && let Some((len, _)) = chip_at(text, i, pastes)
        {
            if plain_start < i {
                append_skill_spans(&mut job, &text[plain_start..i], names, allow_leading && plain_start == 0, &font, ink);
            }
            let glyph_len = glyph.len();
            job.append(&text[i..i + glyph_len], 0.0, egui::TextFormat::simple(icon_f.clone(), p().link));
            job.append(&text[i + glyph_len..i + len], 0.0, egui::TextFormat::simple(font.clone(), p().link));
            i += len;
            plain_start = i;
        } else {
            i += text[i..].chars().next().unwrap().len_utf8();
        }
    }
    if plain_start < text.len() || text.is_empty() {
        append_skill_spans(&mut job, &text[plain_start..], names, allow_leading && plain_start == 0, &font, ink);
    }
    job
}

fn append_skill_spans(
    job: &mut egui::text::LayoutJob,
    text: &str,
    names: &HashSet<&str>,
    allow_leading: bool,
    font: &egui::FontId,
    ink: Color32,
) {
    for (range, is_skill) in skill_spans(text, names, allow_leading) {
        let color = if is_skill { p().agent } else { ink };
        job.append(&text[range], 0.0, egui::TextFormat::simple(font.clone(), color));
    }
}

pub(super) fn skill_layout(text: &str, names: &HashSet<&str>, allow_leading: bool, ink: Color32, width: f32) -> egui::text::LayoutJob {
    let mut job = egui::text::LayoutJob::default();
    job.wrap.max_width = width;
    let font = writing(14.0);
    let mut after_chip = false;
    for part in crate::github::parts(text) {
        match part {
            crate::github::Part::Text(t) if t.len() == text.len() => append_skill_spans(&mut job, t, names, allow_leading, &font, ink),
            crate::github::Part::Text(t) => job.append(&format!("{}{} ", if after_chip { "\n" } else { "" }, t.trim()), 0.0, egui::TextFormat::simple(font.clone(), ink)),
            crate::github::Part::Data { kind, title, .. } => {
                let glyph = match kind {
                    "issue" => icon::CIRCLE,
                    "pull" => icon::GIT_PULL_REQUEST,
                    "linear" | "jira" => icon::TICKET,
                    _ => icon::QUOTES,
                };
                job.append(glyph, 0.0, egui::TextFormat::simple(icon_font(14.0), p().link));
                job.append(&format!("\u{a0}{} ", if title.len() < 24 { title.replace(' ', "\u{a0}") } else { title.to_string() }), 0.0, egui::TextFormat::simple(font.clone(), p().link));
                after_chip = true;
            }
        }
    }
    job
}

pub(super) fn typing(ui: &Ui) -> bool {
    ui.input(|i| i.events.iter().any(|e| matches!(e, egui::Event::Text(_) | egui::Event::Paste(_) | egui::Event::Ime(_))))
}

pub(super) fn ime_composing_for(ui: &Ui, id: egui::Id) -> bool {
    let id = id.with("composer-ime");
    let was = ui.data(|d| d.get_temp::<bool>(id)).unwrap_or(false);
    let (now, composed) = ui.input(|input| {
        input.events.iter().fold((was, false), |(now, composed), event| match event {
            egui::Event::Ime(egui::ImeEvent::Preedit { text, .. }) => (!text.is_empty(), composed || !text.is_empty()),
            egui::Event::Ime(egui::ImeEvent::Commit(_)) => (false, composed),
            _ => (now, composed),
        })
    });
    ui.data_mut(|d| d.insert_temp(id, now));
    was || composed
}

pub(super) fn consume_bare(input: &mut egui::InputState, key: Key) -> bool {
    let mut hit = false;
    input.events.retain(|event| {
        let bare = matches!(event, egui::Event::Key { key: k, pressed: true, modifiers, .. } if *k == key && modifiers.is_none());
        hit |= bare;
        !bare
    });
    hit
}

fn dismissed_id(edit_id: egui::Id) -> egui::Id {
    edit_id.with("composer-menu-dismissed")
}

fn past_prompt(t: &Thread, back: usize) -> Option<&str> {
    t.items.iter().rev().filter(|i| i.kind == Kind::User && i.detail != crate::core::AUTO_DETAIL).nth(back - 1).map(|i| i.text.as_str())
}

fn recall(ui: &Ui, t: &Thread, draft: &str) -> (egui::Id, usize) {
    let at = ui.make_persistent_id(("prompt-history", &t.id));
    let stored = ui.data(|d| d.get_temp::<usize>(at)).unwrap_or(0);
    (at, if stored > 0 && past_prompt(t, stored) == Some(draft) { stored } else { 0 })
}

fn ime_composing(ui: &Ui) -> bool {
    ime_composing_for(ui, egui::Id::new("composer-ime"))
}

fn short_hint(name: &str) -> Option<&'static str> {
    Some(match name {
        "clear" => "Start over",
        "compact" => "Summarize to free up space",
        "leo:btw" => "Ask on the side without changing this thread",
        "leo:goal" => "Keep improving until a number is reached",
        "leo:review" => "Review your changes or this branch",
        "leo:until" => "Keep working until a set time",
        "leo:pr-review" => "Review it",
        "leo:pr-ask" => "Ask a question about it",
        "leo:pr-explain" => "Explain what it does",
        "leo:pr-describe" => "Write the title and description",
        _ => return None,
    })
}

fn skill_hit(s: &skills::Skill, list: &[skills::Skill], provider: Provider) -> Hit {
    let short = s.name.strip_prefix("leo:").filter(|short| !list.iter().any(|other| other.name == *short));
    let builtin = matches!(s.source, "built-in" | "leo");
    let hint = short_hint(&s.name).filter(|_| builtin);
    Hit {
        group: Some(slash_group(&s.name, s.source).0),
        glyph: slash_icon(&s.name),
        name: format!("/{}", short.unwrap_or(&s.name)),
        hint: hint.map_or_else(|| s.description.clone(), str::to_string),
        tag: slash_source(provider, s.source),
        insert: format!("/{} ", s.name),
        tip: hint.map_or_else(String::new, |_| s.description.clone()),
    }
}

fn skill_rows(list: &[skills::Skill], q: &str, provider: Provider) -> Vec<Hit> {
    let mut v: Vec<(u8, u8, &skills::Skill)> = list
        .iter()
        .filter_map(|s| {
            let short = s.name.strip_prefix("leo:").unwrap_or(&s.name);
            let rank = [skills::rank(short, q), skills::rank(&s.name, q)].into_iter().flatten().min()?;
            Some((slash_group(&s.name, s.source).1, rank, s))
        })
        .collect();
    if q.is_empty() {
        v.sort_by_key(|(g, _, s)| (*g, s.name.as_str()));
        v.truncate(10);
    } else {
        v.sort_by_key(|(_, r, s)| (*r, s.name.len()));
        v.truncate(MENU_ROWS);
        v.sort_by_key(|(g, r, s)| (*g, *r, s.name.len()));
    }
    v.into_iter().map(|(_, _, s)| skill_hit(s, list, provider)).collect()
}

pub(super) fn matching_files<'a>(list: &'a [String], q: &str, limit: usize) -> impl Iterator<Item = &'a str> {
    let mut v: Vec<(u8, &String)> = list
        .iter()
        .filter_map(|f| {
            let name = f.rsplit('/').next().unwrap_or(f);
            Some((skills::rank(name, q).or_else(|| skills::rank(f, q).map(|r| r + 3))?, f))
        })
        .collect();
    let key = |(rank, path): &(u8, &String)| (*rank, path.len());
    if v.len() > limit {
        v.select_nth_unstable_by(limit, |a, b| key(a).cmp(&key(b)).then_with(|| a.1.cmp(b.1)));
        v.truncate(limit);
    }
    v.sort_unstable_by(|a, b| key(a).cmp(&key(b)).then_with(|| a.1.cmp(b.1)));
    v.into_iter().map(|(_, f)| f.as_str())
}

fn file_rows(list: &[String], q: &str) -> Vec<Hit> {
    matching_files(list, q, MENU_ROWS)
        .map(|f| {
            let (dir, name) = f.rsplit_once('/').unwrap_or(("", f));
            Hit { group: None, glyph: icon::FILE, name: name.into(), hint: dir.into(), tag: "", insert: file_reference(f), tip: String::new() }
        })
        .collect()
}

pub(super) fn file_reference(path: &str) -> String {
    if path.chars().any(char::is_whitespace) {
        // Both providers receive the full path as text when an @ mention would split it.
        format!("{} ", serde_json::Value::String(path.to_owned()))
    } else {
        format!("@{path} ")
    }
}

pub(super) type Choice = (Provider, String, String);

pub(super) fn shown_choice(st: &State, t: &Thread) -> Choice {
    let model = if t.auto { AUTO.into() } else { t.model.clone() };
    let effort = st.fit_effort(t.provider, &model, t.effort.as_deref().unwrap_or_default());
    (t.provider, model, effort)
}


pub(super) fn dashed_outline(ui: &Ui, rect: egui::Rect) {
    let mut points = Vec::new();
    egui::epaint::tessellator::path::rounded_rectangle(&mut points, rect, egui::CornerRadius::same(14).into());
    points.extend(points.first().copied());
    ui.painter().extend(egui::Shape::dashed_line(&points, Stroke::new(1.0, p().faint), 4.0, 4.0));
}
/// The number key that picks an option, filled once it is picked.
pub(super) fn digit_key(ui: &mut Ui, digit: usize, on: bool) {
    let (rect, _) = ui.allocate_exact_size(egui::Vec2::splat(20.0), Sense::hover());
    let (fill, line, ink) = if on { (p().accent, p().accent, p().on_accent) } else { (p().raised, p().line, p().muted) };
    ui.painter().rect(rect, 6, fill, Stroke::new(1.0, line), egui::StrokeKind::Inside);
    ui.painter().text(rect.center(), egui::Align2::CENTER_CENTER, digit, medium(12.0), ink);
}

impl App {
    /// Directory and provider the menus read for this thread, or for the new thread being drafted.
    pub(super) fn menu_scope(&self, t: Option<&Thread>) -> (String, Provider) {
        let st = self.core.lock();
        match t {
            Some(t) => (thread_dir(&st, t), t.provider),
            None => (self.project.as_ref().and_then(|id| st.project(id)).map(|p| p.path.clone()).unwrap_or_default(), self.provider),
        }
    }

    pub(super) fn cursor(&self, ctx: &egui::Context, edit_id: egui::Id) -> usize {
        cursor_in(ctx, edit_id, &self.draft)
    }

    fn draft_hash(&self, end: usize, root: &str, provider: Provider, list_ptr: usize) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        self.draft.hash(&mut h);
        end.hash(&mut h);
        root.hash(&mut h);
        provider.name().hash(&mut h);
        list_ptr.hash(&mut h);
        h.finish()
    }

    fn menu(&self, ui: &Ui, root: &str, provider: Provider, edit_id: egui::Id) -> Option<Menu> {
        let dismissed = dismissed_id(edit_id);
        let end = self.cursor(ui.ctx(), edit_id);
        let Some((trigger, start, query)) = token(&self.draft, end) else {
            let Some((start, _)) = skills::plain_word_candidate(&self.draft, end) else {
                ui.data_mut(|d| d.remove_temp::<usize>(dismissed));
                return None;
            };
            if ui.data(|d| d.get_temp::<usize>(dismissed)) == Some(start) {
                return None;
            }
            let ctx = ui.ctx().clone();
            let (list, loaded) = skills::known_status(root, provider, move || ctx.request_repaint());
            if !loaded {
                return None;
            }
            let key = self.draft_hash(end, root, provider, Arc::as_ptr(&list) as usize);
            let memo = egui::Id::new("composer-plain-memo");
            let rows = match ui.data(|d| d.get_temp::<(u64, Vec<Hit>)>(memo)).filter(|m| m.0 == key) {
                Some(m) => m.1,
                None => {
                    let rows: Vec<Hit> = skills::plain_word_suggestions(&list, &self.draft, end, 4)
                        .map(|(_, _, found)| {
                            found.into_iter().map(|s| skill_hit(s, &list, provider)).collect()
                        })
                        .unwrap_or_default();
                    ui.data_mut(|d| d.insert_temp(memo, (key, rows.clone())));
                    rows
                }
            };
            if rows.is_empty() {
                return None;
            }
            let menu_key = format!("plain\0{start}\0{end}");
            let sel = ui.data(|d| d.get_temp::<(String, usize)>(edit_id.with("composer-menu-sel"))).filter(|s| s.0 == menu_key).map_or(0, |s| s.1);
            return Some(Menu { key: menu_key, start, end, sel: sel.min(rows.len() - 1), is_trigger: false, rows });
        };
        if ui.data(|d| d.get_temp::<usize>(dismissed)) == Some(start) {
            return None;
        }
        let q = query.to_lowercase();
        let rows = if trigger == '/' {
            let ctx = ui.ctx().clone();
            let list = skills::cached(self.core.clone(), root, provider, move || ctx.request_repaint());
            skill_rows(&list, &q, provider)
        } else {
            let dir = root.to_owned();
            let ctx = ui.ctx().clone();
            let files = FILES.get(root, move || crate::graph::every_file(&dir), move || ctx.request_repaint());
            // Filtering every indexed path is the costly part, so it is redone only when the query or the list changes.
            let (memo, key) = (egui::Id::new("composer-menu-memo"), format!("{q}\0{root}\0{:p}", Arc::as_ptr(&files)));
            match ui.data(|d| d.get_temp::<(String, Vec<Hit>)>(memo)).filter(|m| m.0 == key) {
                Some(m) => m.1,
                None => {
                    let rows = file_rows(&files, &q);
                    ui.data_mut(|d| d.insert_temp(memo, (key, rows.clone())));
                    rows
                }
            }
        };
        if rows.is_empty() {
            return None;
        }
        let key = format!("{trigger}{q}");
        let sel = ui.data(|d| d.get_temp::<(String, usize)>(edit_id.with("composer-menu-sel"))).filter(|s| s.0 == key).map_or(0, |s| s.1);
        Some(Menu { key, start, end, sel: sel.min(rows.len() - 1), is_trigger: true, rows })
    }

    fn skill_typo_note(&mut self, ui: &mut Ui, root: &str, provider: Provider, edit_id: egui::Id) {
        if !self.draft.contains('/') {
            return;
        }
        let end = self.cursor(ui.ctx(), edit_id);
        let ctx = ui.ctx().clone();
        let (list, loaded) = skills::known_status(root, provider, move || ctx.request_repaint());
        if !loaded {
            return;
        }
        let key = self.draft_hash(end, root, provider, Arc::as_ptr(&list) as usize);
        let memo = egui::Id::new("composer-typo-memo");
        let hit = match ui.data(|d| d.get_temp::<(u64, Option<(usize, usize, String, String)>)>(memo)).filter(|m| m.0 == key) {
            Some(m) => m.1,
            None => {
                let found = skills::slash_typo(&list, &self.draft, end).map(|(s, e, raw, fix)| (s, e, raw, fix.to_owned()));
                ui.data_mut(|d| d.insert_temp(memo, (key, found.clone())));
                found
            }
        };
        let Some((start, word_end, raw, fix)) = hit else { return };
        let mut apply = false;
        Frame::new()
            .fill(p().raised)
            .stroke(Stroke::new(1.0, p().line))
            .shadow(lift())
            .corner_radius(10)
            .inner_margin(Margin::symmetric(12, 8))
            .outer_margin(Margin { bottom: 8, ..Default::default() })
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = egui::vec2(10.0, 6.0);
                    ui.spacing_mut().button_padding = egui::vec2(11.0, 5.0);
                    ui.label(RichText::new(format!("\"/{raw}\" is not a known command.")).size(13.0).color(p().warn));
                    let btn = egui::Button::new(RichText::new(format!("Use /{fix}")).size(13.0).color(p().text))
                        .fill(p().tint)
                        .corner_radius(8)
                        .min_size(egui::vec2(0.0, 28.0));
                    let resp = ui.add(btn);
                    self.hot.insert("skill-fix", resp.rect);
                    apply = resp.clicked();
                });
            });
        if apply {
            let gap = if self.draft.chars().nth(word_end).is_some_and(char::is_whitespace) { "" } else { " " };
            self.splice(ui.ctx(), edit_id, start, word_end, &format!("/{fix}{gap}"));
        }
    }

    /// Replace chars `start..end` of the draft and put the cursor after the new text.
    pub(super) fn splice(&mut self, ctx: &egui::Context, edit_id: egui::Id, start: usize, end: usize, text: &str) {
        let at = |c: usize| self.draft.char_indices().nth(c).map_or(self.draft.len(), |(i, _)| i);
        let (a, b) = (at(start), at(end));
        self.draft.replace_range(a..b, text);
        if let Some(mut state) = egui::TextEdit::load_state(ctx, edit_id) {
            let cursor = egui::text::CCursor::new(start + text.chars().count());
            state.cursor.set_char_range(Some(egui::text::CCursorRange::one(cursor)));
            state.store(ctx, edit_id);
        }
        self.focus_composer = true;
    }

    /// Files dropped on the window: images become chips, anything else an `@` mention at the cursor.
    fn dropped(&mut self, ui: &Ui, t: Option<&Thread>, edit_id: egui::Id) {
        let files: Vec<PathBuf> = ui.input(|i| i.raw.dropped_files.iter().filter_map(|f| f.path.clone()).collect());
        if files.is_empty() {
            return;
        }
        self.attach(ui.ctx(), t, edit_id, files);
    }

    fn pasted(&mut self, ui: &Ui, t: Option<&Thread>, edit_id: egui::Id) {
        let files = self.draft_key().map(take_pasted).unwrap_or_default();
        if !files.is_empty() {
            self.attach(ui.ctx(), t, edit_id, files);
        }
    }

    /// Images become chips, anything else an `@` mention at the cursor.
    fn attach(&mut self, ctx: &egui::Context, t: Option<&Thread>, edit_id: egui::Id, files: Vec<PathBuf>) {
        let Some(owner) = self.draft_key().map(str::to_owned) else { return };
        let root = self.menu_scope(t).0;
        for path in files {
            if is_image(&path) {
                let at = self.cursor(ctx, edit_id);
                let at = name_picture(&mut self.draft, &mut self.pastes, at, &path);
                cursor_to(ctx, edit_id, at);
                add_image(&owner, path);
                continue;
            }
            let shown = path.strip_prefix(&root).unwrap_or(&path).to_string_lossy().into_owned();
            let end = self.cursor(ctx, edit_id);
            let lead = if self.draft.chars().take(end).last().is_none_or(char::is_whitespace) { "" } else { " " };
            self.splice(ctx, edit_id, end, end, &format!("{lead}{}", file_reference(&shown)));
        }
        ctx.request_repaint();
    }

    pub(super) fn attach_to_side(&mut self, ctx: &egui::Context, owner: &str, root: &str, edit_id: egui::Id, files: Vec<PathBuf>) {
        for path in files {
            if is_image(&path) {
                let at = cursor_in(ctx, edit_id, &self.side_draft);
                let at = name_picture(&mut self.side_draft, &mut self.side_pastes, at, &path);
                cursor_to(ctx, edit_id, at);
                add_image(owner, path);
                continue;
            }
            let shown = path.strip_prefix(root).unwrap_or(&path).to_string_lossy().into_owned();
            let end = egui::TextEdit::load_state(ctx, edit_id).and_then(|s| s.cursor.char_range()).map_or(self.side_draft.chars().count(), |r| r.primary.index.into());
            let lead = if self.side_draft.chars().take(end).last().is_none_or(char::is_whitespace) { "" } else { " " };
            let insert = format!("{lead}{}", file_reference(&shown));
            let at = self.side_draft.char_indices().nth(end).map_or(self.side_draft.len(), |(i, _)| i);
            self.side_draft.replace_range(at..at, &insert);
            if let Some(mut state) = egui::TextEdit::load_state(ctx, edit_id) {
                let cursor = egui::text::CCursor::new(end + insert.chars().count());
                state.cursor.set_char_range(Some(egui::text::CCursorRange::one(cursor)));
                state.store(ctx, edit_id);
            }
        }
        ctx.request_repaint();
    }

    pub(super) fn draft_images_for(&mut self, ui: &mut Ui, owner: &str, edit_id: egui::Id) {
        let paths = images().get(owner).cloned().unwrap_or_default();
        if !paths.is_empty() {
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = egui::vec2(6.0, 6.0);
                for path in paths {
                    if self.image_chip(ui, owner, &path) {
                        if let Some(draft) = images().get_mut(owner) {
                            draft.retain(|p| p != &path);
                        }
                        if owner.starts_with("side:") {
                            unname_picture(&mut self.side_draft, &mut self.side_pastes, &path);
                        } else {
                            unname_picture(&mut self.draft, &mut self.pastes, &path);
                        }
                        self.image_previews.remove(&(path, CHIP_PIXELS));
                        if edit_id == draft_id().with(owner) && owner.starts_with("side:") {
                            self.side_focus_composer = true;
                        } else {
                            self.focus_composer = true;
                        }
                    }
                }
            });
        }
    }

    fn draft_attachments(&mut self, ui: &mut Ui, owner: &str, edit_id: egui::Id) {
        let paths = images().get(owner).cloned().unwrap_or_default();
        let active_pastes: Vec<String> = chip_ranges(&self.draft, &self.pastes)
            .into_iter()
            .map(|(_, _, _, _, key)| key)
            .filter(|key| key.starts_with('['))
            .collect();
        let has_picked = self.picked().is_some();
        if paths.is_empty() && active_pastes.is_empty() && !has_picked {
            return;
        }
        let mut remove_image: Option<PathBuf> = None;
        let mut remove_paste: Option<String> = None;
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = egui::vec2(6.0, 6.0);
            for path in &paths {
                if self.image_chip(ui, owner, path) {
                    remove_image = Some(path.clone());
                }
            }
            let mut seen = HashSet::new();
            for key in &active_pastes {
                if !seen.insert(key.as_str()) {
                    continue;
                }
                let stripped = key.trim_start_matches('[').trim_end_matches(']');
                let label = stripped.strip_prefix("Pasted ").map_or_else(|| stripped.to_string(), |rest| format!("Pasted, {rest}"));
                let (_, removed) = attachment_chip(ui, icon::COPY, &label, p().muted, &format!("Remove {label}"));
                if removed {
                    remove_paste = Some(key.clone());
                }
            }
            if has_picked {
                self.picked_row(ui);
            }
        });
        if let Some(path) = remove_image {
            if let Some(draft) = images().get_mut(owner) {
                draft.retain(|p| p != &path);
            }
            unname_picture(&mut self.draft, &mut self.pastes, &path);
            self.image_previews.remove(&(path, CHIP_PIXELS));
            self.focus_composer = true;
        }
        if let Some(key) = remove_paste {
            remove_cite(&mut self.draft, &mut self.pastes, &key);
            cursor_to_end(ui.ctx(), edit_id, &self.draft);
            self.focus_composer = true;
        }
    }

    fn image_chip(&mut self, ui: &mut Ui, owner: &str, path: &Path) -> bool {
        let name = picture_name(path);
        let preview = self.image_previews.entry((path.to_owned(), CHIP_PIXELS)).or_insert_with(|| {
            let path = path.to_owned();
            ImagePreview::Loading(spawn_job(ui.ctx(), move || decode_preview(&path, CHIP_PIXELS)))
        });
        if let ImagePreview::Loading(job) = preview {
            let loaded = job.lock().unwrap().take();
            if let Some(image) = loaded {
                *preview = ImagePreview::Ready(image.map(|image| ui.ctx().load_texture(&name, image, egui::TextureOptions::LINEAR)));
            }
        }
        let texture = match preview {
            ImagePreview::Ready(Some(texture)) => Some(egui::load::SizedTexture::from_handle(texture)),
            _ => None,
        };
        let (rect, _) = ui.allocate_exact_size(egui::Vec2::splat(PICTURE + PICTURE_EDGE), Sense::hover());
        let tile = egui::Rect::from_min_max(rect.min + egui::vec2(0.0, PICTURE_EDGE), rect.max - egui::vec2(PICTURE_EDGE, 0.0));
        let resp = ui.interact(tile, ui.id().with(("picture", path)), Sense::click());
        resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, &name));
        ui.painter().rect_filled(tile, 10, p().tint);
        match texture {
            Some(picture) => {
                let shown = egui::Vec2::splat(picture.size.min_elem()) / picture.size;
                let part = egui::Rect::from_center_size(egui::pos2(0.5, 0.5), shown);
                egui::Image::from_texture(picture).uv(part).corner_radius(10).paint_at(ui, tile);
            }
            None => _ = ui.painter().text(tile.center(), egui::Align2::CENTER_CENTER, icon::IMAGE, icon_font(18.0), p().muted),
        }
        let edge = if resp.has_focus() { Stroke::new(2.0, p().text) } else { Stroke::new(1.0, p().line) };
        ui.painter().rect_stroke(tile, 10, edge, egui::StrokeKind::Inside);
        let corner = egui::Rect::from_center_size(tile.right_top() + egui::vec2(-2.0, 2.0), egui::Vec2::splat(20.0));
        let remove = ui.interact(corner, ui.id().with(("remove-picture", path)), Sense::click());
        ui.painter().rect_filled(corner, 7, p().raised);
        ui.painter().rect_filled(corner, 7, row_fill(ui, &remove, false));
        ui.painter().rect_stroke(corner, 7, if remove.has_focus() { Stroke::new(2.0, p().text) } else { Stroke::new(1.0, p().line) }, egui::StrokeKind::Inside);
        ui.painter().text(corner.center(), egui::Align2::CENTER_CENTER, icon::X, icon_font(11.0), p().text);
        let label = format!("Remove {name}");
        remove.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, &label));
        self.hot.insert("picture-chip", tile);
        if resp.on_hover_text(&name).clicked() {
            self.draw_on(ui.ctx(), owner, path);
        }
        remove.on_hover_text(label).clicked()
    }

    pub(super) fn image_tile(&mut self, ui: &mut Ui, path: &Path, removable: bool) -> bool {
        let size = egui::vec2(68.0, 68.0);
        let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
        let name = picture_name(path);
        resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, &name));
        let resp = resp.on_hover_text(&name);
        ui.painter().rect_filled(rect, 8, p().tint);
        let preview = self.image_previews.entry((path.to_owned(), TILE_PIXELS)).or_insert_with(|| {
            let path = path.to_owned();
            ImagePreview::Loading(spawn_job(ui.ctx(), move || decode_preview(&path, TILE_PIXELS)))
        });
        if let ImagePreview::Loading(job) = preview {
            let loaded = job.lock().unwrap().take();
            if let Some(image) = loaded {
                *preview = ImagePreview::Ready(image.map(|image| ui.ctx().load_texture(&name, image, egui::TextureOptions::LINEAR)));
            }
        }
        let texture = if let ImagePreview::Ready(Some(texture)) = preview {
            let source = egui::load::SizedTexture::from_handle(texture);
            let fitted = source.size * (size.x / source.size.x.max(source.size.y)).min(1.0);
            egui::Image::from_texture(source).corner_radius(8).paint_at(ui, egui::Rect::from_center_size(rect.center(), fitted));
            Some(source)
        } else {
            ui.put(rect, egui::Label::new(ico(icon::IMAGE).color(p().muted)).selectable(false));
            None
        };
        let id = resp.id.with(("image-preview", path));
        if resp.clicked() {
            ui.data_mut(|d| d.insert_temp(id, true));
        }
        let loading = matches!(preview, ImagePreview::Loading(_));
        if image_preview(ui, id, &name, path, texture, loading, self.may_draw()) {
            self.draw_copy(ui.ctx(), None, path.to_owned());
        }
        if !removable {
            return false;
        }
        let close = egui::Rect::from_min_size(rect.right_top() - egui::vec2(22.0, 0.0), egui::vec2(22.0, 22.0));
        let remove = ui.interact(close, id.with("remove"), Sense::click());
        ui.painter().rect_filled(close, 6, p().raised);
        ui.painter().rect_filled(close, 6, row_fill(ui, &remove, false));
        if remove.has_focus() {
            ui.painter().rect_stroke(close, 6, Stroke::new(2.0, p().text), egui::StrokeKind::Inside);
        }
        ui.painter().text(close.center(), egui::Align2::CENTER_CENTER, icon::X, icon_font(12.0), p().text);
        remove.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, "Remove image"));
        remove.on_hover_text("Remove image").clicked()
    }

    /// Draws the popup above the composer; returns the row clicked.
    pub(super) fn menu_popup(&self, ctx: &egui::Context, m: &Menu, above: egui::Rect) -> Option<usize> {
        let mut picked = None;
        let groups = {
            let mut count = 0usize;
            let mut last = None;
            for h in &m.rows {
                if let Some(g) = h.group && last != Some(g) {
                    count += 1;
                    last = Some(g);
                }
            }
            count
        };
        let commands = m.is_trigger && m.rows.first().is_some_and(|h| h.group.is_some());
        let footer = if commands { 0.0 } else { 33.0 };
        let height = m.rows.len() as f32 * ROW_HEIGHT + groups as f32 * 22.0 + footer + 10.0;
        let column = m.rows.iter().filter(|h| h.group.is_some())
            .map(|h| ctx.fonts_mut(|f| f.layout_no_wrap(h.name.clone(), medium(13.0), p().text).size().x))
            .fold(110.0_f32, f32::max)
            .min(240.0)
            .min((above.width() - 12.0).max(200.0) * 0.55);
        let mut top = above.top() - 8.0 - height;
        if top < 8.0 && above.bottom() + 8.0 + height <= ctx.content_rect().bottom() {
            top = above.bottom() + 8.0;
        }
        let pos = egui::pos2(above.left(), top.max(8.0));
        egui::Area::new(egui::Id::new("composer-menu"))
            .order(egui::Order::Foreground)
            .fixed_pos(pos)
            .show(ctx, |ui| {
                Frame::popup(ui.style()).show(ui, |ui| {
                    ui.set_width((above.width() - 12.0).max(200.0));
                    ui.spacing_mut().item_spacing.y = 0.0;
                    let mut heading = None;
                    for (i, h) in m.rows.iter().enumerate() {
                        if let Some(g) = h.group && heading != Some(g) {
                            heading = Some(g);
                            Frame::new().inner_margin(Margin { left: 8, top: 6, bottom: 2, right: 8 }).show(ui, |ui| {
                                ui.label(RichText::new(g).font(medium(11.0)).color(p().faint));
                            });
                        }
                        let resp = row_of(ui, ROW_HEIGHT, &h.name, i == m.sel, 0.0, |ui| {
                            ui.label(ico(h.glyph).size(15.0).color(p().muted));
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if !h.tag.is_empty() {
                                    ui.add(egui::Label::new(RichText::new(h.tag).size(12.0).color(p().faint)));
                                }
                                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                                    if h.group.is_some() {
                                        ui.allocate_ui_with_layout(egui::vec2(column + 16.0, ROW_HEIGHT), Layout::left_to_right(Align::Center), |ui| {
                                            ui.set_min_width(column + 16.0);
                                            ui.add(egui::Label::new(RichText::new(&h.name).font(medium(13.0)).color(p().text)).truncate());
                                        });
                                    } else {
                                        ui.add(egui::Label::new(RichText::new(&h.name).size(13.0).color(p().text)).truncate());
                                    }
                                    ui.add(egui::Label::new(RichText::new(&h.hint).size(12.0).color(p().muted)).truncate());
                                });
                            });
                        });
                        if resp.hovered() && ui.input(|i| i.pointer.primary_pressed()) {
                            picked = Some(i);
                        }
                        if !h.tip.is_empty() {
                            resp.on_hover_text(&h.tip);
                        }
                    }
                    if commands {
                        return;
                    }
                    ui.add_space(4.0);
                    let r = ui.cursor();
                    ui.painter().hline(r.x_range(), r.min.y, Stroke::new(1.0, p().line));
                    ui.add_space(5.0);
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 6.0;
                        keycap(ui, "↑↓");
                        ui.label(RichText::new("move").size(11.5).color(p().faint));
                        if m.is_trigger {
                            keycap(ui, "↵");
                            ui.label(RichText::new("choose").size(11.5).color(p().faint));
                        }
                        keycap(ui, "tab");
                        ui.label(RichText::new("fill").size(11.5).color(p().faint));
                        if ui.available_width() > 84.0 {
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                ui.label(RichText::new("type to filter").size(11.5).color(p().faint));
                            });
                        }
                    });
                });
            });
        picked
    }


    pub(super) fn approval_shortcut(&self, ui: &Ui) -> bool {
        let ctx = ui.ctx();
        let Some((key, modifiers)) = approval_key(ui).filter(|_| self.in_beside == self.beside_active()) else { return false };
        let Some(thread) = self.thread.as_deref() else { return false };
        let edit = draft_id().with(thread);
        if !self.draft.is_empty() || has_images(self.draft_key()) || self.links.contains_key(thread) || PASTING.load(Relaxed) > 0
            || self.remote_open() || self.find.is_some() || self.approval_input_blocked(ui, edit)
        {
            return false;
        }
        let Some((frame, asker, id, whole)) = ui.data(|d| d.get_temp::<(u64, String, String, bool)>(edit.with("approval"))) else { return false };
        if frame + 1 != ctx.cumulative_frame_nr() || key == Key::Enter && !whole || !ui.input_mut(|i| i.consume_key(modifiers, key)) {
            return false;
        }
        self.core.answer(&asker, &id, key == Key::Enter);
        true
    }

    pub(super) fn approval_input_blocked(&self, ui: &Ui, edit: egui::Id) -> bool {
        let ctx = ui.ctx();
        self.page_open() || self.show_settings || self.issues.is_some() || self.import.is_some()
            || self.usage_window.is_some() || self.selection_bar.is_some() || self.review.confirm.is_some()
            || self.terminal_focused() || self.opening.is_some() || !self.in_beside && self.editor.expanded && self.show_changes
            || self.escape_text_edit.is_some_and(|id| id != edit) || ctx.memory(|m| m.focused().is_some_and(|id| id != edit))
            || egui::Popup::is_any_open(ctx) || menu_open(ctx) || self.sidebar_wants_escape(ctx)
            || ctx.memory(|m| m.top_modal_layer().is_some()) || !self.in_beside && self.show_changes && ctx.viewport_rect().width() < changes::OVERLAY_BELOW
            || ctx.data(|d| d.get_temp::<egui::Id>(egui::Id::new("lineage-open-id")).and_then(|id| d.get_temp::<bool>(id)).unwrap_or(false))
            || ui.input(|i| !i.raw.dropped_files.is_empty() || i.events.iter().any(|e| matches!(e, egui::Event::Paste(_) | egui::Event::Text(_))))
    }

    pub(super) fn composer(&mut self, ui: &mut Ui, t: Option<&Thread>, stop_shortcut: bool) {
        let busy = t.is_some_and(|t| t.busy());
        if let Some(t) = t {
            let rows_height = (ui.available_height() * 0.25).clamp(0.0, 108.0);
            self.restore_stopped_queue(t);
            self.failure_banner(ui, t, rows_height);
            if !t.queue.is_empty() {
                let queue_height = (ui.available_height() * 0.3).clamp(0.0, 176.0);
                self.queued_messages(ui, t, queue_height);
            }
            if !t.later.is_empty() {
                let waiting_height = (ui.available_height() * 0.3).clamp(0.0, 176.0);
                self.waiting_messages(ui, t, waiting_height);
            }
        }
        let worker = t
            .filter(|t| pending_approval(t).is_none() && pending_question(t).is_none())
            .and_then(|t| self.core.lock().asking_worker(&t.id).cloned());
        let asker = worker.as_ref().or(t);
        if let Some(a) = asker.filter(|a| a.status == Status::WaitingApproval)
            && let Some((item, asked)) = pending_question(a)
        {
            return self.question_composer(ui, a, t.unwrap_or(a), item, &asked, stop_shortcut);
        }
        if let Some(t) = t {
            self.continue_chip(ui, t);
            self.plan_row(ui, t);
            if let Some(a) = asker
                && let Some(item) = pending_approval(a)
            {
                let whole = self.approval(ui, a, item, None);
                let frame = ui.ctx().cumulative_frame_nr();
                ui.data_mut(|d| d.insert_temp(draft_id().with(&t.id).with("approval"), (frame, a.id.clone(), item.id.clone(), whole)));
                ui.add_space(4.0);
            }
        }
        let mut edit_id = draft_id();
        if let Some(owner) = self.draft_key() {
            edit_id = draft_id().with(owner);
        }
        if std::mem::take(&mut self.caret_at_end) {
            cursor_to_end(ui.ctx(), edit_id, &self.draft);
        }
        let (root, provider) = self.menu_scope(t);
        self.skill_typo_note(ui, &root, provider, edit_id);
        let mut shown = None;
        let frame = Frame::new()
            .fill(p().raised)
            .shadow(lift())
            .corner_radius(14)
            .inner_margin(Margin::same(12))
            .outer_margin(Margin { bottom: 16, ..Default::default() })
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                // Ordinary typing can return to an unfocused draft without taking Escape from the app.
                let typing = typing(ui);
                let terminal_focused = self.terminal_focused();
                let preview_id = edit_id.with("md-preview");
                let mut preview = ui.data(|d| d.get_temp::<bool>(preview_id)).unwrap_or(false);
                let covered = ui.memory(|m| m.top_modal_layer().is_some());
                if !terminal_focused && !covered && (self.focus_composer || typing && ui.memory(|m| m.focused().is_none())) {
                    preview = false;
                    ui.memory_mut(|m| m.request_focus(edit_id));
                    self.focus_composer = false;
                }
                let focused = ui.memory(|m| m.has_focus(edit_id));
                if focused && let Some(owner) = self.draft_key() {
                    ui.data_mut(|d| d.insert_temp(draft_id(), owner.to_owned()));
                }
                let had_text_escape = self.escape_text_edit == Some(edit_id);
                let composing = ime_composing(ui);
                if let Some(m) = (!composing && (focused || had_text_escape)).then(|| self.menu(ui, &root, provider, edit_id)).flatten() {
                    let arrows = m.is_trigger
                        || (m.rows.len() > 1 && m.end == self.draft.chars().count() && t.is_none_or(|t| recall(ui, t, &expand_pastes(&self.draft, &self.pastes)).1 == 0));
                    let (up, down, pick, esc) = ui.input_mut(|i| {
                        let mut take = |key| if m.is_trigger { i.consume_key(egui::Modifiers::NONE, key) } else { consume_bare(i, key) };
                        let pick = if m.is_trigger { take(Key::Enter) | take(Key::Tab) } else { take(Key::Tab) };
                        (arrows && take(Key::ArrowUp), arrows && take(Key::ArrowDown), pick, take(Key::Escape))
                    });
                    let sel = if down { (m.sel + 1).min(m.rows.len() - 1) } else if up { m.sel.saturating_sub(1) } else { m.sel };
                    if sel != m.sel {
                        ui.data_mut(|d| d.insert_temp(edit_id.with("composer-menu-sel"), (m.key.clone(), sel)));
                    }
                    if esc {
                        ui.data_mut(|d| d.insert_temp(dismissed_id(edit_id), m.start));
                        ui.memory_mut(|memory| memory.request_focus(edit_id));
                    } else if pick {
                        let insert = m.rows[sel].insert.clone();
                        self.splice(ui.ctx(), edit_id, m.start, m.end, &insert);
                    }
                }
                let (enter_sends, steer_mid_turn) = {
                    let st = self.core.lock();
                    self.spell.on = st.settings.check_spelling;
                    (st.settings.send_on_enter, st.settings.steer_mid_turn)
                };
                let plain_enter_sends = (busy || enter_sends)
                    && !composing
                    && ui.memory(|m| m.has_focus(edit_id))
                    && ui.input_mut(|input| consume_bare(input, Key::Enter));
                if !composing && self.draft.is_empty() && ui.memory(|m| m.has_focus(edit_id)) {
                    let mut choice = t.map_or_else(|| (self.provider, self.model.clone(), self.effort.clone()), |t| self.thread_choice(t));
                    let ultracode = {
                        let st = self.core.lock();
                        crate::options::ultracode(&t.map_or_else(|| st.draft_picks(choice.0, &choice.1), |t| st.picks_for(t)))
                    };
                    if let Some(next) = self.think(ui.ctx(), edit_id, busy, ultracode, &choice) {
                        self.pick_effort(t, next, &mut choice);
                        if t.is_none() {
                            self.effort = choice.2;
                        }
                    }
                }
                if let Some(t) = t.filter(|_| ui.memory(|m| m.has_focus(edit_id))) {
                    self.prompt_history(ui, t, edit_id);
                }
                let owner = self.draft_key().unwrap_or_default().to_owned();
                let secret = self.desk.secret_row(ui, &owner, edit_id, &mut self.draft, &mut self.pastes, self.escape_text_edit);
                let linked = !secret && self.link_row(ui, t, edit_id);
                if !secret && !linked {
                    self.desk.opened(ui, &owner, &self.draft, &self.pastes);
                }
                if let Some(owner) = self.draft_key().map(str::to_owned) {
                    self.draft_attachments(ui, &owner, edit_id);
                } else {
                    self.picked_row(ui);
                }
                let suggestion = t.filter(|_| !secret && !linked && !preview).and_then(|t| self.next_message(ui, t, edit_id, composing));
                let skills = self.draft.contains('/').then(|| {
                    let ctx = ui.ctx().clone();
                    skills::known(&root, provider, move || ctx.request_repaint())
                });
                let names = skills.iter().flat_map(|list| list.iter()).map(|skill| skill.name.as_str()).collect();
                if !terminal_focused && ui.memory(|m| m.focused().is_none_or(|f| f == edit_id)) {
                    fold_pastes(ui, &mut self.pastes);
                }
                handle_chip_keys(ui, edit_id, &mut self.draft, &mut self.pastes, composing);
                let (pastes, spell) = (&self.pastes, &self.spell);
                let after_cursor = ui.memory(|m| m.has_focus(edit_id)).then(|| super::spelling::after_cursor(ui.ctx(), edit_id, &self.draft));
                let mut layouter = |ui: &Ui, buf: &dyn egui::TextBuffer, width: f32| {
                    let mut job = draft_layout(buf.as_str(), pastes, &names, false, p().text, width);
                    spell.underline(&mut job, pastes, after_cursor);
                    job.keep_trailing_whitespace = true;
                    ui.fonts_mut(|f| f.layout_job(job))
                };
                let outside = self.no_project();
                let edit = egui::TextEdit::multiline(&mut self.draft)
                    .id(edit_id)
                    .hint_text(RichText::new(if suggestion.is_some() { "" } else if linked { "Or say what you want done" } else if self.in_beside { "Message this thread" } else if outside { "Ask anything" } else { "Describe the task, / for skills, @ for files" }).font(writing(14.0)).color(p().faint))
                    .font(writing(14.0))
                    .layouter(&mut layouter)
                    .desired_rows(2)
                    .frame(egui::Frame::NONE)
                    .desired_width(f32::INFINITY);
                let single_row_width: f32 = if busy { 560.0 } else if t.is_none() { 540.0 } else { 440.0 };
                let width_id = edit_id.with("controls-width");
                let known = ui.data(|d| d.get_temp::<f32>(width_id));
                let stacked = ui.available_width() < single_row_width.max(known.filter(|_| t.is_none()).map_or(0.0, |width| width + NEW_THREAD_TOOLS));
                let footer_height = if stacked { 64.0 + ui.spacing().item_spacing.y } else { 32.0 };
                let pair_height = if t.is_none() && self.second.is_some() { 64.0 } else { 0.0 };
                let edit_height = (ui.available_height() - footer_height - pair_height - ui.spacing().item_spacing.y).clamp(0.0, 168.0);
                if preview {
                    egui::ScrollArea::vertical().max_height(edit_height).min_scrolled_height(0.0).show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        if self.draft.trim().is_empty() {
                            ui.label(RichText::new("Nothing to preview").font(writing(14.0)).color(p().faint));
                        } else {
                            let text = super::thread::hard_breaks(&expand_pastes(&self.draft, &self.pastes));
                            super::thread::markdown_typed(ui, &mut self.md, "draft-preview", &text, p().text, false);
                        }
                    });
                } else {
                    let edited = egui::ScrollArea::vertical().max_height(edit_height).min_scrolled_height(0.0).show(ui, |ui| edit.show(ui)).inner;
                    if self.spell.menu(ui, edit_id, &edited, &mut self.draft, &self.pastes) {
                        self.focus_composer = true;
                    }
                    if let Some(text) = suggestion.filter(|_| self.draft.is_empty()) {
                        super::suggest::show(ui, edit_id, &edited, &text);
                    }
                    self.spell.check(ui.ctx(), edit_id, &self.draft, &self.pastes, composing);
                    if edited.response.response.changed() {
                        self.take_link(ui, t, edit_id);
                    }
                }
                self.dropped(ui, t, edit_id);
                self.pasted(ui, t, edit_id);
                shown = focused.then(|| self.menu(ui, &root, provider, edit_id)).flatten();
                if shown.is_some() {
                    let keep_tab = egui::EventFilter { tab: true, horizontal_arrows: true, vertical_arrows: true, ..Default::default() };
                    ui.memory_mut(|m| m.set_focus_lock_filter(edit_id, keep_tab));
                }
                if plain_enter_sends {
                    if busy && enter_sends && steer_mid_turn && !self.draft.trim_start().starts_with('/') && t.is_some() {
                        self.steer();
                    } else {
                        self.send();
                    }
                }
                if t.is_none() {
                    self.second_row(ui);
                }
                let active_controls = focused || !self.draft.is_empty() || has_images(self.draft_key())
                    || ui.rect_contains_pointer(ui.max_rect()) || egui::Popup::is_any_open(ui.ctx());
                let tools_fade = if ui.style().animation_time == 0.0 {
                    if active_controls { 1.0 } else { 0.72 }
                } else {
                    egui::lerp(0.72..=1.0, ui.ctx().animate_bool_responsive(edit_id.with("controls-fade"), active_controls))
                };
                if stacked {
                    let row = ui.horizontal_wrapped(|ui| {
                        ui.multiply_opacity(tools_fade);
                        ui.scope_builder(egui::UiBuilder::new().id(edit_id.with("controls")), |ui| self.footer_controls(ui, t)).response.rect
                    }).inner;
                    if row.height() < 40.0 {
                        ui.data_mut(|d| d.insert_temp(width_id, row.width()));
                    }
                }
                ui.horizontal(|ui| {
                    ui.set_min_height(32.0);
                    ui.spacing_mut().button_padding.x = 5.0;
                    ui.spacing_mut().item_spacing.x = 4.0;
                    ui.scope(|ui| {
                        ui.multiply_opacity(tools_fade);
                        self.draft_tools(ui, t, edit_id, &mut preview);
                    });
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let reserved = if stacked { 0.0 } else { known.map_or(f32::INFINITY, |width| width + 16.0) };
                        self.footer_actions(ui, t, stop_shortcut && t.is_none_or(|t| t.status != Status::WaitingApproval), reserved);
                        if !stacked {
                            let used = ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                                ui.multiply_opacity(tools_fade);
                                ui.scope_builder(egui::UiBuilder::new().id(edit_id.with("controls")), |ui| self.footer_controls(ui, t));
                            }).response.rect.width();
                            if known != Some(used) {
                                ui.data_mut(|d| d.insert_temp(width_id, used));
                                ui.ctx().request_repaint();
                            }
                        }
                    });
                });
                ui.data_mut(|d| d.insert_temp(preview_id, preview && !self.draft.is_empty()));
            });
        let rect = frame.response.rect;
        if ui.input(|i| !i.raw.hovered_files.is_empty()) {
            ui.painter().rect_stroke(rect.with_max_y(rect.max.y - 16.0), 14, Stroke::new(1.5, p().muted), egui::StrokeKind::Inside);
        }
        if let Some(m) = shown {
            mark_menu_open(ui.ctx());
            if let Some(i) = self.menu_popup(ui.ctx(), &m, rect) {
                self.splice(ui.ctx(), edit_id, m.start, m.end, &m.rows[i].insert);
            }
        }
    }

    /// Takes the composer's place while the agent waits for an answer; the draft is left as it was.
    pub(super) fn question_composer(&mut self, ui: &mut Ui, t: &Thread, lead: &Thread, item: &Item, asked: &[Question], stop_shortcut: bool) {
        let key = egui::Id::new(("answers", &item.id));
        let (mut step, mut chosen): (usize, Vec<Answer>) = ui.data(|d| d.get_temp(key)).unwrap_or_else(|| (0, vec![Default::default(); asked.len()]));
        step = step.min(asked.len() - 1);
        let q = &asked[step];
        let last = step + 1 == asked.len();
        let terminal_focused = self.terminal_focused();
        let idle = !terminal_focused && ui.memory(|m| m.focused().is_none() && m.top_modal_layer().is_none());
        let mut pick = None;
        let mut forward = false;
        if idle {
            const DIGITS: [Key; 9] = [Key::Num1, Key::Num2, Key::Num3, Key::Num4, Key::Num5, Key::Num6, Key::Num7, Key::Num8, Key::Num9];
            ui.input_mut(|i| {
                pick = DIGITS.iter().take(q.options.len()).position(|digit| i.consume_key(egui::Modifiers::NONE, *digit));
                forward = i.consume_key(egui::Modifiers::NONE, Key::Enter);
            });
        }
        let (mut back, mut skip) = (false, false);
        let owner = format!("{}:{step}", item.id);
        let margin = Margin { left: 16, right: 16, top: 6, bottom: 12 };
        Frame::new().fill(p().raised).stroke(Stroke::new(1.0, p().line)).shadow(lift()).corner_radius(14).inner_margin(margin).outer_margin(Margin { bottom: 16, ..Default::default() }).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 0.0;
            ui.add_space(10.0);
            if asked.len() > 1 {
                ui.label(tag(&format!("Question {} of {}", step + 1, asked.len())));
                ui.add_space(4.0);
            }
            ui.add(egui::Label::new(RichText::new(&q.question).font(medium(15.0)).color(p().text)).wrap());
            if q.multi {
                ui.label(RichText::new("Pick any that apply").size(12.0).color(p().faint));
            }
            ui.add_space(8.0);
            let height = (ui.available_height() * 0.5).max(96.0);
            egui::ScrollArea::vertical().id_salt(("options", step)).max_height(height).show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                for (n, (label, note)) in q.options.iter().enumerate() {
                    super::checks::hairline(ui);
                    let on = chosen[step].0.contains(label);
                    let back = ui.painter().add(egui::Shape::Noop);
                    let row = Frame::new().inner_margin(Margin::symmetric(4, 7)).show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal(|ui| {
                            ui.set_min_height(36.0);
                            ui.spacing_mut().item_spacing.x = 12.0;
                            if n < 9 {
                                digit_key(ui, n + 1, on);
                            }
                            ui.vertical(|ui| {
                                ui.spacing_mut().item_spacing.y = 2.0;
                                if note.is_empty() {
                                    ui.add_space(8.0);
                                }
                                ui.add(egui::Label::new(RichText::new(label).font(medium(13.5)).color(p().text)).wrap().selectable(false));
                                if !note.is_empty() {
                                    ui.add(egui::Label::new(RichText::new(note).size(12.0).color(p().faint)).wrap().selectable(false));
                                }
                            });
                        });
                    });
                    let response = ui.interact(row.response.rect, key.with((step, n)), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
                    response.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::Button, true, on, label.as_str()));
                    let lit = ui.ctx().animate_bool_responsive(response.id.with("lit"), on || response.hovered() || response.has_focus());
                    ui.painter().set(back, egui::Shape::rect_filled(response.rect, 8, Color32::TRANSPARENT.lerp_to_gamma(p().soft(), lit)));
                    if on {
                        ui.painter().rect_stroke(response.rect, 8, Stroke::new(1.0, p().faint), egui::StrokeKind::Inside);
                    }
                    if response.has_focus() {
                        ui.painter().rect_stroke(response.rect, 8, Stroke::new(2.0, p().text), egui::StrokeKind::Inside);
                    }
                    if n == 0 {
                        self.hot.insert("question-first", response.rect);
                    }
                    if response.clicked() {
                        pick = Some(n);
                    }
                }
            });
            if let Some((label, _)) = pick.and_then(|n| q.options.get(n)) {
                let (picked, typed) = &mut chosen[step];
                match (picked.contains(label), q.multi) {
                    (true, _) => picked.retain(|l| l != label),
                    (false, true) => picked.push(label.clone()),
                    (false, false) => {
                        *picked = vec![label.clone()];
                        typed.clear();
                    }
                }
            }
            let (picked, typed) = &mut chosen[step];
            super::checks::hairline(ui);
            if !self.desk.found(&owner, typed, &HashMap::new()).is_empty() {
                ui.add_space(8.0);
            }
            let secret = self.desk.secret_row(ui, &owner, key.with(("typed", step)), typed, &mut HashMap::new(), self.escape_text_edit);
            let field = ui.horizontal(|ui| {
                ui.set_min_height(44.0);
                ui.spacing_mut().item_spacing.x = 12.0;
                ui.add_space(4.0);
                ui.add_sized([20.0, 20.0], egui::Label::new(ico(icon::PENCIL_SIMPLE).color(p().faint)));
                ui.add(egui::TextEdit::singleline(typed).id(key.with(("typed", step))).frame(Frame::NONE).hint_text("Or type your own answer").desired_width(f32::INFINITY))
            })
            .inner;
            if field.changed() && !q.multi && !typed.is_empty() {
                picked.clear();
            }
            forward |= field.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
            let ready = !secret && (!picked.is_empty() || !typed.trim().is_empty());
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                ui.set_min_height(32.0);
                let stopping = lead.status == Status::Stopping;
                let stop = if lead.is_side_chat() {
                    let stop = icon_button(ui, icon::STOP, "Stop", false, !stopping).on_hover_text("Stop");
                    self.hot.insert("question-stop", stop.rect);
                    stop
                } else {
                    ui.allocate_response(egui::Vec2::ZERO, Sense::hover())
                };
                self.stop_prompt(lead, &stop, !stopping && stop_shortcut);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let send = ui.add_enabled(ready, primary_button(if last { "Send answer" } else { "Next" }));
                    let send = if secret { send.on_disabled_hover_text(super::drafts::CHOOSE_FIRST) } else { send };
                    self.hot.insert("question-send", send.rect);
                    forward |= send.clicked();
                    skip = ui.add(egui::Button::new(RichText::new("Skip").color(p().muted)).frame_when_inactive(false)).on_hover_text("Tell the agent to decide").clicked();
                    back = step > 0 && ui.button("Back").clicked();
                });
            });
        });
        forward = forward && !self.desk.holds(&owner, &chosen[step].1, &HashMap::new());
        let answered = |(picked, typed): &Answer| !picked.is_empty() || !typed.trim().is_empty();
        if skip {
            self.core.answer(&t.id, &item.id, false);
        } else if back {
            step -= 1;
        } else if forward && answered(&chosen[step]) {
            if !last {
                step += 1;
            } else if chosen.iter().all(answered) {
                let join = |(picked, typed): &Answer| {
                    picked.iter().cloned().chain((!typed.trim().is_empty()).then(|| typed.trim().to_string())).collect::<Vec<_>>()
                };
                self.core.answer_question(&t.id, &item.id, chosen.iter().map(join).collect());
            }
        }
        if pick.is_some() || forward || back {
            ui.ctx().request_repaint();
        }
        ui.data_mut(|d| d.insert_temp(key, (step, chosen)));
    }

    fn footer_actions(&mut self, ui: &mut Ui, t: Option<&Thread>, stop_shortcut: bool, reserved: f32) {
        let has_images = has_images(self.draft_key());
        let has_draft = !self.draft.trim().is_empty() || has_images;
        let held = !self.desk.found(self.draft_owner.as_deref().unwrap_or_default(), &self.draft, &self.pastes).is_empty();
        let can_send = has_draft && !held;
        let (enter_sends, steer_mid_turn) = {
            let st = self.core.lock();
            (st.settings.send_on_enter, st.settings.steer_mid_turn)
        };
        let send_key = if enter_sends { "↵" } else { "⌘↵" };
        let hint;
        if let Some(t) = t.filter(|t| t.busy()) {
            let stopping = t.status == Status::Stopping;
            let label = if stopping { "Stopping…" } else { "Stop" };
            let stop = icon_button(ui, icon::STOP, label, false, !stopping).on_hover_text("Stop").on_disabled_hover_text(label);
            self.stop_prompt(t, &stop, !stopping && stop_shortcut);
            let command = is_leo_command(&self.draft);
            let can_steer = !has_images && !command;
            let steer_first = steer_mid_turn && can_steer;
            if steer_first {
                let now = icon_button(ui, icon::LIGHTNING, "Send now", true, can_send)
                    .on_hover_text("Send now: delivered after the agent's current step")
                    .on_disabled_hover_text(if held { super::drafts::CHOOSE_FIRST } else { "Write a message to send" });
                if !self.send_menu(ui, Some(t), &now, can_send) && now.clicked() {
                    self.steer();
                }
                if has_draft && icon_button(ui, icon::ARROW_UP, "Queue", false, can_send).on_hover_text("Queue for after this turn").clicked() {
                    self.send();
                }
                hint = Some((send_key, "to send now"));
            } else {
                let queue = icon_button(ui, icon::ARROW_UP, "Queue", true, can_send)
                    .on_hover_text("Queue for after this turn")
                    .on_disabled_hover_text(if held { super::drafts::CHOOSE_FIRST } else { "Write a message to queue" });
                if !self.send_menu(ui, Some(t), &queue, can_send) && queue.clicked() {
                    self.send();
                }
                if has_draft && can_steer && icon_button(ui, icon::LIGHTNING, "Send now", false, can_send).on_hover_text("Send now: delivered after the agent's current step").clicked() {
                    self.steer();
                }
                hint = Some(if command { (send_key, "to run") } else { ("↵", "to queue") });
            }
        } else if t.is_some_and(|t| !t.loaded) {
            hint = None;
            icon_button(ui, icon::ARROW_UP, "Send", true, false).on_disabled_hover_text("Loading this thread…");
        } else {
            let pair = t.is_none() && self.second.is_some();
            let label = if pair { "Send to both" } else { "Send" };
            let blocked = pair && self.project_path().is_none_or(|path| self.uncommitted.blocked(&path));
            let why = if held { super::drafts::CHOOSE_FIRST } else if blocked { "Try two isn't ready in this folder" } else { "Write a message to send" };
            let send = icon_button(ui, icon::ARROW_UP, label, true, can_send && !blocked)
                .on_hover_text(label)
                .on_disabled_hover_text(why);
            if !self.send_menu(ui, t, &send, can_send && !blocked) && send.clicked() {
                self.send();
            }
            hint = Some((send_key, "to send"));
        }
        if let Some((key, words)) = hint {
            let room = ui.available_width() - reserved;
            if room >= 44.0 {
                if room >= 140.0 {
                    ui.add_space(4.0);
                    ui.label(RichText::new(words).size(12.0).color(p().faint));
                    ui.add_space(2.0);
                }
                keycap(ui, key);
            }
        }
    }

    fn draft_tools(&mut self, ui: &mut Ui, t: Option<&Thread>, edit_id: egui::Id, preview: &mut bool) {
        let attach = toggle_button(ui, icon::PAPERCLIP, "Attach files or images", "", false);
        if attach.clicked()
            && let Some(paths) = rfd::FileDialog::new().set_title("Attach files or images").pick_files()
        {
            self.attach(ui.ctx(), t, edit_id, paths);
            self.focus_composer = true;
            ui.ctx().request_repaint();
        }
        if t.is_none() && !self.no_project() {
            self.issues_button(ui);
        }
        let (tip, glyph) = if *preview { ("Back to editing", icon::PENCIL_SIMPLE) } else { ("Preview Markdown", icon::EYE) };
        let toggle = ui.add_enabled_ui(!self.draft.is_empty(), |ui| toggle_button(ui, glyph, tip, "", *preview))
            .inner.on_disabled_hover_text("Write something to preview");
        if toggle.clicked() {
            *preview = !*preview;
            self.focus_composer = !*preview;
        }
        let (sep, _) = ui.allocate_exact_size(egui::vec2(5.0, 18.0), Sense::hover());
        ui.painter().vline(sep.center().x, sep.top()..=sep.bottom(), Stroke::new(1.0, p().line));
    }

    fn footer_controls(&mut self, ui: &mut Ui, t: Option<&Thread>) {
        if let Some(t) = t {
            let shown = self.thread_choice(t);
            let mut choice = shown.clone();
            self.pick_for(ui, &mut choice, Approve::Thread(&t.id));
            self.effort_note_ui(ui, draft_id().with(&t.id));
            self.keep_choice(t, &shown, &choice);
            if ui.available_width() >= 48.0 && let Some(cwd) = t.cwd.as_deref().filter(|c| c.contains("/.leo/worktrees/")) {
                let branch = self.core.lock().branch_of(cwd);
                ui.label(ico(icon::GIT_BRANCH).color(p().faint)).on_hover_text("This thread works in its own git worktree");
                ui.add(egui::Label::new(tag(&branch)).truncate());
            }
        } else {
            self.project_picker(ui);
            self.model_menu(ui, Approve::Draft, &Provider::ALL);
            self.effort_note_ui(ui, draft_id().with(self.draft_key().unwrap_or_default()));
            if !self.can_copy() {
                self.second = None;
                self.project_pills(ui, false);
                return;
            }
            let both = self.second.is_some();
            let worktree = self.worktree || both;
            let (mode_icon, mode_label) = if worktree { (icon::GIT_BRANCH, "Separate copy") } else { (icon::FOLDER, "This folder") };
            let mode_resp = ui.add_enabled(
                !both,
                egui::Button::new((
                    ico(mode_icon).size(14.0).color(p().muted),
                    RichText::new(mode_label).color(p().muted),
                    ico(icon::CARET_DOWN).size(12.0).color(p().muted),
                ))
                .frame_when_inactive(false)
                .corner_radius(8),
            );
            mode_resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, !both, format!("Workspace: {mode_label}")));
            let mode_tip = "Choose whether this thread runs in the project folder or its own git worktree";
            mode_resp.clone().on_hover_text(mode_tip).on_disabled_hover_text("Try two always runs each model in its own worktree");
            egui::Popup::menu(&mode_resp)
                .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
                .show(|ui| {
                    menu_list(ui);
                    let lead = |glyph| Some(ico(glyph).size(15.0).color(p().muted).into());
                    if menu_choice(ui, lead(icon::FOLDER), "This folder", "", !self.worktree).on_hover_text("Run directly in the project folder").clicked() {
                        self.pick_copy(false);
                        ui.close();
                    }
                    if menu_choice(ui, lead(icon::GIT_BRANCH), "Separate copy", "", self.worktree).on_hover_text("Run in its own git worktree and branch").clicked() {
                        self.pick_copy(true);
                        ui.close();
                    }
                });
            if let Some(branch) = self.picked_branch().filter(|_| !both) {
                if worktree {
                    self.pill(ui, "issue-branch", icon::GIT_BRANCH, &branch, "This thread works on this branch, in its own worktree");
                }
                return;
            }
            let toggle = toggle_button(ui, icon::COLUMNS, "Try two: ask two models and keep the better answer", "", both);
            self.hot.insert("try-two", toggle.rect);
            if toggle.clicked() {
                (self.second, self.second_picks) = ((!both).then(|| self.default_second()), None);
            }
            self.project_pills(ui, worktree);
        }
    }

    fn project_picker(&mut self, ui: &mut Ui) {
        let own = self.project.clone().unwrap_or_default();
        let (name, mine, projects) = {
            let st = self.core.lock();
            let projects: Vec<(Project, String)> = st.projects.iter().filter(|p| !p.archived).map(|p| (p.clone(), st.full_name(p))).collect();
            (st.project(&own).map_or_else(|| NO_PROJECT.to_string(), |p| st.full_name(p)), st.project(&own).cloned(), projects)
        };
        let short = if name.chars().count() > 22 { name.chars().take(21).chain(['…']).collect() } else { name.clone() };
        let badge = egui::Id::new("project-picker-badge");
        let lead = if mine.is_some() { egui::Atom::custom(badge, egui::Vec2::splat(15.0)) } else { ico(icon::FOLDER_DASHED).size(14.0).color(p().muted).into() };
        let content = (lead, RichText::new(short).color(p().muted), ico(icon::CARET_DOWN).size(12.0).color(p().muted));
        let shown = egui::Button::new(content).frame_when_inactive(false).corner_radius(8).atom_ui(ui);
        if let Some((rect, project)) = shown.rect(badge).zip(mine.as_ref()) {
            self.project_badge(&mut ui.new_child(egui::UiBuilder::new().max_rect(rect)), project, 15.0, Sense::hover());
        }
        let pill = shown.response;
        pill.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, format!("Project: {name}")));
        self.hot.insert("project-picker", pill.rect);
        let pill = pill.on_hover_text(if own.is_empty() { "Works in its own empty folder and always asks first".into() } else { format!("Starts in {name}") });
        let mut picked = None;
        egui::Popup::menu(&pill).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside).show(|ui| {
            menu_list(ui);
            filters::names(ui, pill.id.with("find"), "Search projects", pill.clicked(), |ui, query| {
                for (project, name) in projects.iter().filter(|(_, name)| name.to_lowercase().contains(query)) {
                    let row = menu_row(ui, name, project.id == own, |ui| {
                        self.project_badge(ui, project, 16.0, Sense::hover());
                        filters::words(ui, name);
                    });
                    if row.clicked() {
                        picked = Some(project.id.clone());
                    }
                }
            });
            if !projects.is_empty() {
                ui.separator();
            }
            if menu_choice(ui, Some(ico(icon::FOLDER_DASHED).size(15.0).color(p().muted).into()), NO_PROJECT, "", own.is_empty()).clicked() {
                picked = Some(String::new());
            }
            if picked.is_some() {
                ui.close();
            }
        });
        if let Some(id) = picked {
            self.start_in(id);
        }
    }

    fn project_pills(&mut self, ui: &mut Ui, worktree: bool) {
        let (approvals, prefix) = {
            let st = self.core.lock();
            let project = self.project.as_deref().unwrap_or_default();
            (st.over(project, |o| o.autonomous), st.over(project, |o| o.branch_prefix.clone()).filter(|_| worktree))
        };
        let approvals = approvals.map(|auto| if auto { "Run freely" } else { "Ask first" }.to_string());
        for (name, mark, text, tip) in [
            ("approvals-pill", icon::SHIELD_CHECK, approvals, "Approval mode set in this project's settings"),
            ("branch-pill", icon::GIT_BRANCH, prefix, "Branch prefix set in this project's settings"),
        ] {
            let Some(text) = text else { continue };
            if ui.available_width() < 64.0 {
                break;
            }
            self.pill(ui, name, mark, &text, tip);
        }
    }

    fn pill(&mut self, ui: &mut Ui, name: &'static str, mark: &str, text: &str, tip: &str) {
        let pill = Frame::new()
            .fill(p().tint)
            .corner_radius(8)
            .inner_margin(Margin::symmetric(8, 0))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;
                    ui.add(egui::Label::new(ico(mark).size(12.0).color(p().muted)).selectable(false));
                    ui.add(egui::Label::new(tag(text)).truncate().selectable(false));
                });
            });
        self.hot.insert(name, pill.response.rect);
        pill.response.on_hover_text(tip);
    }

    /// The picker edits the draft's choice, so it borrows those fields and gives them back.
    pub(super) fn pick_for(&mut self, ui: &mut Ui, choice: &mut Choice, approve: Approve) {
        self.pick_from(ui, choice, approve, &Provider::ALL);
    }

    pub(super) fn pick_from(&mut self, ui: &mut Ui, choice: &mut Choice, approve: Approve, allowed: &[Provider]) {
        let swap = |app: &mut Self, choice: &mut Choice| {
            std::mem::swap(&mut app.provider, &mut choice.0);
            std::mem::swap(&mut app.model, &mut choice.1);
            std::mem::swap(&mut app.effort, &mut choice.2);
        };
        swap(self, choice);
        self.model_menu(ui, approve, allowed);
        swap(self, choice);
    }

    pub(super) fn thread_choice(&self, t: &Thread) -> Choice {
        match &self.effort_pick {
            Some((thread, choice, _)) if *thread == t.id => choice.clone(),
            _ => shown_choice(&self.core.lock(), t),
        }
    }

    pub(super) fn keep_choice(&mut self, t: &Thread, shown: &Choice, choice: &Choice) {
        if choice != shown {
            self.effort_pick.take_if(|(thread, ..)| *thread == t.id);
            self.apply_choice(t, choice);
        }
    }

    pub(super) fn think(&mut self, ctx: &egui::Context, edit_id: egui::Id, busy: bool, ultracode: bool, choice: &Choice) -> Option<Choice> {
        let more = self.keys.consume(ctx, Action::ThinkMore);
        if !more && !self.keys.consume(ctx, Action::ThinkLess) {
            return None;
        }
        if choice.1 == AUTO || busy || ultracode {
            let note = if choice.1 == AUTO { "Auto picks this" } else if busy { "Change this after the current turn" } else { "Ultracode is on. Pick a level to leave it" };
            self.effort_note = Some((edit_id, note, Instant::now()));
            return None;
        }
        let efforts = self.core.lock().efforts(choice.0, &choice.1);
        let at = efforts.iter().position(|effort| *effort == choice.2)?;
        let next = efforts.get(if more { at + 1 } else { at.checked_sub(1)? })?;
        Some((choice.0, choice.1.clone(), next.clone()))
    }

    pub(super) fn pick_effort(&mut self, t: Option<&Thread>, next: Choice, choice: &mut Choice) {
        if let Some(t) = t {
            if self.effort_pick.as_ref().is_some_and(|(thread, ..)| *thread != t.id) {
                self.settle_effort();
            }
            self.effort_pick = Some((t.id.clone(), next.clone(), Instant::now()));
        }
        *choice = next;
    }

    pub(super) fn tick_effort(&mut self, ctx: &egui::Context) {
        let Some((_, _, at)) = &self.effort_pick else { return };
        match EFFORT_SETTLES.checked_sub(at.elapsed()) {
            Some(left) if !left.is_zero() => ctx.request_repaint_after(left),
            _ => self.settle_effort(),
        }
    }

    pub(super) fn settle_effort(&mut self) {
        let Some((thread, choice, _)) = self.effort_pick.take() else { return };
        let listed = self.core.lock().thread(&thread).map(Thread::list_entry);
        if let Some(t) = listed {
            self.apply_choice(&t, &choice);
        }
    }

    pub(super) fn effort_note_ui(&mut self, ui: &Ui, edit_id: egui::Id) {
        let Some((_, note, at)) = self.effort_note.filter(|(owner, ..)| *owner == edit_id) else { return };
        let Some(left) = EFFORT_NOTE.checked_sub(at.elapsed()).filter(|left| !left.is_zero()) else {
            self.effort_note = None;
            return;
        };
        ui.ctx().request_repaint_after(left);
        let Some(chip) = self.hot.get("model-chip") else { return };
        egui::Area::new(edit_id.with("effort-note"))
            .order(egui::Order::Foreground)
            .pivot(egui::Align2::LEFT_BOTTOM)
            .fixed_pos(chip.left_top() - egui::vec2(0.0, 6.0))
            .constrain_to(ui.ctx().content_rect().shrink(8.0))
            .interactable(false)
            .fade_in(false)
            .show(ui.ctx(), |ui| {
                Frame::popup(ui.style()).inner_margin(Margin::symmetric(12, 7)).show(ui, |ui| {
                    ui.add(egui::Label::new(RichText::new(note).size(13.0).color(p().muted)).extend());
                });
            });
    }

    pub(super) fn apply_choice(&self, t: &Thread, choice: &Choice) -> bool {
        let (shown, unset) = {
            let st = self.core.lock();
            let t = st.thread(&t.id).unwrap_or(t);
            (shown_choice(&st, t), t.effort.is_none())
        };
        if *choice == shown || (choice.1 == AUTO && shown.1 == AUTO) {
            return true;
        }
        // An untouched effort stays the provider's default rather than becoming the "high" shown for it.
        let keep = unset && choice.2 == shown.2;
        self.core.set_model(&t.id, choice.0, &choice.1, (!keep).then_some(choice.2.as_str()))
    }

    pub(super) fn default_second(&self) -> (Provider, String, String) {
        let st = self.core.lock();
        let pick = |provider: Provider, fits: &dyn Fn(&str) -> bool| {
            let listed: Vec<String> = match provider {
                Provider::Claude => CLAUDE_MODELS.iter().map(|m| m.0.into()).collect(),
                Provider::Codex => st.codex_models.iter().map(|m| m.0.clone()).collect(),
                Provider::Copilot => crate::copilot::models(&st).into_iter().map(|m| m.0).collect(),
                Provider::Agy if st.agy_models.is_empty() => AGY_MODELS.iter().map(|m| m.0.into()).collect(),
                Provider::Agy => st.agy_models.iter().map(|m| m.0.clone()).collect(),
            };
            std::iter::once(st.settings.prefs(provider).model.clone()).chain(listed).find(|m| !m.is_empty() && *m != self.model && !st.settings.left_out(provider, m) && fits(m))
        };
        let maker = crate::core::model_maker;
        let other_family = |m: &str| maker(m).is_some() && maker(m) != maker(&self.model);
        let same = (self.provider == Provider::Copilot).then(|| pick(Provider::Copilot, &other_family)).flatten();
        let (provider, model) = same.map_or_else(
            || {
                let provider = Provider::ALL.into_iter().find(|&p| p != self.provider && st.settings.prefs(p).enabled).unwrap_or(self.provider);
                (provider, pick(provider, &|_| true).unwrap_or_else(|| "default".into()))
            },
            |model| (Provider::Copilot, model),
        );
        let saved = &st.settings.prefs(provider).effort;
        let effort = st.fit_effort(provider, &model, if saved.is_empty() { &self.effort } else { saved });
        (provider, model, effort)
    }

    fn second_row(&mut self, ui: &mut Ui) {
        let Some(mut second) = self.second.take() else { return };
        ui.horizontal(|ui| {
            ui.label(tag("and"));
            let mut swap = |app: &mut Self| {
                std::mem::swap(&mut app.provider, &mut second.0);
                std::mem::swap(&mut app.model, &mut second.1);
                std::mem::swap(&mut app.effort, &mut second.2);
            };
            swap(self);
            ui.push_id("second-model", |ui| self.model_menu(ui, Approve::Second, &Provider::ALL));
            swap(self);
        });
        self.second = Some(second);
        let project = self.project_path();
        if let Some(warning) = project.and_then(|path| self.uncommitted.warning(ui.ctx(), &path)) {
            ui.add(egui::Label::new(RichText::new(warning).size(12.0).color(p().muted)).wrap());
        }
    }

    /// Stop on a lead with busy workers asks first: stop everything, or only this thread.
    fn stop_prompt(&self, t: &Thread, stop: &egui::Response, shortcut: bool) {
        let workers = |core: &Core| {
            let st = core.lock();
            st.descendants(&t.id).iter().filter(|id| st.thread(id).is_some_and(|w| w.busy())).count()
        };
        let open = (stop.clicked() || shortcut).then(|| workers(&self.core) > 0);
        if open == Some(false) {
            self.core.stop(&t.id);
        }
        let popup = egui::Popup::from_response(stop)
            .open_memory(open.filter(|open| *open).map(egui::SetOpenCommand::Bool))
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside);
        let id = popup.get_id();
        popup.show(|ui| {
            let count = workers(&self.core);
            ui.label(format!("Stop {count} worker{} too?", if count == 1 { "" } else { "s" }));
            ui.horizontal(|ui| {
                let all = ui.add(primary_button("Stop all"));
                if open == Some(true) {
                    all.request_focus();
                }
                if all.clicked() {
                    self.core.stop(&t.id);
                    egui::Popup::close_id(ui.ctx(), id);
                }
                if ui.button("Only this thread").clicked() {
                    self.core.stop_only(&t.id);
                    egui::Popup::close_id(ui.ctx(), id);
                }
                if ui.button("Cancel").clicked() {
                    egui::Popup::close_id(ui.ctx(), id);
                }
            });
        });
    }

    /// An idle lead whose workers all finished after its last word offers to carry on.
    fn continue_chip(&self, ui: &mut Ui, t: &Thread) {
        let dismissed = ui.make_persistent_id(("dismissed-continue", &t.id));
        // shortcut: item order cannot say if a worker finished after the lead's last item, so a trailing Child or Tool row stands in.
        let waiting = matches!(t.last_own_item().map(|i| &i.kind), Some(Kind::Child { .. } | Kind::Tool));
        if t.status != Status::Idle || !waiting || ui.data(|d| d.get_temp::<u64>(dismissed)) == Some(t.turn) {
            return;
        }
        let workers: Vec<_> = self.core.lock().children(&t.id).map(|c| (face(c), c.provider, c.status == Status::Failed, c.busy())).collect();
        if workers.is_empty() || workers.iter().any(|w| w.3) {
            return;
        }
        let failed = workers.iter().filter(|w| w.2).count();
        card(p().tint).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_wrapped(|ui| {
                let visible = if ui.available_width() < 420.0 { 1 } else { 5 };
                for (face, provider, ..) in workers.iter().take(visible) {
                    agent_mark(ui, face, *provider, None);
                }
                ui.add_space(4.0);
                let done = if workers.len() == 1 { "Worker finished".to_string() } else { format!("{} workers finished", workers.len()) };
                ui.label(RichText::new(done).color(p().text));
                if failed > 0 {
                    ui.label(RichText::new(format!("{failed} failed")).color(p().bad));
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if close_button(ui, "Dismiss", false, 24.0).clicked() {
                        ui.data_mut(|d| d.insert_temp(dismissed, t.turn));
                    }
                    if ui.add(primary_button("Continue")).clicked() {
                        self.core.send(&t.id, "Your workers have finished. Check their results with leo.status, then continue the task.");
                    }
                });
            });
        });
    }

    /// The agent's plan pinned above the composer: one line, a click shows every step.
    fn plan_row(&mut self, ui: &mut Ui, t: &Thread) {
        let Some((done, total)) = t.harness.progress().filter(|_| crate::core::opinion::plan_offer(t).is_none()) else { return };
        let plan = &t.harness.plan;
        let current = plan.iter().find(|s| s.status == StepStatus::Active).or_else(|| plan.iter().find(|s| s.status != StepStatus::Done));
        let line = format!("Plan {done}/{total}{}", current.map(|s| format!(" · {}", s.text)).unwrap_or_default());
        let key = format!("plan:{}", t.id);
        let disc_id = ui.id().with(&key);
        let open = self.expanded.contains(&key);
        let openness = disclosure_openness(ui.ctx(), disc_id, open);
        let mut clicked = false;
        card(p().tint).show(ui, |ui| {
            ui.set_width(ui.available_width());
            let row = ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                let (caret_rect, _) = ui.allocate_exact_size(egui::vec2(14.0, 14.0), Sense::hover());
                disclosure_caret(ui, caret_rect, openness, p().muted, 12.0);
                ui.add(egui::Label::new(RichText::new(line).color(p().muted)).truncate());
            });
            // The row is the top click target, so its labels never take the click.
            clicked = row.response.interact(Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand).clicked();
            disclosure_body(ui, disc_id, open, |ui| {
                egui::ScrollArea::vertical().id_salt(("plan", &t.id)).max_height(160.0).min_scrolled_height(0.0).show(ui, |ui| {
                    for step in plan {
                        let (glyph, color) = match step.status {
                            StepStatus::Done => (icon::CHECK, p().muted),
                            StepStatus::Active => (icon::ARROW_RIGHT, if t.busy() { p().running } else { p().text }),
                            StepStatus::Pending => (icon::CIRCLE, p().text),
                        };
                        ui.horizontal_top(|ui| {
                            ui.spacing_mut().item_spacing.x = 6.0;
                            ui.label(ico(glyph).color(color));
                            ui.add(egui::Label::new(RichText::new(&step.text).color(color)).wrap());
                        });
                    }
                });
            });
        });
        self.toggle_expanded(&key, clicked);
    }

    /// Up in an empty composer recalls earlier prompts of this thread, Down goes forward.
    fn prompt_history(&mut self, ui: &mut Ui, t: &Thread, edit_id: egui::Id) {
        let (at, back) = recall(ui, t, &expand_pastes(&self.draft, &self.pastes));
        let press = |key| {
            ui.input_mut(|i| {
                let shifted = i.events.iter().any(|event| matches!(event, egui::Event::Key { key: k, pressed: true, modifiers, .. } if *k == key && modifiers.shift));
                !shifted && i.consume_key(egui::Modifiers::NONE, key)
            })
        };
        let next = if (back > 0 || self.draft.is_empty()) && press(Key::ArrowUp) {
            back + 1
        } else if back > 0 && press(Key::ArrowDown) {
            back - 1
        } else {
            return;
        };
        let text = if next == 0 { Some(String::new()) } else { past_prompt(t, next).map(str::to_owned) };
        let Some(text) = text else { return };
        self.draft = fold_data(&text, &mut self.pastes);
        ui.data_mut(|d| d.insert_temp(at, next));
        cursor_to_end(ui.ctx(), edit_id, &self.draft);
    }

    /// Stopping a turn must not strand what was queued behind it: it goes back into the composer, in order.
    fn restore_stopped_queue(&mut self, t: &Thread) {
        // The draft can still be the previous thread's for the frame in which the selection changed.
        let owns_draft = self.draft_owner.as_deref() == Some(t.id.as_str());
        if !owns_draft || t.parent.is_some() || t.status != Status::Idle || !t.last_turn_stopped {
            return;
        }
        let mut texts = Vec::new();
        for text in &t.queue {
            let Some((text, images)) = self.core.unqueue(&t.id, 0, text, t.queue_images.get(texts.len()).map_or(&[][..], Vec::as_slice)) else { break };
            for path in images {
                add_image(&t.id, PathBuf::from(path));
            }
            texts.push(fold_data(&text, &mut self.pastes));
        }
        if texts.is_empty() {
            return;
        }
        texts.push(std::mem::take(&mut self.draft));
        texts.retain(|text| !text.trim().is_empty());
        self.draft = texts.join("\n");
        self.caret_at_end = true;
    }

    pub(super) fn back_to_draft(&mut self, thread: &str, text: &str, images: Vec<String>) {
        let text = fold_data(text, &mut self.pastes);
        self.draft = if self.draft.trim().is_empty() { text } else { format!("{text}\n{}", self.draft) };
        for path in images.into_iter().map(PathBuf::from) {
            add_image(thread, path);
        }
        (self.focus_composer, self.caret_at_end) = (true, true);
    }

    fn queued_messages(&mut self, ui: &mut Ui, t: &Thread, height: f32) {
        let leave_scope = ui.id().with(("queued-leaving", &t.id));
        let draw_ghost = |ui: &mut Ui, text: &String| {
            ui.add(egui::Label::new(RichText::new(crate::github::shown(text).lines().next().unwrap_or_default()).color(p().faint)).truncate());
        };
        ui.horizontal(|ui| {
            ui.set_min_height(28.0);
            ui.label(RichText::new(format!("Queued · {}", t.queue.len())).font(medium(12.0)).color(p().muted));
            if t.busy() {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.label(RichText::new("Sends when this turn ends").size(12.0).color(p().faint));
                });
            }
        });
        egui::ScrollArea::vertical().id_salt(("queued", &t.id)).max_height(height).min_scrolled_height(0.0).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            for (index, text) in t.queue.iter().enumerate() {
                draw_leaving::<String>(ui, leave_scope, index, draw_ghost);
                let row_resp = ui.push_id((t.turn, index), |ui| {
                    let images = t.queue_images.get(index).map_or(&[][..], Vec::as_slice);
                    let blocked = self.core.queued_send_blocked(t, text, images);
                    let mut removed = false;
                    super::checks::hairline(ui);
                    let size = egui::vec2(ui.available_width(), 42.0);
                    ui.allocate_ui_with_layout(size, Layout::right_to_left(Align::Center), |ui| {
                        ui.set_min_size(size);
                        ui.spacing_mut().item_spacing.x = 10.0;
                        let button = queue_button;
                        let glyph = |g: &str| egui::Button::new(ico(g).color(p().faint));
                        if close_button(ui, "Remove from the queue", true, 24.0).clicked() {
                            removed = true;
                        }
                        if button(ui, glyph(icon::PENCIL_SIMPLE), "Edit in the composer", None)
                            && let Some((text, images)) = self.core.unqueue(&t.id, index, text, images)
                        {
                            self.back_to_draft(&t.id, &text, images);
                        }
                        let send = egui::Button::new((ico(icon::ARROW_UP).color(p().muted), RichText::new("Send now").size(13.0).color(p().muted)));
                        if button(ui, send, "Send now", blocked)
                            && let Err(Some(why)) = self.core.send_queued_now(&t.id, index, text)
                        {
                            self.toast_as(Tone::Warn, why);
                        }
                        if index > 0 && button(ui, glyph(icon::ARROW_LINE_UP), "Move up", None) {
                            self.core.queue_up(&t.id, index, text, images);
                        }
                        if !images.is_empty() {
                            let count = images.len();
                            ui.label(RichText::new(format!("{count} image{}", if count == 1 { "" } else { "s" })).size(12.0).color(p().faint));
                        }
                        ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                            let shown = crate::github::shown(text);
                            ui.add(egui::Label::new(RichText::new(shown.replace('\n', " ")).color(p().text)).truncate()).on_hover_text(shown.chars().take(600).collect::<String>());
                        });
                    });
                    removed
                });
                if row_resp.inner {
                    let images = t.queue_images.get(index).map_or(&[][..], Vec::as_slice);
                    mark_leaving(ui.ctx(), leave_scope, index, text.clone(), row_resp.response.rect.height());
                    self.core.unqueue(&t.id, index, text, images);
                }
            }
            draw_leaving_after::<String>(ui, leave_scope, t.queue.len(), draw_ghost);
            if !t.queue.is_empty() {
                super::checks::hairline(ui);
            }
        });
    }

    fn mend(&self, t: &Thread, notice: &Item) -> Option<Mend> {
        let missing = crate::core::provider_missing(&notice.text);
        let moved = t.items.iter().rev().take_while(|i| !std::ptr::eq(*i, notice)).any(|i| super::thread::model_switch_notice(&i.text));
        if moved || !missing && !crate::core::signed_out(&notice.text) {
            return None;
        }
        if self.sign_in.back.contains(&(t.id.clone(), t.turn)) {
            return Some(Mend::In { waits: t.provider == Provider::Codex && self.core.codex_stale() });
        }
        let open = self.terminal_cmd.is_some() || !self.auth_shells.is_empty();
        if let Some((_, install)) = self.sign_in.job.filter(|(provider, _)| *provider == t.provider) {
            return Some(if open { Mend::Running { install } } else { Mend::Checking });
        }
        if missing && !self.provider_found(t.provider).is_some_and(|info| info.installed) {
            return Some(Mend::Missing { other: open });
        }
        Some(Mend::Out { other: open, half: self.sign_in.half == Some(t.provider) })
    }

    fn start_mending(&mut self, provider: Provider, install: bool) {
        if install {
            self.start_provider_install(provider);
        } else {
            let path = self.core.lock().settings.prefs(provider).path.clone();
            let binary = self.provider_found(provider).and_then(|info| info.binary);
            self.start_provider_sign_in(provider, binary.as_deref(), &path);
        }
        if let Some(command) = &mut self.terminal_cmd {
            command.push_str(if install { " && exit 0" } else { "; exit 0" });
            (self.sign_in.job, self.sign_in.seen, self.sign_in.half) = (Some((provider, install)), false, None);
        }
    }

    pub(super) fn follow_sign_in(&mut self) {
        let Some((provider, install)) = self.sign_in.job.filter(|_| self.terminal_cmd.is_none()) else { return };
        if !self.auth_shells.is_empty() {
            self.sign_in.seen = true;
            return;
        }
        if !self.sign_in.seen {
            self.sign_in.job = None;
            return;
        }
        let Some(info) = self.provider_found(provider) else { return };
        self.sign_in.job = None;
        if info.signed_in {
            let st = self.core.lock();
            self.sign_in.back.extend(st.threads.iter().filter(|t| t.provider == provider && t.status == Status::Failed).map(|t| (t.id.clone(), t.turn)));
            drop(st);
            self.core.signed_back_in(provider);
        } else if !install {
            self.sign_in.half = Some(provider);
        }
    }

    fn failure_banner(&mut self, ui: &mut Ui, t: &Thread, height: f32) {
        let Some(notice) = shown_failure(ui, t) else { return };
        let dismiss = dismissed_failure(t);
        let spent = crate::core::usage_spent(&notice.text);
        let mend = if spent { None } else { self.mend(t, notice) };
        let mut act = None;
        let (title, detail) = if spent {
            let detail = t.resume_at.map_or_else(|| notice.text.clone(), |at| {
                let wait = at.saturating_sub(crate::core::unix_now());
                ui.ctx().request_repaint_after(Duration::from_secs(60));
                if wait > 0 {
                    format!("resumes by itself at {}, in {}", crate::core::clock(at).replace(' ', ""), super::limits::countdown(wait))
                } else {
                    "resumes by itself shortly".into()
                }
            });
            (format!("{} is out of usage", super::limits::plan_name(t.provider)), detail)
        } else if let Some(mend) = mend {
            let name = t.provider.spoken();
            match mend {
                Mend::Out { half, .. } => (format!("{name} is signed out"), if half { "Sign-in did not finish" } else { "" }.into()),
                Mend::Missing { .. } => (format!("{name} is not installed"), String::new()),
                Mend::Running { install: true } => (format!("Installing {name}"), String::new()),
                Mend::Running { install: false } => (format!("{name} is signed out"), "Finish signing in below".into()),
                Mend::Checking => ("Checking…".into(), String::new()),
                Mend::In { .. } => (format!("{name} is signed in"), String::new()),
            }
        } else {
            let (title, detail) = failure_copy(&notice.text);
            (title.into(), detail.into())
        };
        card(p().raised).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_top(|ui| {
                let (glyph, color) = match mend {
                    Some(Mend::In { .. }) => (icon::CHECK_CIRCLE, p().good),
                    _ if spent => (icon::CLOCK, p().warn),
                    _ if notice.text.contains("closed during this turn") => (icon::CLOCK, p().muted),
                    _ => (icon::WARNING_CIRCLE, p().bad),
                };
                if mend.is_some_and(|m| !matches!(m, Mend::In { .. })) {
                    ui.add(provider_logo(t.provider, 16.0));
                } else {
                    ui.label(ico(glyph).color(color));
                }
                egui::ScrollArea::vertical().id_salt(("failure-text", &t.id, t.turn)).max_height(height).min_scrolled_height(0.0).show(
                    ui,
                    |ui| {
                        let mut copy = egui::text::LayoutJob::default();
                        let middle = |font, color| egui::TextFormat { valign: Align::Center, ..egui::TextFormat::simple(font, color) };
                        copy.append(&title, 0.0, middle(medium(14.0), p().text));
                        copy.append("  ", 0.0, middle(writing(13.0), p().muted));
                        copy.append(&detail, 0.0, middle(writing(13.0), p().muted));
                        ui.add(egui::Label::new(copy).wrap());
                    },
                );
            });
            let (settings, codex_models, agy_models) = {
                let st = self.core.lock();
                (st.settings.clone(), st.codex_models.clone(), st.agy_models.clone())
            };
            let next_provider = settings.fallback_providers(t.provider, &t.tried_providers).into_iter().next();
            let other = next_provider.map(|p| {
                let prefs = settings.prefs(p);
                let (fallback_model, fallback_effort) = match p {
                    Provider::Claude => ("claude-sonnet-5-6", Some("medium")),
                    Provider::Codex => (codex_models.first().map(|(id, _)| id.as_str()).unwrap_or("default"), None),
                    Provider::Copilot => ("copilot:auto", None),
                    Provider::Agy => (agy_models.first().map(|(id, _)| id.as_str()).unwrap_or("gemini-helium"), Some("medium")),
                };
                (p, super::limits::plan_name(p), prefs.model.clone(), prefs.effort.clone(), fallback_model, fallback_effort)
            });
            let request = crate::core::unfinished_request(t);
            let retry = || {
                if let Some((text, attached)) = &request {
                    self.core.send_with(&t.id, text, attached.iter().map(PathBuf::from).collect());
                }
            };
            ui.horizontal(|ui| {
                ui.with_layout(Layout::right_to_left(Align::Min), |ui| {
                    let other = other.filter(|_| spent);
                    let switches = other.is_some();
                    let more = toggle_button(ui, icon::DOTS_THREE, "More actions", "", false);
                    egui::Popup::menu(&more).show(|ui| {
                        menu_list(ui);
                        if switches && request.is_some() && menu_item(ui, icon::ARROW_CLOCKWISE, "Retry", "", p().text).clicked() {
                            retry();
                        }
                        if menu_item(ui, icon::COPY, "Copy error", "", p().text).clicked() {
                            ui.ctx().copy_text(notice.text.clone());
                        }
                    });
                    ui.with_layout(Layout::left_to_right(Align::Center).with_main_wrap(true), |ui| {
                        if let Some((provider, name, model, effort, fallback_model, fallback_effort)) = other
                            && ui.add(primary_button(&format!("Continue with {name}")).logo(provider).wrap()).clicked()
                        {
                            let model = if model.is_empty() { fallback_model } else { model.as_str() };
                            let effort = if effort.is_empty() { fallback_effort } else { Some(effort.as_str()) };
                            self.core.switch_provider(&t.id, provider, model, effort);
                        }
                        if let Some(mend) = mend {
                            act = mend_buttons(ui, mend, t.provider, request.is_some());
                        } else if !switches && request.is_some() && ui.add(primary_button("Retry")).clicked() {
                            retry();
                        }
                        if t.resume_at.is_some() && ui.button("Cancel resume").on_hover_text("Do not send again after the reset").clicked() {
                            self.core.cancel_resume(&t.id);
                        }
                        if !matches!(mend, Some(Mend::Checking)) && ui.add(egui::Button::new("Dismiss").frame_when_inactive(false)).clicked() {
                            ui.data_mut(|d| d.insert_temp(dismiss, t.turn));
                            ui.ctx().request_repaint();
                        }
                    });
                });
            });
        });
        match act {
            Some(MendAct::Start { install }) => self.start_mending(t.provider, install),
            Some(MendAct::Stop) => {
                self.sign_in.job = None;
                self.stop_sign_in();
            }
            Some(MendAct::Retry) => {
                self.sign_in.half = None;
                if let Some((text, attached)) = crate::core::unfinished_request(t) {
                    self.core.send_with(&t.id, &text, attached.iter().map(PathBuf::from).collect());
                }
            }
            None => {}
        }
    }
}

#[derive(Default)]
pub(super) struct SignIn {
    job: Option<(Provider, bool)>,
    seen: bool,
    half: Option<Provider>,
    back: HashSet<(String, u64)>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Mend {
    Out { other: bool, half: bool },
    Missing { other: bool },
    Running { install: bool },
    Checking,
    In { waits: bool },
}

enum MendAct {
    Start { install: bool },
    Stop,
    Retry,
}

fn mend_buttons(ui: &mut Ui, mend: Mend, provider: Provider, can_retry: bool) -> Option<MendAct> {
    let mut act = None;
    let mut retry = |ui: &mut Ui, primary: bool, enabled: bool| {
        if !can_retry {
            return;
        }
        let button = if primary { primary_button("Retry") } else { secondary_button("Retry") };
        if ui.add_enabled(enabled, button).on_disabled_hover_text("Waits until Codex is idle").clicked() {
            act = Some(MendAct::Retry);
        }
    };
    match mend {
        Mend::Out { other, .. } => {
            let sign = ui.add_enabled(!other, primary_button("Sign in"))
                .on_hover_text("Runs its own sign-in in the terminal")
                .on_disabled_hover_text("Finish the one in the terminal first");
            retry(ui, false, true);
            if sign.clicked() {
                act = Some(MendAct::Start { install: false });
            }
        }
        Mend::Missing { other } => {
            let install = ui.add_enabled(!other, primary_button("Install"))
                .on_hover_text(format!("Runs in the terminal: {}", super::settings::install_command(provider)))
                .on_disabled_hover_text("Finish the one in the terminal first");
            retry(ui, false, true);
            if install.clicked() {
                act = Some(MendAct::Start { install: true });
            }
        }
        Mend::Running { .. } => {
            if ui.add(secondary_button("Stop")).on_hover_text("Stop and close the terminal").clicked() {
                act = Some(MendAct::Stop);
            }
        }
        Mend::Checking => {
            ui.add_enabled(false, secondary_button("Sign in"));
            if can_retry {
                ui.add_enabled(false, secondary_button("Retry"));
            }
        }
        Mend::In { waits } => retry(ui, true, !waits),
    }
    act
}

pub(super) fn open_in_preview(path: &Path) {
    let path = path.to_owned();
    std::thread::spawn(move || { let _ = std::process::Command::new("open").args(["-a", "Preview"]).arg(path).status(); });
}

fn image_preview(ui: &mut Ui, id: egui::Id, name: &str, path: &Path, texture: Option<egui::load::SizedTexture>, loading: bool, may_draw: bool) -> bool {
    let mut draw = false;
    if ui.data(|d| d.get_temp::<bool>(id)).unwrap_or(false) {
        let modal = egui::Modal::new(id).show(ui.ctx(), |ui| {
            if let Some(source) = texture {
                let max = ui.ctx().content_rect().size() * 0.8;
                ui.add(egui::Image::from_texture(source).max_size(max));
            } else if loading {
                let max = ui.ctx().content_rect().size() * 0.8;
                let width = max.x.min(max.y * 1.6).min(640.0);
                Skeleton::new(ui, id.with("image-loading")).block(ui, width, width / 1.6, 8.0);
            } else {
                ui.label("Preview unavailable");
            }
            ui.horizontal(|ui| {
                ui.label(name);
                if may_draw && texture.is_some() && ui.button("Draw").clicked() {
                    draw = true;
                    ui.close();
                }
                if cfg!(target_os = "macos") && ui.button("Open in Preview").clicked() {
                    open_in_preview(path);
                }
                if ui.button("Close").clicked() {
                    ui.close();
                }
            });
        });
        if modal.should_close() {
            ui.data_mut(|d| d.remove::<bool>(id));
        }
    }
    linger(ui.ctx(), id);
    draw
}

fn dismissed_failure(t: &Thread) -> egui::Id {
    egui::Id::new(("dismissed-failure", &t.id))
}

fn failure_copy(text: &str) -> (&str, &str) {
    let low = text.to_ascii_lowercase();
    if let Some((_, next)) = text.split_once("closed during this turn. ") {
        ("Leo closed while this was working", next)
    } else if ["stream ended", "disconnect", "connection closed", "connection failed", "stopped during this turn", "exited unexpectedly"]
        .iter().any(|phrase| low.contains(phrase))
    {
        ("The reply was cut off", "the connection closed before it finished")
    } else {
        ("The request failed", text)
    }
}

pub(super) fn shown_failure<'a>(ui: &Ui, t: &'a Thread) -> Option<&'a Item> {
    if t.status != Status::Failed || ui.data(|d| d.get_temp::<u64>(dismissed_failure(t))) == Some(t.turn) {
        return None;
    }
    failure_notice(t)
}

pub(super) fn failure_notice(t: &Thread) -> Option<&Item> {
    t.items.iter().rev().find(|item| item.kind == Kind::Notice && item.peer.is_none() && !super::thread::model_switch_notice(&item.text) && !super::thread::resume_notice(item))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn try_two_offers_a_copilot_model_from_another_family() {
        let dir = crate::core::tests::TestDir::new();
        let store = crate::store::Store::open(dir.0.clone());
        let lock = store.lock().unwrap();
        let mut app = App::new(Core::new(store, || {}), lock, Default::default());
        let models = ["copilot:auto", "copilot:claude-opus-5", "copilot:claude-sonnet-5", "copilot:gpt-5.5", "copilot:gemini-3-pro"];
        app.core.update(|st| {
            let mut account = crate::copilot::tests::spent_but_paid();
            account.models = models.map(|m| (m.to_string(), m.to_string())).to_vec();
            st.copilot = Some(account);
            st.settings.copilot.model = "copilot:claude-opus-5".into();
        });
        app.provider = Provider::Copilot;
        for (first, second) in [
            ("copilot:claude-opus-5", "copilot:gpt-5.5"),
            ("copilot:claude-sonnet-5", "copilot:gpt-5.5"),
            ("copilot:gpt-5.5", "copilot:claude-opus-5"),
            ("copilot:auto", "copilot:claude-opus-5"),
        ] {
            app.model = first.into();
            let (provider, model, _) = app.default_second();
            assert_eq!((provider, model.as_str()), (Provider::Copilot, second), "{first}");
        }
        app.core.update(|st| st.copilot = None);
        app.model = "copilot:claude-opus-5".into();
        assert_ne!(app.default_second().0, Provider::Copilot);
        app.provider = Provider::Claude;
        app.model = "claude-opus-5-6".into();
        assert_ne!(app.default_second().0, Provider::Claude);
    }

    #[test]
    fn a_failure_banner_is_only_as_tall_as_its_words_and_buttons() {
        let dir = crate::core::tests::TestDir::new();
        let store = crate::store::Store::open(dir.0.clone());
        let lock = store.lock().unwrap();
        let mut app = App::new(Core::new(store, || {}), lock, Default::default());
        let project = app.core.open_project(dir.0.to_str().unwrap());
        let id = app.core.new_thread(&project, Provider::Claude, "claude-opus-5-6", None);
        app.core.edit(&id, |t| {
            t.items.push(Item::new(Kind::User, "Add the tests."));
            t.items.push(Item::new(Kind::Notice, "You've hit your usage limit"));
            (t.status, t.resume_at) = (Status::Failed, Some(crate::core::unix_now() + 3600));
        });
        app.core.ensure_loaded(&id);
        let thread = app.core.lock().thread(&id).unwrap().clone();
        let ctx = egui::Context::default();
        crate::theme::install(&ctx);
        for width in [360.0, 900.0] {
            let mut height = 0.0;
            for _ in 0..3 {
                let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(width, 900.0));
                let _ = ctx.run_ui(egui::RawInput { screen_rect: Some(screen), ..Default::default() }, |ui| {
                    app.failure_banner(ui, &thread, 200.0);
                    height = ui.min_rect().height();
                });
            }
            assert!((30.0..180.0).contains(&height), "{width}: {height}");
        }
    }

    #[test]
    fn a_signed_out_agent_is_fixed_from_the_failed_thread() {
        let dir = crate::core::tests::TestDir::new();
        let store = crate::store::Store::open(dir.0.clone());
        let lock = store.lock().unwrap();
        let mut app = App::new(Core::new(store, || {}), lock, Default::default());
        let project = app.core.open_project(dir.0.to_str().unwrap());
        let failed = |app: &App, provider: Provider, why: &str| {
            let id = app.core.new_thread(&project, provider, "default", None);
            app.core.edit(&id, |t| {
                t.items.extend([Item::new(Kind::User, "Add the tests."), Item::new(Kind::Notice, why)]);
                (t.status, t.turn) = (Status::Failed, 1);
            });
            id
        };
        let mend = |app: &App, id: &str| {
            let t = app.core.lock().thread(id).unwrap().clone();
            app.mend(&t, t.items.last().unwrap())
        };
        for (provider, why) in [
            (Provider::Claude, "Claude is signed out. Sign in from Settings, then send again: API Error: 401"),
            (Provider::Codex, "unexpected status 401 Unauthorized"),
            (Provider::Agy, "Antigravity is not signed in. Run `agy` in a terminal and sign in, then send again"),
            (Provider::Copilot, "Copilot is signed out. Run copilot login on this Mac."),
        ] {
            let id = failed(&app, provider, why);
            assert_eq!(mend(&app, &id), Some(Mend::Out { other: false, half: false }), "{why}");
        }
        for why in ["API Error: 500 broke", "connection failed: login page", "You've hit your usage limit"] {
            let id = failed(&app, Provider::Claude, why);
            assert_eq!(mend(&app, &id), None, "{why}");
        }
        let gone = failed(&app, Provider::Claude, "`claude` was not found on your PATH. Install it and sign in, then send again");
        assert_eq!(mend(&app, &gone), Some(Mend::Missing { other: false }));

        let [one, two] = [(); 2].map(|()| failed(&app, Provider::Claude, "Claude is signed out."));
        let found = |signed_in| {
            let mut info = ProviderInfo::default();
            (info.installed, info.signed_in) = (true, signed_in);
            Some(Arc::new(Mutex::new(Some(Provider::ALL.map(|_| info.clone())))))
        };
        let finish = |app: &mut App, signed_in| {
            app.start_mending(Provider::Claude, false);
            assert_eq!(app.terminal_cmd.take().as_deref(), Some("'claude' auth login; exit 0"));
            app.auth_shells.insert(7);
            app.follow_sign_in();
            assert_eq!(mend(app, &one), Some(Mend::Running { install: false }));
            app.auth_shells.clear();
            app.providers = Some(Default::default());
            app.follow_sign_in();
            assert_eq!(mend(app, &one), Some(Mend::Checking));
            app.providers = found(signed_in);
            app.follow_sign_in();
        };
        finish(&mut app, false);
        assert_eq!(mend(&app, &one), Some(Mend::Out { other: false, half: true }));
        finish(&mut app, true);
        assert!([&one, &two].iter().all(|id| mend(&app, id) == Some(Mend::In { waits: false })));
        app.core.edit(&one, |t| t.turn = 2);
        assert_eq!(mend(&app, &one), Some(Mend::Out { other: false, half: false }), "a new failure asks again");
    }

    #[test]
    fn failure_copy_explains_a_cut_off_reply_and_keeps_other_details() {
        for error in ["Claude stopped during this turn. Send again to continue", "stream ended (connection failed)", "Antigravity exited unexpectedly"] {
            assert_eq!(failure_copy(error), ("The reply was cut off", "the connection closed before it finished"));
        }
        assert_eq!(failure_copy("Leo closed during this turn. Send again to continue"), ("Leo closed while this was working", "Send again to continue"));
        assert_eq!(failure_copy("API Error: 500 broke"), ("The request failed", "API Error: 500 broke"));
    }

    #[test]
    fn only_leos_own_commands_skip_the_agent() {
        assert!(is_leo_command("  /leo:goal ship it"));
        assert!(!is_leo_command("/review"));
        assert!(!is_leo_command("run /leo:goal"));
    }

    #[test]
    fn image_preview_scales_a_screenshot_and_handles_an_unreadable_file() {
        let dir = crate::core::tests::TestDir::new();
        let path = dir.file("screenshot.png", &[]);
        assert!(decode_preview(Path::new(&path), 640).is_none());
        image::RgbaImage::from_pixel(1280, 640, image::Rgba([0, 130, 180, 255])).save(&path).unwrap();
        let preview = decode_preview(Path::new(&path), 640).unwrap();
        assert_eq!(preview.size, [640, 320]);
        assert_eq!(preview.pixels[0], egui::Color32::from_rgb(0, 130, 180));
    }

    #[test]
    fn a_stopped_turn_returns_its_queue_to_the_draft_in_order() {
        let dir = crate::core::tests::TestDir::new();
        let store = crate::store::Store::open(dir.0.clone());
        let lock = store.lock().unwrap();
        let mut app = App::new(Core::new(store, || {}), lock, Default::default());
        let project = app.core.open_project(&dir.0.to_string_lossy());
        let id = app.core.new_thread(&project, Provider::Claude, "default", None);
        app.core.edit(&id, |t| {
            t.queue_insert(0, "first".into(), vec![]);
            t.queue_insert(1, "second".into(), vec![]);
        });
        app.draft = "typing".into();
        app.draft_owner = Some("another thread".into());
        app.core.edit(&id, |t| t.last_turn_stopped = true);
        let elsewhere = app.core.lock().thread(&id).unwrap().clone();
        app.restore_stopped_queue(&elsewhere);
        assert_eq!(app.draft, "typing");
        app.draft_owner = Some(id.clone());
        app.core.edit(&id, |t| t.last_turn_stopped = false);
        let running = app.core.lock().thread(&id).unwrap().clone();
        app.restore_stopped_queue(&running);
        assert_eq!(app.draft, "typing");

        app.core.edit(&id, |t| t.last_turn_stopped = true);
        let stopped = app.core.lock().thread(&id).unwrap().clone();
        assert!(!app.caret_at_end);
        app.restore_stopped_queue(&stopped);
        assert!(app.caret_at_end);
        assert_eq!(app.draft, "first\nsecond\ntyping");
        assert!(app.core.lock().thread(&id).unwrap().queue.is_empty());
    }

    #[test]
    fn image_attachments_follow_their_draft() {
        let thread = uuid::Uuid::new_v4().to_string();
        let project = uuid::Uuid::new_v4().to_string();
        let shot = PathBuf::from("screenshot.png");
        paste_file(thread.clone(), shot.clone());
        add_image(&thread, shot.clone());
        assert!(has_images(Some(&thread)));
        assert!(!has_images(Some(&project)));
        assert_eq!(take_images(Some(&thread)), [shot]);
        assert!(!has_images(Some(&thread)));
    }

    #[test]
    fn a_pasted_picture_is_named_where_the_cursor_was() {
        let (mut draft, mut pastes) = (String::from("make  darker"), HashMap::new());
        let pasted = [1u128, 2].map(|n| PathBuf::from(format!("/data/attachments/{}.PNG", uuid::Uuid::from_u128(n))));
        let at = name_picture(&mut draft, &mut pastes, 5, &pasted[0]);
        assert_eq!(expand_pastes(&draft, &pastes), "make image.png darker");
        assert_eq!(draft.chars().skip(at).collect::<String>(), " darker");
        let end = draft.chars().count();
        name_picture(&mut draft, &mut pastes, end, &pasted[1]);
        assert_eq!(name_picture(&mut draft, &mut pastes, 0, &pasted[1]), 0);
        let end = draft.chars().count();
        name_picture(&mut draft, &mut pastes, end, Path::new("/home/Plan v2.jpg"));
        assert_eq!(expand_pastes(&draft, &pastes), "make image.png darker image 2.png Plan v2.jpg ");
        unname_picture(&mut draft, &mut pastes, &pasted[0]);
        assert_eq!(expand_pastes(draft.trim(), &pastes), "make darker image 2.png Plan v2.jpg");

        let (mut draft, mut pastes) = (String::new(), HashMap::new());
        name_picture(&mut draft, &mut pastes, 0, &pasted[0]);
        draft.push_str("/fix the button");
        command_first(&mut draft, &pastes);
        assert_eq!(expand_pastes(&draft, &pastes), "/fix the button image.png");
    }

    #[test]
    fn big_pastes_become_chips_and_expand_on_send() {
        let big = "line\n".repeat(1234);
        let mut pastes = HashMap::new();
        let first = paste_chip(&big, &pastes);
        assert_eq!(first, "[Pasted 1,234 lines]");
        pastes.insert(first.clone(), big.clone());
        let second = paste_chip(&"x".repeat(2500), &pastes);
        assert_eq!(second, "[Pasted 2,500 characters]");
        pastes.insert(second.clone(), "x".repeat(2500));
        assert_eq!(paste_chip(&big, &pastes), "[Pasted 1,234 lines #2]");
        let draft = format!("see {first} and {second}");
        assert_eq!(expand_pastes(&draft, &pastes), format!("see {big} and {}", "x".repeat(2500)));
        assert_eq!(expand_pastes("[Pasted 1,234 line", &pastes), "[Pasted 1,234 line");
        pastes.insert(first.clone(), second.clone());
        pastes.insert(second.clone(), first.clone());
        assert_eq!(expand_pastes(&draft, &pastes), format!("see {second} and {first}"));
    }

    #[test]
    fn cite_chips_render_in_link_color_expand_full_markdown_and_drop_when_deleted() {
        let mut draft = String::new();
        let mut pastes = HashMap::new();
        let long = (1..=20).map(|i| format!("line {i}")).collect::<Vec<_>>().join("\n");
        let first = insert_cite(&mut draft, &mut pastes, &long).unwrap();
        assert!(first.starts_with(icon::QUOTES) && first.contains("line 1") && first.ends_with('…'));
        let second = insert_cite(&mut draft, &mut pastes, &long).unwrap();
        assert!(second.ends_with("#2"));
        draft.push_str("my question");

        let expanded = expand_pastes(draft.trim(), &pastes);
        let expected_quote = (1..=20).map(|i| format!("> line {i}")).collect::<Vec<_>>().join("\n");
        assert!(expanded.contains(&expected_quote));
        assert_eq!(expanded.matches("> line 20").count(), 2);
        assert!(expanded.ends_with("my question"));

        let layout = draft_layout(&draft, &pastes, &HashSet::new(), false, Color32::WHITE, 400.0);
        assert!(layout.sections.iter().any(|s| s.format.color == p().link && s.format.font_id == icon_font(14.0)));
        assert!(layout.sections.iter().any(|s| s.format.color == p().link && s.format.font_id == writing(14.0)));

        let mut shorter = first.clone();
        shorter.pop();
        let broken = draft.replacen(&first, &shorter, 1);
        let expanded_broken = expand_pastes(broken.trim(), &pastes);
        assert_eq!(expanded_broken.matches("> line 20").count(), 1);
    }

    #[test]
    fn a_terminal_chip_lands_at_the_cursor_and_never_inside_another() {
        let (mut draft, mut pastes) = ("before after".to_string(), HashMap::new());
        let at = place_chip(&mut draft, &mut pastes, 7, "Terminal · 2 lines", "> a\n> b".into());
        let chip = format!("{} Terminal · 2 lines", icon::QUOTES);
        assert_eq!(draft, format!("before \n\n{chip}\n\nafter"));
        assert_eq!(draft.chars().skip(at).collect::<String>(), "after");
        let inside = draft.chars().take_while(|c| *c != 'T').count() + 3;
        place_chip(&mut draft, &mut pastes, inside, "Terminal · 2 lines", "> c".into());
        assert_eq!(expand_pastes(&draft, &pastes), "before \n\n> a\n> b\n\n> c\n\nafter");
    }

    #[test]
    fn token_is_the_trigger_word_at_the_cursor() {
        assert_eq!(token("/co", 3), Some(('/', 0, "co".into())));
        assert_eq!(token("fix @src/ma", 11), Some(('@', 4, "src/ma".into())));
        assert_eq!(token("a/b", 3), None);
        assert_eq!(token("/compact next", 13), None);
        assert_eq!(token("héy @é", 6), Some(('@', 4, "é".into())));
    }

    #[test]
    fn skill_spans_matches_whole_words_at_the_start_and_later() {
        let names = HashSet::from(["compact", "plugin:review"]);
        assert_eq!(skill_spans("/compact go", &names, false), vec![(0..8, true), (8..11, false)]);
        assert_eq!(
            skill_spans("é /plugin:review\n/compact", &names, false),
            vec![(0..3, false), (3..17, true), (17..18, false), (18..26, true)]
        );
        assert_eq!(skill_spans("/retired /other", &names, true), vec![(0..8, true), (8..15, false)]);
        assert_eq!(skill_spans("/retired /other", &names, false), vec![(0..15, false)]);
    }

    #[test]
    fn skill_spans_keeps_paths_and_urls_plain() {
        let names = HashSet::from(["usr", "compact"]);
        for text in ["/usr/bin", "/compact/file", "https://example.com/compact", "//example.com/compact"] {
            assert_eq!(skill_spans(text, &names, true), vec![(0..text.len(), false)]);
        }
    }

    #[test]
    fn file_reference_keeps_paths_with_spaces_together() {
        assert_eq!(file_reference("src/main.rs"), "@src/main.rs ");
        assert_eq!(file_reference("notes/current draft.md"), "\"notes/current draft.md\" ");
        assert_eq!(file_reference("dir/quoted \"name\".md"), "\"dir/quoted \\\"name\\\".md\" ");
    }

    #[test]
    fn a_new_default_model_does_not_replace_a_project_override() {
        let dir = crate::core::tests::TestDir::new();
        let store = crate::store::Store::open(dir.0.clone());
        let lock = store.lock().unwrap();
        let core = Core::new(store, || {});
        let project = core.open_project(&dir.0.to_string_lossy());
        let model = Some((Provider::Claude, "claude-haiku-5-5".to_string(), "low".to_string()));
        core.set_project_overrides(&project, Overrides { model, ..Default::default() });
        let mut app = App::new(core, lock, Default::default());
        app.project = Some(project);
        app.sync_draft();
        app.core.update(|st| st.settings.model = "claude-sonnet-5-6".into());
        app.follow_default();
        app.sync_draft();
        assert_eq!(app.model, "claude-haiku-5-5");
        app.unseed();
        assert_eq!(app.model, "claude-sonnet-5-6");
    }

    #[test]
    fn a_question_is_answered_from_the_composer_and_keeps_the_draft() {
        let dir = crate::core::tests::TestDir::new();
        let store = crate::store::Store::open(dir.0.clone());
        let lock = store.lock().unwrap();
        let core = Core::new(store, || {});
        core.update(|st| st.settings.claude.enabled = false);
        let project = core.open_project(&dir.0.to_string_lossy());
        let id = core.new_thread(&project, Provider::Claude, "default", None);
        let asked = [("a", "Which db?"), ("b", "Which extras?")].map(|(qid, question)| Question {
            id: qid.into(),
            question: question.into(),
            options: vec![("sqlite".into(), "embedded".into()), ("postgres".into(), String::new())],
            multi: qid == "b",
        });
        let _provider = crate::claude::tests::asking_proc(&core, &id, &["q"]);
        let mut item = Item::new(Kind::Approval { request: "q".into(), answer: None }, QUESTION);
        item.detail = serde_json::to_string(&asked).unwrap();
        core.edit(&id, |t| {
            t.items.push(item);
            t.status = Status::WaitingApproval;
        });
        let mut app = App::new(core, lock, Default::default());
        app.thread = Some(id.clone());
        app.draft = "half typed".into();
        let ctx = egui::Context::default();
        crate::theme::install(&ctx);
        for key in [None, Some(Key::Num2), Some(Key::Enter), Some(Key::Num1), Some(Key::Num2), Some(Key::Enter)] {
            let events = key.map(|key| egui::Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers: egui::Modifiers::NONE });
            let thread = app.core.lock().thread(&id).unwrap().clone();
            let _ = ctx.run_ui(egui::RawInput { events: events.into_iter().collect(), ..Default::default() }, |ui| {
                app.composer(ui, Some(&thread), false);
            });
        }
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while app.core.lock().thread(&id).unwrap().status == Status::WaitingApproval && std::time::Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
        let st = app.core.lock();
        assert_eq!(st.thread(&id).unwrap().items.last().unwrap().detail, "- Which db? postgres\n- Which extras? sqlite, postgres");
        assert_eq!(app.draft, "half typed");
    }

    #[test]
    fn a_citation_survives_punctuation_and_its_preview_drops_markdown_marks() {
        let (mut draft, mut pastes) = (String::new(), HashMap::new());
        let quoted = "Run `cargo test` in **src/a_b.rs**, then *stop*.";
        let chip = insert_cite(&mut draft, &mut pastes, quoted).unwrap();
        assert_eq!(chip, format!("{} Run cargo test in src/a_b.rs, then stop.", icon::QUOTES));
        let sent = expand_pastes(&format!("{chip}, why?"), &pastes);
        assert!(sent.contains(quoted) && !sent.contains(icon::QUOTES), "{sent}");
        assert_eq!(unmarked("2 * 3 and a_b and `__init__`"), "2 * 3 and a_b and __init__");
        let long = cite_chip("Push whatever is left in the buffer after the loop ends", &pastes);
        assert_eq!(long, format!("{} Push whatever is left in the buffer…", icon::QUOTES));
    }

    struct Draft {
        app: App,
        ctx: egui::Context,
        threads: Vec<String>,
        _dir: std::sync::Arc<crate::core::tests::TestDir>,
    }

    impl Draft {
        fn new(skills: &[&str]) -> Self {
            let dir = crate::core::tests::TestDir::new();
            let store = crate::store::Store::open(dir.0.clone());
            let lock = store.lock().unwrap();
            let mut app = App::new(Core::new(store, || {}), lock, Default::default());
            let root = dir.0.to_string_lossy().into_owned();
            skills::seed(&root, Provider::Claude, skills);
            let project = app.core.open_project(&root);
            let threads: Vec<String> = (0..2).map(|_| app.core.new_thread(&project, Provider::Claude, "default", None)).collect();
            for id in &threads {
                app.core.edit(id, |t| t.status = Status::Running);
            }
            app.open_thread(project, threads[0].clone());
            app.sync_draft();
            let ctx = egui::Context::default();
            crate::theme::install(&ctx);
            Self { app, ctx, threads, _dir: dir }
        }

        fn frame(&mut self, events: Vec<egui::Event>) {
            let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(900.0, 700.0));
            let mut input = egui::RawInput { screen_rect: Some(screen), events, ..Default::default() };
            eframe::App::raw_input_hook(&mut self.app, &self.ctx, &mut input);
            let id = self.app.thread.clone().unwrap();
            let thread = self.app.core.lock().thread(&id).cloned();
            let app = &mut self.app;
            let _ = self.ctx.run_ui(input, |ui| {
                app.sync_draft();
                let stop = app.shortcuts(ui);
                app.composer(ui, thread.as_ref(), stop);
            });
        }

        fn press(&mut self, key: Key, modifiers: egui::Modifiers) {
            self.frame(vec![egui::Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers }]);
        }

        fn key(&mut self, key: Key) {
            self.press(key, egui::Modifiers::NONE);
        }

        fn edit_id(&self) -> egui::Id {
            draft_id().with(self.app.draft_key().unwrap())
        }

        fn write(&mut self, text: &str, cursor: usize) {
            self.app.draft = text.into();
            self.app.focus_composer = true;
            self.frame(vec![]);
            let id = self.edit_id();
            let mut state = egui::TextEdit::load_state(&self.ctx, id).unwrap();
            state.cursor.set_char_range(Some(egui::text::CCursorRange::one(egui::text::CCursor::new(cursor))));
            state.store(&self.ctx, id);
            self.frame(vec![]);
        }

        fn typed(&mut self, text: &str) {
            self.write(text, text.chars().count());
        }

        fn cursor(&self) -> usize {
            self.app.cursor(&self.ctx, self.edit_id())
        }

        fn focused(&self) -> bool {
            self.ctx.memory(|m| m.has_focus(self.edit_id()))
        }

        fn queue(&self) -> Vec<String> {
            self.app.core.lock().thread(&self.threads[0]).unwrap().queue.clone()
        }
    }

    #[test]
    fn a_secret_key_holds_the_message_until_remove_or_keep() {
        let key = "ghp_x7Qm2LpV9aTn4RkW8sYd";
        let mut d = Draft::new(&[]);
        d.app.pastes.insert("[Pasted 50 lines]".into(), format!("TOKEN={key}"));
        d.typed("run [Pasted 50 lines]");
        d.key(Key::Enter);
        assert!(d.queue().is_empty());
        d.frame(vec![]);
        d.key(Key::Enter);
        assert_eq!(d.app.draft, "run [Pasted 50 lines #2]");
        assert!(d.queue().is_empty() && d.focused());
        d.press(Key::Z, egui::Modifiers::COMMAND);
        assert_eq!(d.app.draft, "run [Pasted 50 lines]");
        d.press(Key::Z, egui::Modifiers::COMMAND | egui::Modifiers::SHIFT);
        d.key(Key::Enter);
        assert_eq!(d.queue(), ["run TOKEN=[key removed]"]);

        d.typed(&format!("use {key}"));
        d.key(Key::Enter);
        d.frame(vec![]);
        d.press(Key::Tab, egui::Modifiers::SHIFT);
        d.key(Key::Space);
        assert_eq!(d.app.draft, format!("use {key}"));
        d.key(Key::Enter);
        assert_eq!(d.queue()[1], format!("use {key}"));
        d.typed(&format!("again {key}"));
        d.key(Key::Enter);
        assert_eq!(d.queue().len(), 2);
    }

    #[test]
    fn escape_on_the_key_question_goes_back_to_the_message() {
        let mut d = Draft::new(&[]);
        d.typed("use ghp_x7Qm2LpV9aTn4RkW8sYd");
        d.key(Key::Enter);
        d.frame(vec![]);
        assert!(!d.focused());
        d.key(Key::Escape);
        d.frame(vec![]);
        assert!(d.focused());
        assert_eq!(d.app.core.lock().thread(&d.threads[0]).unwrap().status, Status::Running);
    }

    #[test]
    fn shift_arrows_change_thinking_only_in_an_empty_box_and_once() {
        let mut d = Draft::new(&[]);
        let id = d.threads[0].clone();
        d.app.core.edit(&id, |t| {
            t.status = Status::Idle;
            t.model = "claude-opus-5-6".into();
            t.effort = Some("medium".into());
            t.items.push(Item::new(Kind::User, "an old message"));
        });
        d.typed("");
        let notices = |d: &Draft| d.app.core.lock().thread(&id).unwrap().items.iter().filter(|i| i.kind == Kind::Notice).count();
        let effort = |d: &Draft| d.app.core.lock().thread(&id).unwrap().effort.clone();
        for _ in 0..2 {
            d.press(Key::ArrowUp, egui::Modifiers::SHIFT);
        }
        assert_eq!((d.app.draft.as_str(), effort(&d).as_deref(), notices(&d)), ("", Some("medium"), 0));
        let thread = d.app.core.lock().thread(&id).cloned().unwrap();
        assert_eq!(d.app.thread_choice(&thread).2, "xhigh");
        d.press(Key::ArrowDown, egui::Modifiers::SHIFT);
        d.app.settle_effort();
        assert_eq!((effort(&d).as_deref(), notices(&d)), (Some("high"), 0));
        for _ in 0..9 {
            d.press(Key::ArrowUp, egui::Modifiers::SHIFT);
        }
        d.app.settle_effort();
        assert_eq!(effort(&d).as_deref(), Some("max"));

        d.key(Key::ArrowUp);
        assert_eq!(d.app.draft, "an old message");
        d.press(Key::ArrowUp, egui::Modifiers::SHIFT);
        assert!(d.app.effort_pick.is_none());
        assert_eq!(d.app.draft, "an old message");

        d.app.core.edit(&id, |t| t.status = Status::Running);
        d.typed("");
        d.press(Key::ArrowDown, egui::Modifiers::SHIFT);
        assert!(d.app.effort_pick.is_none());
        assert_eq!(d.app.effort_note.map(|(_, note, _)| note), Some("Change this after the current turn"));
    }

    #[test]
    fn a_right_click_on_a_typo_offers_fixes_and_escape_only_closes_them() {
        let mut d = Draft::new(&[]);
        super::super::spelling::teach(&d.app.spell, &["teh"]);
        d.typed("teh button");
        let menu = d.edit_id().with("spelling");
        let click = |d: &mut Draft, pos: egui::Pos2, button| {
            d.frame(vec![egui::Event::PointerMoved(pos)]);
            for pressed in [true, false] {
                d.frame(vec![egui::Event::PointerButton { pos, button, pressed, modifiers: Default::default() }]);
            }
        };
        let text = d.ctx.read_response(d.edit_id()).unwrap().rect;
        click(&mut d, text.left_top() + egui::vec2(120.0, 8.0), egui::PointerButton::Secondary);
        assert!(!egui::Popup::is_id_open(&d.ctx, menu));
        let typo = text.left_top() + egui::vec2(6.0, 8.0);
        click(&mut d, typo, egui::PointerButton::Secondary);
        assert!(egui::Popup::is_id_open(&d.ctx, menu));
        d.key(Key::Escape);
        d.frame(vec![]);
        assert!(!egui::Popup::is_id_open(&d.ctx, menu) && d.focused());
        assert_eq!(d.app.core.lock().thread(&d.threads[0]).unwrap().status, Status::Running);

        click(&mut d, typo, egui::PointerButton::Secondary);
        super::super::spelling::offer(&mut d.app.spell, "the");
        d.frame(vec![]);
        d.frame(vec![]);
        let first = d.ctx.memory(|m| m.area_rect(menu)).unwrap().left_top() + egui::vec2(28.0, 20.0);
        click(&mut d, first, egui::PointerButton::Primary);
        assert_eq!(d.app.draft, "the button");
        d.frame(vec![]);
        assert_eq!(d.cursor(), 3);
        d.press(Key::Z, egui::Modifiers::COMMAND);
        assert_eq!(d.app.draft, "teh button");
    }

    #[test]
    fn tab_takes_the_suggestion_without_sending_and_escape_only_hides_it() {
        let mut d = Draft::new(&[]);
        let id = d.threads[0].clone();
        d.app.core.update(|st| st.settings.suggest_next = true);
        let reply = |d: &mut Draft, turn: u64| {
            d.app.core.edit(&id, |t| {
                t.status = Status::Idle;
                t.turn = turn;
                t.items.push(Item::new(Kind::Assistant, "Done."));
            });
            d.app.draft.clear();
            d.app.core.suggested(&id, turn, "Now add a test for it");
            d.typed("");
        };
        let items = |d: &Draft| d.app.core.lock().thread(&id).unwrap().items.len();
        reply(&mut d, 1);
        d.key(Key::Tab);
        assert_eq!((d.app.draft.as_str(), d.cursor(), d.focused()), ("Now add a test for it", 21, true));
        assert!(d.queue().is_empty() && items(&d) == 1);
        d.press(Key::Z, egui::Modifiers::COMMAND);
        assert_eq!(d.app.draft, "");
        d.key(Key::Tab);
        assert_eq!(d.app.draft, "");

        reply(&mut d, 2);
        d.key(Key::Escape);
        d.frame(vec![]);
        assert!(d.focused());
        d.key(Key::Tab);
        assert_eq!(d.app.draft, "");

        reply(&mut d, 3);
        d.press(Key::Tab, egui::Modifiers::SHIFT);
        d.frame(vec![]);
        assert!(!d.focused() && d.app.draft.is_empty());

        reply(&mut d, 4);
        d.frame(vec![egui::Event::Text("x".into())]);
        d.key(Key::Tab);
        assert_eq!(d.app.draft.trim_end(), "x");
    }

    #[test]
    fn tab_accepts_a_plain_word_suggestion_and_shift_tab_does_not() {
        let mut d = Draft::new(&["zzprobe-alpha"]);
        d.typed("use zzpr");
        d.press(Key::Tab, egui::Modifiers::SHIFT);
        assert_eq!(d.app.draft, "use zzpr");
        d.typed("use zzpr");
        d.key(Key::Tab);
        assert_eq!(d.app.draft, "use /zzprobe-alpha ");
        assert!(d.focused());
    }

    #[test]
    fn enter_still_sends_after_escape_dismisses_suggestions() {
        let mut d = Draft::new(&["zzprobe-alpha"]);
        d.typed("use zzpr");
        d.key(Key::Escape);
        d.frame(vec![]);
        assert!(d.focused());
        d.key(Key::Enter);
        assert_eq!(d.queue(), ["use zzpr"]);
    }

    #[test]
    fn a_plain_word_popup_takes_arrows_only_when_there_is_a_choice_to_make() {
        let mut d = Draft::new(&["zzprobe-alpha", "zzprobe-betas", "zzsolo-one"]);
        d.typed("use zzpr");
        d.key(Key::ArrowDown);
        d.key(Key::Tab);
        assert_eq!(d.app.draft, "use /zzprobe-betas ");

        d.typed("first line\nuse zzso");
        d.key(Key::ArrowUp);
        assert!(d.cursor() < 11, "one row leaves Up to the text: {}", d.cursor());

        d.typed("first line\nuse zzpr");
        d.press(Key::ArrowUp, egui::Modifiers::SHIFT);
        assert!(d.cursor() < 11, "Shift+Up selects: {}", d.cursor());

        d.write("use zzpr\nsecond line", 8);
        d.key(Key::ArrowDown);
        assert!(d.cursor() > 8, "mid-draft Down moves: {}", d.cursor());
    }

    #[test]
    fn a_recalled_prompt_keeps_walking_history_past_a_suggestion() {
        let mut d = Draft::new(&["zzprobe-alpha", "zzprobe-betas"]);
        let id = d.threads[0].clone();
        d.app.core.edit(&id, |t| t.items = vec![Item::new(Kind::User, "older"), Item::new(Kind::User, "use zzpr")]);
        d.typed("");
        d.key(Key::ArrowUp);
        assert_eq!(d.app.draft, "use zzpr");
        d.frame(vec![]);
        d.key(Key::ArrowUp);
        assert_eq!(d.app.draft, "older");
    }

    #[test]
    fn a_dismissal_stays_with_its_own_thread() {
        let mut d = Draft::new(&["zzprobe-alpha"]);
        d.typed("zzprobe-a");
        d.key(Key::Escape);
        let (project, other) = (d.app.project.clone().unwrap(), d.threads[1].clone());
        d.app.open_thread(project, other);
        d.app.sync_draft();
        d.typed("zzprobe-a");
        d.key(Key::Tab);
        assert_eq!(d.app.draft, "/zzprobe-alpha ");
    }

    #[test]
    fn an_input_method_keeps_tab_while_composing() {
        let mut d = Draft::new(&["zzprobe-alpha"]);
        d.typed("use ");
        d.frame(vec![egui::Event::Ime(egui::ImeEvent::Preedit { text: "zzpr".into(), active_range_chars: None })]);
        d.key(Key::Tab);
        assert!(!d.app.draft.contains('/'), "{}", d.app.draft);
    }

    #[test]
    fn dictated_text_arrives_once_and_the_next_return_sends_it() {
        let mut d = Draft::new(&[]);
        d.typed("say ");
        let marked = |text: &str| egui::Event::Ime(egui::ImeEvent::Preedit { text: text.into(), active_range_chars: None });
        let inserted = |text: &str| vec![marked(text), marked(""), egui::Event::Ime(egui::ImeEvent::Commit(text.into())), marked("")];
        d.frame(inserted("hello"));
        assert_eq!(d.app.draft, "say hello");
        d.frame(inserted(" \n"));
        d.frame(inserted("👍"));
        assert_eq!(d.app.draft, "say hello \n👍");
        d.key(Key::Enter);
        assert_eq!(d.queue(), ["say hello \n👍"]);
    }

    #[test]
    fn backspace_and_delete_remove_a_citation_as_one_block() {
        let mut d = Draft::new(&[]);
        let first = insert_cite(&mut d.app.draft, &mut d.app.pastes, "first quoted line").unwrap();
        let second = insert_cite(&mut d.app.draft, &mut d.app.pastes, "second quoted line").unwrap();
        d.write(&d.app.draft.clone(), d.app.draft.chars().count());

        d.key(Key::Backspace);
        assert_eq!(d.app.draft, format!("{first}\n\n"));
        assert!(!d.app.pastes.contains_key(&second));
        assert!(d.app.pastes.contains_key(&first));

        d.key(Key::Backspace);
        assert_eq!(d.app.draft, "");
        assert!(d.app.pastes.is_empty());

        let first = insert_cite(&mut d.app.draft, &mut d.app.pastes, "first quote").unwrap();
        let second = insert_cite(&mut d.app.draft, &mut d.app.pastes, "second quote").unwrap();
        let text = format!("{first}\n\n{second}\n\nhello");
        let before_hello = text.chars().count() - 5;
        d.write(&text, before_hello);
        d.key(Key::Backspace);
        assert_eq!(d.app.draft, format!("{first}\n\nhello"));
        assert_eq!(d.cursor(), d.app.draft.chars().count() - 5);

        d.key(Key::Backspace);
        assert_eq!(d.app.draft, "hello");
        assert_eq!(d.cursor(), 0);
        assert!(d.app.pastes.is_empty());

        let chip = insert_cite(&mut d.app.draft, &mut d.app.pastes, "kept quote").unwrap();
        let text = format!("{chip}\n\nhello");
        d.write(&text, text.chars().count());
        d.key(Key::Backspace);
        assert_eq!(d.app.draft, format!("{chip}\n\nhell"));
        assert!(d.app.pastes.contains_key(&chip));

        let chip_end = chip.chars().count();
        d.write(&text, chip_end + 2);
        d.key(Key::Delete);
        assert_eq!(d.app.draft, format!("{chip}\n\nello"));
        assert!(d.app.pastes.contains_key(&chip));

        d.write(&text, 0);
        d.key(Key::Delete);
        assert_eq!(d.app.draft, "hello");
        assert_eq!(d.cursor(), 0);
        assert!(d.app.pastes.is_empty());

        let chip = insert_cite(&mut d.app.draft, &mut d.app.pastes, "middle quote").unwrap();
        let text = format!("{chip}\n\nhello");
        d.write(&text, 3);
        d.key(Key::Backspace);
        assert_eq!(d.app.draft, "hello");
        assert!(d.app.pastes.is_empty());

        let chip = insert_cite(&mut d.app.draft, &mut d.app.pastes, "selected quote").unwrap();
        let text = format!("{chip}\n\nhello");
        d.write(&text, 0);
        let id = d.edit_id();
        let mut state = egui::TextEdit::load_state(&d.ctx, id).unwrap();
        let len = text.chars().count();
        state.cursor.set_char_range(Some(egui::text::CCursorRange::two(egui::text::CCursor::new(len - 5), egui::text::CCursor::new(len - 3))));
        state.store(&d.ctx, id);
        d.key(Key::Backspace);
        assert_eq!(d.app.draft, format!("{chip}\n\nllo"));
        assert!(d.app.pastes.contains_key(&chip));

        let id = d.edit_id();
        let mut state = egui::TextEdit::load_state(&d.ctx, id).unwrap();
        state.cursor.set_char_range(Some(egui::text::CCursorRange::two(egui::text::CCursor::new(2), egui::text::CCursor::new(5))));
        state.store(&d.ctx, id);
        d.key(Key::Backspace);
        assert_eq!(d.app.draft, "llo");
        assert!(d.app.pastes.is_empty());

        let big = "line\n".repeat(50);
        let paste = paste_chip(&big, &d.app.pastes);
        d.app.pastes.insert(paste.clone(), big);
        let text = format!("{paste}\n\nask");
        d.write(&text, paste.chars().count() + 2);
        d.key(Key::Backspace);
        assert_eq!(d.app.draft, "ask");
        assert!(d.app.pastes.is_empty());
    }

    #[test]
    fn docked_approval_shortcuts_fire_only_when_empty_and_uncovered() {
        let mut d = Draft::new(&["zzprobe-alpha"]);
        let id = d.threads[0].clone();
        let core = d.app.core.clone();
        let _provider = crate::claude::tests::asking_proc(&core, &id, &["r1", "r2"]);
        let req1 = Item::new(Kind::Approval { request: "r1".into(), answer: None }, "Run a command");
        let req1_id = req1.id.clone();
        core.edit(&id, |t| {
            t.status = Status::WaitingApproval;
            t.items.push(req1);
        });
        let tap = |d: &mut Draft, key: Key, modifiers: egui::Modifiers| {
            d.press(key, modifiers);
            d.frame(vec![egui::Event::Key { key, physical_key: None, pressed: false, repeat: false, modifiers }]);
        };
        d.frame(vec![]);
        d.app.draft = "not empty".into();
        tap(&mut d, Key::Escape, egui::Modifiers::NONE);
        assert!(matches!(core.lock().thread(&id).unwrap().items.iter().find(|i| i.id == req1_id).unwrap().kind, Kind::Approval { answer: None, .. }));
        tap(&mut d, Key::Enter, egui::Modifiers::COMMAND);
        assert!(matches!(core.lock().thread(&id).unwrap().items.iter().find(|i| i.id == req1_id).unwrap().kind, Kind::Approval { answer: None, .. }));
        assert!(core.lock().thread(&id).unwrap().items.iter().any(|i| i.kind == Kind::User && i.text == "not empty"));

        let wait_answered = |core: &Core, id: &str, item_id: &str, expected: bool| {
            let deadline = std::time::Instant::now() + Duration::from_secs(5);
            while std::time::Instant::now() < deadline {
                if core.lock().thread(id).unwrap().items.iter().find(|i| i.id == item_id).is_some_and(|i| matches!(i.kind, Kind::Approval { answer: Some(a), .. } if a == expected)) {
                    return;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            panic!("approval {item_id} was not answered {expected}");
        };
        d.app.draft.clear();
        mark_menu_open(&d.ctx);
        tap(&mut d, Key::Escape, egui::Modifiers::NONE);
        assert!(matches!(core.lock().thread(&id).unwrap().items.iter().find(|i| i.id == req1_id).unwrap().kind, Kind::Approval { answer: None, .. }));
        d.frame(vec![]);
        tap(&mut d, Key::Enter, egui::Modifiers::COMMAND);
        wait_answered(&core, &id, &req1_id, true);

        let req2 = Item::new(Kind::Approval { request: "r2".into(), answer: None }, "Run a command");
        let req2_id = req2.id.clone();
        core.edit(&id, |t| {
            t.status = Status::WaitingApproval;
            t.items.push(req2);
        });
        d.frame(vec![]);
        tap(&mut d, Key::Escape, egui::Modifiers::NONE);
        wait_answered(&core, &id, &req2_id, false);

        let mut long = Item::new(Kind::Approval { request: "r3".into(), answer: None }, "Run a command");
        long.detail = "echo step\n".repeat(40) + "rm -rf build";
        let long_id = long.id.clone();
        core.edit(&id, |t| {
            t.status = Status::WaitingApproval;
            t.items.push(long);
        });
        d.frame(vec![]);
        d.frame(vec![]);
        tap(&mut d, Key::Enter, egui::Modifiers::COMMAND);
        assert!(matches!(core.lock().thread(&id).unwrap().items.iter().find(|i| i.id == long_id).unwrap().kind, Kind::Approval { answer: None, .. }));
    }

    #[test]
    fn an_edit_with_hidden_lines_is_never_allowed_from_the_keyboard() {
        let mut d = Draft::new(&["zzprobe-alpha"]);
        let id = d.threads[0].clone();
        let core = d.app.core.clone();
        let _provider = crate::claude::tests::asking_proc(&core, &id, &["r1", "r2"]);
        let mut ask = |request: &str, more: usize| {
            let mut item = Item::new(Kind::Approval { request: request.into(), answer: None }, "Edit a file");
            let file = crate::asked::File { path: ".env".into(), added: 1 + more, lines: vec!["+MAIL=weekly".into()], ..Default::default() };
            item.diff = crate::asked::Edit { files: vec![file], more, reason: "This file can hold secrets.".into(), ..Default::default() }.saved();
            let key = item.id.clone();
            core.edit(&id, |t| {
                t.status = Status::WaitingApproval;
                t.items.push(item);
            });
            d.frame(vec![]);
            d.frame(vec![]);
            d.press(Key::Enter, egui::Modifiers::COMMAND);
            d.frame(vec![egui::Event::Key { key: Key::Enter, physical_key: None, pressed: false, repeat: false, modifiers: egui::Modifiers::COMMAND }]);
            let answered = || {
                let st = core.lock();
                let item = st.thread(&id).unwrap().items.iter().find(|i| i.id == key).cloned().unwrap();
                matches!(item.kind, Kind::Approval { answer: Some(true), .. }).then_some(item.diff)
            };
            let deadline = std::time::Instant::now() + Duration::from_millis(if more > 0 { 200 } else { 5000 });
            while answered().is_none() && std::time::Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(10));
            }
            let result = answered();
            core.edit(&id, |t| t.items.retain(|i| i.id != key));
            result
        };
        assert_eq!(ask("r1", 2310), None);
        assert_eq!(ask("r2", 0), Some(String::new()));
    }

    #[test]
    fn slash_menu_groups_commands_and_filters_skills() {
        let list = vec![
            skills::Skill { name: "tdd".into(), description: "Test-driven development".into(), source: "user" },
            skills::Skill { name: "compact".into(), description: "Summarize".into(), source: "built-in" },
            skills::Skill { name: "clear".into(), description: "Start over".into(), source: "built-in" },
            skills::Skill { name: "leo:btw".into(), description: "Side question".into(), source: "leo" },
            skills::Skill { name: "leo:review".into(), description: "Review".into(), source: "leo" },
            skills::Skill { name: "leo:goal".into(), description: "Goal".into(), source: "leo" },
        ];
        let all = skill_rows(&list, "", Provider::Claude);
        let groups: Vec<_> = all.iter().map(|h| (h.group, h.name.as_str())).collect();
        assert_eq!(groups, [
            (Some("Conversation"), "/clear"),
            (Some("Conversation"), "/compact"),
            (Some("Conversation"), "/btw"),
            (Some("Work"), "/goal"),
            (Some("Work"), "/review"),
            (Some("Your skills"), "/tdd"),
        ]);
        assert_eq!(all[2].insert, "/leo:btw ", "what gets typed is unchanged");
        let mut shadowed = list.clone();
        shadowed.push(skills::Skill { name: "review".into(), description: "Project review".into(), source: "project" });
        let names: Vec<_> = skill_rows(&shadowed, "review", Provider::Claude).into_iter().map(|h| h.name).collect();
        assert_eq!(names, ["/leo:review", "/review"], "a project skill keeps its name to itself");
        let filtered = skill_rows(&list, "tdd", Provider::Claude);
        assert_eq!(filtered.len(), 1);
        assert_eq!(filtered[0].name, "/tdd");
        assert_eq!(filtered[0].tag, "Claude");
        assert_eq!(filtered[0].glyph, icon::LIGHTNING);
    }

    #[test]
    fn attachment_chip_deletes_on_close_click() {
        let ctx = egui::Context::default();
        crate::theme::install(&ctx);
        let mut removed = false;
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(400.0, 200.0));
        let out = ctx.run_ui(egui::RawInput { screen_rect: Some(screen), ..Default::default() }, |ui| {
            let (_, r) = attachment_chip(ui, icon::FILE, "upload.rs", p().muted, "Remove upload.rs");
            removed = r;
        });
        assert!(!removed);
        let x_pos = out.shapes.iter().find_map(|s| match &s.shape {
            egui::Shape::Text(t) if t.galley.text() == icon::X => Some(t.galley.rect.translate(t.pos.to_vec2()).center()),
            _ => None,
        }).expect("close icon drawn");
        let click = |pressed| egui::Event::PointerButton { pos: x_pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
        let _ = ctx.run_ui(egui::RawInput { screen_rect: Some(screen), events: vec![egui::Event::PointerMoved(x_pos), click(true)], ..Default::default() }, |ui| {
            let (_, r) = attachment_chip(ui, icon::FILE, "upload.rs", p().muted, "Remove upload.rs");
            removed = r;
        });
        let _ = ctx.run_ui(egui::RawInput { screen_rect: Some(screen), events: vec![click(false)], ..Default::default() }, |ui| {
            let (_, r) = attachment_chip(ui, icon::FILE, "upload.rs", p().muted, "Remove upload.rs");
            removed = r;
        });
        assert!(removed);
    }
}
