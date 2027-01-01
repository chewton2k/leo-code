use super::diff::{chunks, highlights, pairs};
use super::*;
use crate::git::{READ_CAP, seen, version_bytes, versions};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::ops::Range;

const STEP: usize = 24;
const ALIGN_MOST: usize = 400_000;

type Pairs = Vec<(Option<usize>, Option<usize>)>;

pub(super) struct Hunk {
    pub(super) at: usize,
    pub(super) range: Range<usize>,
    pub(super) pairs: Pairs,
    pub(super) joined: HashSet<usize>,
}

pub(super) enum Block {
    Hunk(Hunk),
    Around(Range<usize>),
    Gap { gap: usize, left: usize },
    Fold { at: Option<usize>, start: usize },
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Row {
    Line { idx: usize, old: Option<usize> },
    Gap { gap: usize, left: usize },
    Fold(Option<usize>),
}

pub(super) struct Drawn {
    pub(super) file: FileChange,
    pub(super) blocks: Vec<Block>,
    pub(super) rows: Vec<Row>,
    pub(super) marks: HashMap<usize, Range<usize>>,
    pub(super) hidden: usize,
    hunks: usize,
}

enum Text {
    Lines(Vec<String>),
    Moved,
    Unknown,
}

pub(super) struct Source {
    root: String,
    path: String,
    id: String,
    disk: Option<(String, Option<String>)>,
}

#[derive(Clone, Copy)]
pub(super) struct Diff<'a> {
    path: &'a str,
    viewed: &'a str,
    blob: &'a str,
    seen: &'a str,
    lines: &'a [String],
    nums: &'a [(usize, usize)],
}

impl<'a> From<&'a FileChange> for Diff<'a> {
    fn from(f: &'a FileChange) -> Self {
        Self { path: &f.path, viewed: &f.viewed, blob: &f.blob, seen: &f.seen, lines: &f.lines, nums: &f.nums }
    }
}

impl<'a> From<&'a crate::core::ReviewFile> for Diff<'a> {
    fn from(f: &'a crate::core::ReviewFile) -> Self {
        Self { path: &f.path, viewed: &f.viewed, blob: &f.blob, seen: "", lines: &f.lines, nums: &f.nums }
    }
}

#[derive(Default)]
struct Opened {
    stamp: u64,
    job: Option<Job<Text>>,
    text: Option<Vec<String>>,
    more: Vec<usize>,
    shown: Vec<usize>,
    drawn: Option<(bool, Arc<Drawn>)>,
}

pub(super) struct Reader {
    opened: Arc<Mutex<Opened>>,
    pub(super) drawn: Option<Arc<Drawn>>,
    pub(super) moved: bool,
}

impl Source {
    pub(super) fn of(root: &str, file: &FileChange, disk: bool) -> Option<Self> {
        let whole = file.note != Some(crate::git::CUT_NOTE) && matches!(file.status, 'M' | 'R') && file.lines.first().is_some_and(|line| line.starts_with("@@ "));
        let [_, after] = versions(&file.blob).filter(|_| whole)?;
        let disk = disk.then(|| (file.seen.clone(), file.renamed_from.clone()));
        Some(Self { root: root.to_owned(), path: file.path.clone(), id: after?.to_owned(), disk })
    }

    fn read(&self, known: &[(usize, String)]) -> Text {
        let moved = || self.disk.as_ref().is_some_and(|(before, from)| seen(&self.root, &self.path, from.as_deref()) != *before);
        if moved() {
            return Text::Moved;
        }
        let found = version_bytes(&self.root, &self.path, &self.id, self.disk.is_some(), READ_CAP as u64);
        if moved() {
            return Text::Moved;
        }
        let text = found.filter(|found| found.size <= READ_CAP as u64).and_then(|found| String::from_utf8(found.bytes).ok());
        let Some(text) = text else { return Text::Unknown };
        let lines: Vec<String> = text.lines().map(str::to_owned).collect();
        let same = known.iter().all(|(number, line)| lines.get(number - 1).is_some_and(|found| found == line));
        if same { Text::Lines(lines) } else { Text::Unknown }
    }
}

impl Reader {
    pub(super) fn open(ui: &Ui, slot: egui::Id, file: Diff<'_>, source: Option<Source>, quiet: bool) -> Self {
        let opened = ui.data_mut(|d| d.get_temp_mut_or_default::<Arc<Mutex<Opened>>>(slot).clone());
        let stamp = stamp(file);
        let mut moved = false;
        let drawn = {
            let mut now = opened.lock().unwrap();
            if now.stamp != stamp {
                let job = source.map(|source| {
                    let known: Vec<_> = file.lines.iter().zip(file.nums).filter(|(_, nums)| nums.1 > 0).map(|(line, nums)| (nums.1, line.get(1..).unwrap_or("").to_owned())).collect();
                    spawn_job(ui.ctx(), move || source.read(&known))
                });
                *now = Opened { stamp, job, ..Default::default() };
            }
            if let Some(text) = now.job.as_ref().and_then(details::take) {
                (now.job, now.drawn) = (None, None);
                match text {
                    Text::Lines(lines) => now.text = Some(lines),
                    Text::Moved => moved = true,
                    Text::Unknown => {}
                }
            }
            if quiet || now.text.is_some() {
                if now.drawn.as_ref().is_none_or(|(was, _)| *was != quiet) {
                    let drawn = draw(file, now.text.as_deref(), &now.more, &now.shown, quiet);
                    now.drawn = Some((quiet, Arc::new(drawn)));
                }
                now.drawn.as_ref().map(|(_, drawn)| drawn.clone())
            } else {
                None
            }
        };
        Self { opened, drawn, moved }
    }

    pub(super) fn close(ui: &Ui, slot: egui::Id) {
        ui.data_mut(|d| d.remove::<Arc<Mutex<Opened>>>(slot));
    }

    pub(super) fn more(&self, gap: usize) {
        let mut now = self.opened.lock().unwrap();
        if now.more.len() <= gap {
            now.more.resize(gap + 1, 0);
        }
        now.more[gap] += STEP;
        now.drawn = None;
    }

    pub(super) fn show(&self, at: Option<usize>) {
        let mut now = self.opened.lock().unwrap();
        match (at, &self.drawn) {
            (Some(at), _) => now.shown.push(at),
            (None, Some(drawn)) => now.shown = (0..drawn.hunks).collect(),
            (None, None) => {}
        }
        now.drawn = None;
    }
}

impl Drawn {
    pub(super) fn row(&self, line: usize) -> Option<usize> {
        self.rows.iter().position(|row| matches!(row, Row::Line { idx, old } if *idx == line || *old == Some(line)))
    }
}

fn stamp(file: Diff<'_>) -> u64 {
    let mut mark = DefaultHasher::new();
    (file.path, file.viewed, file.blob, file.seen, file.lines.len()).hash(&mut mark);
    (file.nums.get(1), file.nums.last()).hash(&mut mark);
    if file.viewed.is_empty() {
        file.lines.hash(&mut mark);
    }
    mark.finish().max(1)
}

fn squeezed(line: &str) -> Vec<u8> {
    line.get(1..).unwrap_or("").bytes().filter(|b| !matches!(b, b' ' | b'\t')).collect()
}

fn aligned(lines: &[String], range: Range<usize>) -> (Pairs, HashSet<usize>) {
    let (mut out, mut joined) = (Vec::new(), HashSet::new());
    let mut i = range.start;
    while i < range.end {
        let run = |from: usize, sign: char| (from..range.end).find(|&n| !lines[n].starts_with(sign)).unwrap_or(range.end);
        let middle = run(i, '-');
        let end = run(middle, '+');
        if end == i {
            out.push((Some(i), Some(i)));
            i += 1;
            continue;
        }
        let (mut old, mut new) = (i, middle);
        for (a, b) in matches(lines, i..middle, middle..end) {
            beside(&mut out, old..a, new..b);
            out.push((Some(a), Some(b)));
            joined.insert(b);
            (old, new) = (a + 1, b + 1);
        }
        beside(&mut out, old..middle, new..end);
        i = end;
    }
    (out, joined)
}

fn beside(out: &mut Pairs, mut old: Range<usize>, mut new: Range<usize>) {
    while !old.is_empty() || !new.is_empty() {
        out.push((old.next(), new.next()));
    }
}

fn matches(lines: &[String], old: Range<usize>, new: Range<usize>) -> Vec<(usize, usize)> {
    let (rows, columns) = (old.len(), new.len());
    if rows * columns > ALIGN_MOST {
        return old.zip(new).filter(|&(a, b)| squeezed(&lines[a]) == squeezed(&lines[b])).collect();
    }
    let bare: Vec<Vec<u8>> = lines[old.start..new.end].iter().map(|line| squeezed(line)).collect();
    let equal = |a: usize, b: usize| bare[a] == bare[rows + b];
    let mut best = vec![0u32; (rows + 1) * (columns + 1)];
    let at = |a: usize, b: usize| a * (columns + 1) + b;
    for a in (0..rows).rev() {
        for b in (0..columns).rev() {
            best[at(a, b)] = if equal(a, b) { best[at(a + 1, b + 1)] + 1 } else { best[at(a + 1, b)].max(best[at(a, b + 1)]) };
        }
    }
    let (mut found, mut a, mut b) = (Vec::new(), 0, 0);
    while a < rows && b < columns {
        if equal(a, b) {
            found.push((old.start + a, new.start + b));
            (a, b) = (a + 1, b + 1);
        } else if best[at(a + 1, b)] >= best[at(a, b + 1)] {
            a += 1;
        } else {
            b += 1;
        }
    }
    found
}

pub(super) fn spacing_changes(lines: &[String]) -> usize {
    chunks(lines).into_iter().map(|range| aligned(lines, range).1.len()).sum()
}

pub(super) fn count(hidden: usize) -> String {
    format!("{hidden} spacing change{}", if hidden == 1 { "" } else { "s" })
}

pub(super) fn includes(hidden: usize) -> String {
    if hidden == 0 { String::new() } else { format!("Includes {}", count(hidden)) }
}

pub(super) fn in_order(pairs: &[(Option<usize>, Option<usize>)], joined: &HashSet<usize>) -> Vec<(usize, Option<usize>)> {
    let (mut out, mut added) = (Vec::new(), Vec::<usize>::new());
    for &(old, new) in pairs {
        if old.is_some_and(|old| added.last().is_some_and(|&last| last < old)) {
            out.extend(added.drain(..).map(|idx| (idx, None)));
        }
        match (old, new) {
            (Some(old), Some(new)) if old == new || joined.contains(&new) => {
                out.extend(added.drain(..).map(|idx| (idx, None)));
                out.push((new, Some(old).filter(|_| old != new)));
            }
            _ => {
                out.extend(old.map(|idx| (idx, None)));
                added.extend(new);
            }
        }
    }
    out.extend(added.into_iter().map(|idx| (idx, None)));
    out
}

struct Gap {
    old: usize,
    new: usize,
    len: usize,
}

fn header(line: &str) -> Option<[Range<usize>; 2]> {
    let (old, new) = line.strip_prefix("@@ -")?.split_once(" @@")?.0.split_once(" +")?;
    let side = |side: &str| {
        let (start, len) = side.split_once(',').unwrap_or((side, "1"));
        let (start, len): (usize, usize) = (start.parse().ok()?, len.parse().ok()?);
        let start = if len == 0 { start + 1 } else { start };
        Some(start..start + len)
    };
    Some([side(old)?, side(new)?])
}

fn gaps(lines: &[String], chunks: &[Range<usize>], total: usize) -> Option<Vec<Gap>> {
    let (mut out, mut old, mut new) = (Vec::new(), 1, 1);
    for range in chunks {
        let [before, after] = header(&lines[range.start])?;
        out.push(Gap { old, new, len: after.start.checked_sub(new)? });
        (old, new) = (before.end, after.end);
    }
    out.push(Gap { old, new, len: (total + 1).checked_sub(new)? });
    Some(out)
}

fn draw(file: Diff<'_>, text: Option<&[String]>, more: &[usize], shown: &[usize], quiet: bool) -> Drawn {
    let chunks = chunks(file.lines);
    let gaps = text.and_then(|text| gaps(file.lines, &chunks, text.len()).map(|gaps| (text, gaps)));
    let mut out = FileChange { path: file.path.to_owned(), viewed: file.viewed.to_owned(), ..Default::default() };
    let mut blocks = Vec::new();
    let around = |out: &mut FileChange, blocks: &mut Vec<Block>, at: usize| {
        let Some((text, gap)) = gaps.as_ref().and_then(|(text, gaps)| Some((text, gaps.get(at)?))) else { return };
        let open = more.get(at).copied().unwrap_or(0).min(gap.len);
        let left = gap.len - open;
        let skip = if at == 0 { left } else { 0 };
        let start = out.lines.len();
        for n in skip..skip + open {
            out.lines.push(format!(" {}", text[gap.new + n - 1]));
            out.nums.push((gap.old + n, gap.new + n));
        }
        let button = (left > 0).then_some(Block::Gap { gap: at, left });
        let lines = (open > 0).then(|| Block::Around(start..out.lines.len()));
        blocks.extend(if at == 0 { [button, lines] } else { [lines, button] }.into_iter().flatten());
    };
    let mut hidden = 0;
    for (at, range) in chunks.iter().enumerate() {
        around(&mut out, &mut blocks, at);
        let start = out.lines.len();
        out.lines.extend_from_slice(&file.lines[range.clone()]);
        out.nums.extend(range.clone().map(|idx| file.nums.get(idx).copied().unwrap_or((0, 0))));
        let range = start..out.lines.len();
        let body = start + usize::from(out.lines[start].starts_with("@@"))..range.end;
        let (pairs, joined) = if quiet && !shown.contains(&at) { aligned(&out.lines, body.clone()) } else { (pairs(&out.lines, body.clone()), HashSet::new()) };
        let changed = out.lines[body].iter().filter(|line| line.starts_with(['+', '-'])).count();
        hidden += joined.len();
        blocks.push(if !joined.is_empty() && joined.len() * 2 == changed {
            Block::Fold { at: Some(at), start }
        } else {
            Block::Hunk(Hunk { at, range, pairs, joined })
        });
    }
    around(&mut out, &mut blocks, chunks.len());
    if !chunks.is_empty() && !blocks.iter().any(|block| matches!(block, Block::Hunk(_))) {
        blocks = vec![Block::Fold { at: None, start: 0 }];
    }
    let (mut rows, mut marks) = (Vec::new(), HashMap::new());
    for block in &blocks {
        match block {
            Block::Hunk(hunk) => {
                if out.lines[hunk.range.start].starts_with("@@") {
                    rows.push(Row::Line { idx: hunk.range.start, old: None });
                }
                rows.extend(in_order(&hunk.pairs, &hunk.joined).into_iter().map(|(idx, old)| Row::Line { idx, old }));
                let real: Pairs = hunk.pairs.iter().copied().filter(|(_, new)| new.is_none_or(|new| !hunk.joined.contains(&new))).collect();
                marks.extend(highlights(&out.lines, &real));
            }
            Block::Around(range) => rows.extend(range.clone().map(|idx| Row::Line { idx, old: None })),
            &Block::Gap { gap, left } => rows.push(Row::Gap { gap, left }),
            &Block::Fold { at, .. } => rows.push(Row::Fold(at)),
        }
    }
    Drawn { file: out, blocks, rows, marks, hidden, hunks: chunks.len() }
}

pub(super) fn gap_row(ui: &mut Ui, left: usize) -> bool {
    let words = gap_words(left);
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 28.0), Sense::click());
    gap_paint(ui, rect, &words, &resp);
    resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked()
}

pub(super) fn gap_words(left: usize) -> String {
    let count = left.min(STEP);
    format!("Show {count} line{}", if count == 1 { "" } else { "s" })
}

pub(super) fn gap_paint(ui: &Ui, rect: egui::Rect, words: &str, resp: &egui::Response) {
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, words));
    let lit = resp.hovered() || resp.has_focus();
    ui.painter().rect_filled(rect, 0, if lit { p().wash } else { p().code_bg });
    let ink = if lit { p().text } else { p().muted };
    let left = rect.left_center() + egui::vec2(10.0, 0.0);
    ui.painter().text(left, egui::Align2::LEFT_CENTER, icon::ARROWS_VERTICAL, icon_font(13.0), ink);
    ui.painter().text(left + egui::vec2(20.0, 0.0), egui::Align2::LEFT_CENTER, words, egui::FontId::proportional(12.5), ink);
}

pub(super) fn spacing_matters(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path).to_ascii_lowercase();
    name == "makefile" || [".py", ".yml", ".yaml", ".mk"].iter().any(|end| name.ends_with(end))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::tests::TestDir;
    use crate::git::{Move, Target, review, review_view};

    fn change(lines: &[&str]) -> FileChange {
        crate::git::parse_diff(&format!("diff --git a/a.rs b/a.rs\n--- a/a.rs\n+++ b/a.rs\n{}\n", lines.join("\n"))).remove(0)
    }

    fn shown(drawn: &Drawn) -> Vec<String> {
        drawn.rows.iter().map(|row| match *row {
            Row::Line { idx, old: None } => drawn.file.lines[idx].clone(),
            Row::Line { idx, old: Some(old) } => format!("={}|{}", drawn.file.lines[idx].get(1..).unwrap(), drawn.file.nums[old].0),
            Row::Gap { gap, left } => format!("gap {gap} {left}"),
            Row::Fold(at) => format!("fold {at:?}"),
        }).collect()
    }

    #[test]
    fn a_line_that_only_moved_in_is_drawn_once_and_a_real_change_still_shows() {
        let file = change(&[
            "@@ -1,5 +1,7 @@", " let p;", "-let s = null;", "-open(s);", "-load(u);", "+let s = get();", "+if s {", "+    open(s);", "+\tload(u);", "+}", " end",
        ]);
        let drawn = draw((&file).into(), None, &[], &[], true);
        assert_eq!(shown(&drawn), ["@@ -1,5 +1,7 @@", " let p;", "-let s = null;", "+let s = get();", "+if s {", "=    open(s);|3", "=\tload(u);|4", "+}", " end"]);
        assert_eq!((drawn.hidden, drawn.file.lines == file.lines), (2, true), "the lines themselves stay as they are");
        let shown_again = draw((&file).into(), None, &[], &[0], true);
        assert_eq!((shown(&shown_again), shown_again.hidden), (file.lines.clone(), 0));
        assert_eq!(shown(&draw((&file).into(), None, &[], &[], false)), file.lines);
    }

    #[test]
    fn a_hunk_of_spacing_folds_and_an_added_blank_line_never_does() {
        let first = ["@@ -1,2 +1,2 @@", "-\ta", "-\tb", "+  a", "+  b"];
        let blank = ["@@ -9,1 +9,2 @@", "+", " c"];
        let word = ["@@ -20,1 +21,1 @@", "-a b", "+a c"];
        let all = change(&[first.as_slice(), &blank, &word].concat());
        let drawn = draw((&all).into(), None, &[], &[], true);
        assert_eq!(shown(&drawn), ["fold Some(0)", "@@ -9,1 +9,2 @@", "+", " c", "@@ -20,1 +21,1 @@", "-a b", "+a c"]);
        assert_eq!(drawn.row(1), None, "a folded line has no row, so a jump opens the fold");
        assert_eq!(shown(&draw((&change(&first)).into(), None, &[], &[], true)), ["fold None"]);
        let blank_only = change(&blank);
        assert_eq!(shown(&draw((&blank_only).into(), None, &[], &[], true)), blank_only.lines);
        assert_eq!(spacing_changes(&all.lines), 2);
        assert_eq!((includes(0).as_str(), includes(1).as_str(), includes(3).as_str()), ("", "Includes 1 spacing change", "Includes 3 spacing changes"));
    }

    #[test]
    fn very_long_runs_are_matched_by_position() {
        let many = |sign: char, pad: &str| (0..900).map(|n| format!("{sign}{pad}{n}")).collect::<Vec<_>>();
        let lines: Vec<String> = [many('-', ""), many('+', "  ")].concat();
        let (pairs, joined) = aligned(&lines, 0..1800);
        assert_eq!((pairs.len(), joined.len()), (900, 900));
    }

    #[test]
    fn opened_lines_carry_the_numbers_of_both_sides() {
        let body: Vec<String> = (1..=100).map(|n| format!("line {n}")).collect();
        let file = change(&["@@ -30,2 +30,3 @@", " line 30", "+line 31", " line 32", "@@ -60,1 +61,1 @@", "-old", "+line 61"]);
        let drawn = draw((&file).into(), Some(&body), &[24, 24], &[], false);
        let rows = shown(&drawn);
        assert_eq!((rows[0].as_str(), rows[1].as_str(), rows[24].as_str(), rows[25].as_str()), ("gap 0 5", " line 6", " line 29", "@@ -30,2 +30,3 @@"));
        let after = rows.iter().position(|row| row == " line 33").unwrap();
        assert_eq!((rows[after - 1].as_str(), rows[after + 23].as_str(), rows[after + 24].as_str()), (" line 32", " line 56", "gap 1 4"));
        assert_eq!(rows.last().unwrap(), "gap 2 39");
        let at = drawn.file.lines.iter().position(|line| line == " line 40").unwrap();
        assert_eq!(drawn.file.nums[at], (39, 40));
        let all = draw((&file).into(), Some(&body), &[99, 99, 99], &[], false);
        assert!(!shown(&all).iter().any(|row| row.starts_with("gap")));
        let words: Vec<_> = shown(&all).into_iter().filter(|row| !row.starts_with(['@', '-'])).map(|row| row[1..].to_owned()).collect();
        assert_eq!(words, body, "every line of the file once, in order");
        assert_eq!(header("@@ -0,0 +1,3 @@ fn x()"), Some([1..1, 1..4]));
        assert_eq!(header("@@@ -1 -1 +1 @@@"), None);
    }

    fn repo(dir: &TestDir) -> (String, std::path::PathBuf) {
        let root = dir.0.join("repo");
        std::fs::create_dir_all(&root).unwrap();
        let root = root.canonicalize().unwrap();
        for args in [&["init", "-q", "--template="][..], &["config", "user.name", "t"], &["config", "user.email", "t@t"], &["config", "commit.gpgSign", "false"], &["config", "core.autocrlf", "false"]] {
            git(&root, args);
        }
        (root.to_string_lossy().into_owned(), root)
    }

    fn git(root: &std::path::Path, args: &[&str]) -> String {
        let out = std::process::Command::new("git").current_dir(root).args(args).output().unwrap();
        assert!(out.status.success(), "{args:?}: {}", String::from_utf8_lossy(&out.stderr));
        String::from_utf8(out.stdout).unwrap()
    }

    #[test]
    fn stage_and_discard_take_the_whole_real_hunk_while_spacing_is_hidden() {
        let dir = TestDir::new();
        let (cwd, root) = repo(&dir);
        let before: String = (1..=40).map(|n| format!("row {n}\n")).collect();
        let after = before.replace("row 5\n", "    row 5\n").replace("row 6\n", "    row 6 = new\n").replace("row 7\n", "\trow 7\n").replace("row 30\n", "  row 30\n");
        std::fs::write(root.join("a.rs"), &before).unwrap();
        git(&root, &["add", "-A"]);
        git(&root, &["commit", "-qm", "one"]);
        std::fs::write(root.join("a.rs"), &after).unwrap();
        let whole = git(&root, &["diff", "-U3", "--no-color"]);

        let ctx = egui::Context::default();
        crate::theme::install(&ctx);
        ctx.all_styles_mut(|s| s.animation_time = 0.0);
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(700.0, 900.0));
        let press = |file: &FileChange, staged: bool, name: &'static str| {
            let none = diff::Review::default();
            let mut spot = None;
            let mut asked = None;
            for step in 0..4 {
                let events = spot.map_or(vec![], |pos| match step {
                    1 => vec![egui::Event::PointerMoved(pos)],
                    _ => vec![egui::Event::PointerButton { pos, pressed: step == 2, button: egui::PointerButton::Primary, modifiers: egui::Modifiers::NONE }],
                });
                let mut hot = HashMap::new();
                let _ = ctx.run_ui(egui::RawInput { screen_rect: Some(screen), events, ..Default::default() }, |ui| {
                    let reader = Reader::open(ui, egui::Id::new("slot"), file.into(), None, true);
                    assert!(reader.drawn.as_ref().unwrap().hidden >= 2);
                    let mut hunks = diff::Hunks { staged, split: false, wrap: false, ready: true, navigate: false, review: &none, reader: Some(&reader), asked: None, hot: &mut hot };
                    diff::diff_body(ui, file, egui::Id::new("notes"), true, Some(&mut hunks));
                    asked = hunks.asked.take().or(asked.take());
                });
                spot = hot.get(name).map(|rect| rect.center());
            }
            asked.expect("the button was pressed")
        };
        let target = |file: &FileChange, staged, hunk| Target { root: cwd.clone(), path: "a.rs".into(), renamed_from: None, staged, hunk, seen: file.seen.clone() };

        let view = review_view(&cwd, None).unwrap();
        let file = &view.files[0];
        let diff::Ask::Run(Move::Stage, Some(hunk)) = press(file, false, "stage-hunk") else { panic!("stage was not asked") };
        assert_eq!(hunk, file.hunks[0]);
        review(&target(file, false, Some(hunk)), Move::Stage).unwrap();
        let index = git(&root, &["show", ":a.rs"]);
        assert_eq!(index, before.replace("row 5\n", "    row 5\n").replace("row 6\n", "    row 6 = new\n").replace("row 7\n", "\trow 7\n"));
        assert!(whole.contains(std::str::from_utf8(&file.hunks[0]).unwrap()));

        git(&root, &["reset", "-q"]);
        let view = review_view(&cwd, None).unwrap();
        let file = &view.files[0];
        let diff::Ask::Confirm(Some(hunk)) = press(file, false, "discard-hunk") else { panic!("discard was not asked") };
        assert_eq!(hunk, file.hunks[0]);
        review(&target(file, false, Some(hunk)), Move::Discard).unwrap();
        assert_eq!(std::fs::read_to_string(root.join("a.rs")).unwrap(), before.replace("row 30\n", "  row 30\n"), "the folded hunk was not touched");
    }

    #[test]
    fn lines_are_never_taken_from_another_version_of_the_file() {
        let dir = TestDir::new();
        let (cwd, root) = repo(&dir);
        let body = |word: &str| (1..=60).map(|n| if n == 30 { format!("{word}\r\n") } else { format!("row {n}\r\n") }).collect::<String>();
        std::fs::write(root.join("a.rs"), body("one")).unwrap();
        git(&root, &["add", "-A"]);
        git(&root, &["commit", "-qm", "one"]);
        std::fs::write(root.join("a.rs"), body("two")).unwrap();
        git(&root, &["add", "-A"]);
        std::fs::write(root.join("a.rs"), body("three")).unwrap();
        let view = review_view(&cwd, None).unwrap();
        let known = |file: &FileChange| file.lines.iter().zip(&file.nums).filter(|(_, n)| n.1 > 0).map(|(l, n)| (n.1, l[1..].to_owned())).collect::<Vec<_>>();
        let read = |file: &FileChange, disk| Source::of(&cwd, file, disk).unwrap().read(&known(file));
        for (file, disk, word) in [(&view.staged[0], false, "two"), (&view.files[0], true, "three")] {
            let Text::Lines(lines) = read(file, disk) else { panic!("{word} was not read") };
            assert_eq!((lines.len(), lines[29].as_str(), lines[0].as_str()), (60, word, "row 1"));
        }
        let mut other = known(&view.staged[0]);
        other[3].1 = "three".into();
        assert!(matches!(Source::of(&cwd, &view.staged[0], false).unwrap().read(&other), Text::Unknown));
        std::fs::write(root.join("a.rs"), body("four more")).unwrap();
        assert!(matches!(read(&view.files[0], true), Text::Moved));
        let cut = FileChange { note: Some(crate::git::CUT_NOTE), ..view.files[0].clone() };
        assert!(Source::of(&cwd, &cut, true).is_none());
        let added = FileChange { status: 'A', ..view.files[0].clone() };
        assert!(Source::of(&cwd, &added, true).is_none());
    }

    #[test]
    fn the_warning_is_for_files_where_spacing_has_meaning() {
        assert!(["a/b.py", "x.YAML", "Makefile", "sub/rules.mk"].iter().all(|path| spacing_matters(path)));
        assert!(!["a.rs", "makefile.js", "happy"].iter().any(|path| spacing_matters(path)));
    }
}
