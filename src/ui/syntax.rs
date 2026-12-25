//! Zero-dependency lightweight syntax highlighter for the inline Code editor,
//! built strictly from `theme.rs` palette tokens so dark and light modes stay cohesive.

use crate::theme::p;
use eframe::egui::{self, Color32, FontId, TextFormat, text::LayoutJob};
use std::sync::Arc;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum Lang {
    Rust,
    JsTs,
    Python,
    Json,
    Toml,
    Yaml,
    Shell,
    Go,
    Markup,
    Plain,
}

pub(super) fn detect(path: &str) -> Lang {
    let ext = path.rsplit('.').next().unwrap_or("").to_lowercase();
    match ext.as_str() {
        "rs" | "rust" => Lang::Rust,
        "js" | "jsx" | "ts" | "tsx" | "mjs" | "cjs" | "javascript" | "typescript" => Lang::JsTs,
        "py" | "pyi" | "python" => Lang::Python,
        "json" | "jsonc" => Lang::Json,
        "toml" => Lang::Toml,
        "yaml" | "yml" => Lang::Yaml,
        "sh" | "bash" | "zsh" | "shell" => Lang::Shell,
        "go" | "golang" => Lang::Go,
        "md" | "html" | "xml" | "svg" | "css" | "scss" => Lang::Markup,
        _ => Lang::Plain,
    }
}

pub(super) fn lang_label(lang: Lang) -> &'static str {
    match lang {
        Lang::Rust => "Rust",
        Lang::JsTs => "JS/TS",
        Lang::Python => "Python",
        Lang::Json => "JSON",
        Lang::Toml => "TOML",
        Lang::Yaml => "YAML",
        Lang::Shell => "Shell",
        Lang::Go => "Go",
        Lang::Markup => "Markup",
        Lang::Plain => "Text",
    }
}

fn keywords(lang: Lang) -> &'static [&'static str] {
    match lang {
        Lang::Rust => &[
            "as", "async", "await", "break", "const", "continue", "crate", "dyn", "else", "enum", "extern",
            "false", "fn", "for", "if", "impl", "in", "let", "loop", "match", "mod", "move", "mut", "pub",
            "ref", "return", "self", "Self", "static", "struct", "super", "trait", "true", "type", "unsafe",
            "use", "where", "while",
        ],
        Lang::JsTs => &[
            "as", "async", "await", "break", "case", "catch", "class", "const", "continue", "default", "delete",
            "else", "enum", "export", "extends", "false", "finally", "for", "from", "function", "if", "implements",
            "import", "in", "interface", "let", "new", "null", "of", "return", "static", "super", "switch", "this",
            "throw", "true", "try", "type", "typeof", "undefined", "var", "void", "while", "yield",
        ],
        Lang::Python => &[
            "and", "as", "assert", "async", "await", "break", "class", "continue", "def", "del", "elif", "else",
            "except", "False", "finally", "for", "from", "global", "if", "import", "in", "is", "lambda", "None",
            "nonlocal", "not", "or", "pass", "raise", "return", "True", "try", "while", "with", "yield",
        ],
        Lang::Go => &[
            "break", "case", "chan", "const", "continue", "default", "defer", "else", "fallthrough", "false",
            "for", "func", "go", "goto", "if", "import", "interface", "map", "nil", "package", "range", "return",
            "select", "struct", "switch", "true", "type", "var",
        ],
        Lang::Shell => &[
            "case", "do", "done", "elif", "else", "esac", "export", "fi", "for", "function", "if", "in", "local",
            "return", "set", "then", "unset", "until", "while",
        ],
        Lang::Json | Lang::Toml | Lang::Yaml => &["true", "false", "null"],
        Lang::Markup | Lang::Plain => &[],
    }
}

/// Case-insensitive UTF-8 byte ranges for in-editor find.
pub(super) fn find_matches(text: &str, query: &str) -> Vec<(usize, usize)> {
    let q = query.trim().to_lowercase();
    if q.is_empty() {
        return Vec::new();
    }
    let hay = text.to_lowercase();
    // Only map directly when lowercasing preserved byte length (common ASCII/Latin source code).
    if hay.len() == text.len() {
        let mut out = Vec::new();
        let mut start = 0;
        while let Some(pos) = hay[start..].find(&q) {
            let s = start + pos;
            let e = s + q.len();
            if text.is_char_boundary(s) && text.is_char_boundary(e) {
                out.push((s, e));
            }
            start = s + q.len().max(1);
        }
        return out;
    }
    // Fallback char-by-char scan when Unicode case folding changes byte lengths.
    let q_chars: Vec<char> = q.chars().collect();
    let indices: Vec<(usize, char)> = text.char_indices().collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i + q_chars.len() <= indices.len() {
        let ok = q_chars.iter().enumerate().all(|(k, qc)| indices[i + k].1.to_lowercase().next() == Some(*qc));
        if ok {
            let s = indices[i].0;
            let e = indices.get(i + q_chars.len()).map_or(text.len(), |(p, _)| *p);
            out.push((s, e));
            i += q_chars.len();
        } else {
            i += 1;
        }
    }
    out
}

/// 1-based `(line, col)` for a character offset in `text`.
pub(super) fn cursor_line_col(text: &str, char_idx: usize) -> (usize, usize) {
    let mut line = 1usize;
    let mut col = 1usize;
    for (i, ch) in text.chars().enumerate() {
        if i >= char_idx {
            break;
        }
        if ch == '\n' {
            line += 1;
            col = 1;
        } else {
            col += 1;
        }
    }
    (line, col)
}

fn push_span(job: &mut LayoutJob, text: &str, start: usize, end: usize, font: &FontId, color: Color32, bg: Color32) {
    if start >= end {
        return;
    }
    job.append(&text[start..end], 0.0, TextFormat { font_id: font.clone(), color, background: bg, ..Default::default() });
}

#[allow(clippy::too_many_arguments)]
fn emit_range(
    job: &mut LayoutJob,
    text: &str,
    start: usize,
    end: usize,
    font: &FontId,
    color: Color32,
    matches: &[(usize, usize)],
    active_match: usize,
) {
    if start >= end {
        return;
    }
    if matches.is_empty() {
        push_span(job, text, start, end, font, color, Color32::TRANSPARENT);
        return;
    }
    let mut cursor = start;
    for (idx, &(ms, me)) in matches.iter().enumerate() {
        if me <= cursor {
            continue;
        }
        if ms >= end {
            break;
        }
        let s = ms.max(cursor);
        let e = me.min(end);
        if s > cursor {
            push_span(job, text, cursor, s, font, color, Color32::TRANSPARENT);
        }
        let bg = if idx == active_match { p().soft() } else { p().wash };
        push_span(job, text, s, e, font, p().text, bg);
        cursor = e;
    }
    if cursor < end {
        push_span(job, text, cursor, end, font, color, Color32::TRANSPARENT);
    }
}

fn is_ident_start(b: u8) -> bool {
    b.is_ascii_alphabetic() || b == b'_'
}

fn is_ident_cont(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

type Source<'a> = (&'a str, Lang, &'a FontId, [Color32; 8], &'a [(usize, usize)], usize);

#[derive(Default)]
struct Highlighter;

impl<'a> egui::cache::ComputerMut<Source<'a>, Arc<LayoutJob>> for Highlighter {
    fn compute(&mut self, (text, lang, font, _, matches, active_match): Source<'a>) -> Arc<LayoutJob> {
        Arc::new(highlight_job(text, lang, font.clone(), f32::INFINITY, matches, active_match))
    }
}

/// `highlight_job` without a wrap width, kept while something on screen still asks for it.
pub(super) fn cached_job(ctx: &egui::Context, text: &str, lang: Lang, font: FontId, matches: &[(usize, usize)], active_match: usize) -> Arc<LayoutJob> {
    let t = p();
    let colors = [t.text, t.keyword(), t.good, t.faint, t.bad, t.muted, t.soft(), t.wash];
    ctx.memory_mut(|m| m.caches.cache::<egui::cache::FrameCache<Arc<LayoutJob>, Highlighter>>().get((text, lang, &font, colors, matches, active_match)).clone())
}

/// Build an egui `LayoutJob` with syntax colors from `theme.rs` and optional find highlights.
pub(super) fn highlight_job(
    text: &str,
    lang: Lang,
    font: FontId,
    wrap_width: f32,
    matches: &[(usize, usize)],
    active_match: usize,
) -> LayoutJob {
    let mut job = LayoutJob::default();
    job.wrap.max_width = wrap_width;
    let kw = keywords(lang);
    let bytes = text.as_bytes();
    let len = bytes.len();
    let (c_text, c_kw, c_str, c_cmt, c_num, c_mut) = (p().text, p().keyword(), p().good, p().faint, p().bad, p().muted);
    let slash_cmt = matches!(lang, Lang::Rust | Lang::JsTs | Lang::Go | Lang::Json);
    let hash_cmt = matches!(lang, Lang::Python | Lang::Toml | Lang::Yaml | Lang::Shell);
    let block_cmt = matches!(lang, Lang::Rust | Lang::JsTs | Lang::Go);

    let mut i = 0;
    while i < len {
        let b = bytes[i];
        // Line comments
        if (slash_cmt && b == b'/' && i + 1 < len && bytes[i + 1] == b'/') || (hash_cmt && b == b'#') {
            let start = i;
            while i < len && bytes[i] != b'\n' {
                i += 1;
            }
            emit_range(&mut job, text, start, i, &font, c_cmt, matches, active_match);
            continue;
        }
        // Block comments
        if block_cmt && b == b'/' && i + 1 < len && bytes[i + 1] == b'*' {
            let start = i;
            i += 2;
            while i + 1 < len && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                i += 1;
            }
            i = (i + 2).min(len);
            while !text.is_char_boundary(i) {
                i += 1;
            }
            emit_range(&mut job, text, start, i, &font, c_cmt, matches, active_match);
            continue;
        }
        // Strings
        if b == b'"' || b == b'\'' || (lang == Lang::JsTs && b == b'`') {
            // Avoid treating Rust lifetimes like `'a` as unbounded single-quoted strings.
            if lang == Lang::Rust && b == b'\'' && i + 1 < len && is_ident_start(bytes[i + 1]) && (i + 2 >= len || bytes[i + 2] != b'\'') {
                let start = i;
                i += 1;
                while i < len && is_ident_cont(bytes[i]) {
                    i += 1;
                }
                emit_range(&mut job, text, start, i, &font, c_num, matches, active_match);
                continue;
            }
            let quote = b;
            let start = i;
            i += 1;
            while i < len {
                if bytes[i] == b'\\' && i + 1 < len {
                    i += 2;
                    continue;
                }
                if bytes[i] == quote {
                    i += 1;
                    break;
                }
                if bytes[i] == b'\n' && quote != b'`' && lang != Lang::Python {
                    break;
                }
                i += 1;
            }
            while i < len && !text.is_char_boundary(i) {
                i += 1;
            }
            emit_range(&mut job, text, start, i, &font, c_str, matches, active_match);
            continue;
        }
        // Numbers
        if b.is_ascii_digit() && (i == 0 || !is_ident_cont(bytes[i - 1])) {
            let start = i;
            while i < len && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_' || bytes[i] == b'.') {
                i += 1;
            }
            emit_range(&mut job, text, start, i, &font, c_num, matches, active_match);
            continue;
        }
        // Identifiers / keywords
        if is_ident_start(b) {
            let start = i;
            while i < len && is_ident_cont(bytes[i]) {
                i += 1;
            }
            let word = &text[start..i];
            let color = if kw.contains(&word) {
                c_kw
            } else if i < len && bytes[i] == b'!' && lang == Lang::Rust {
                c_num
            } else {
                c_text
            };
            emit_range(&mut job, text, start, i, &font, color, matches, active_match);
            continue;
        }
        // Plain punctuation / whitespace / UTF-8 run
        let start = i;
        let ch = text[i..].chars().next().unwrap_or(' ');
        i += ch.len_utf8();
        let color = if ch.is_ascii_whitespace() { c_text } else { c_mut };
        emit_range(&mut job, text, start, i, &font, color, matches, active_match);
    }
    job
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_languages_and_finds_matches_and_cursor() {
        assert_eq!(detect("src/main.rs"), Lang::Rust);
        assert_eq!(detect("web/app.tsx"), Lang::JsTs);
        assert_eq!(detect("script.py"), Lang::Python);
        assert_eq!(detect("Cargo.toml"), Lang::Toml);
        assert_eq!(detect("README.txt"), Lang::Plain);
        assert_eq!(lang_label(Lang::Rust), "Rust");

        let sample = "fn alpha() {\n    let Alpha = 42; // α\n}\n";
        let m = find_matches(sample, "alpha");
        assert_eq!(m.len(), 2);
        assert_eq!(&sample[m[0].0..m[0].1], "alpha");
        assert_eq!(&sample[m[1].0..m[1].1], "Alpha");
        assert_eq!(cursor_line_col(sample, 0), (1, 1));
        assert_eq!(cursor_line_col(sample, 13), (2, 1));
        let job = highlight_job(sample, Lang::Rust, FontId::monospace(12.0), f32::INFINITY, &m, 0);
        assert_eq!(job.text, sample);
    }

    #[test]
    fn the_cached_job_is_reused_until_the_text_language_or_find_changes() {
        let ctx = egui::Context::default();
        let font = FontId::monospace(12.0);
        let job = |text: &str, lang, matches: &[(usize, usize)]| cached_job(&ctx, text, lang, font.clone(), matches, 0);
        let first = job("let a = 1;", Lang::Rust, &[]);
        assert!(Arc::ptr_eq(&first, &job("let a = 1;", Lang::Rust, &[])));
        assert_eq!(job("let b = 1;", Lang::Rust, &[]).text, "let b = 1;");
        assert_ne!(job("let a = 1;", Lang::Plain, &[]).sections, first.sections);
        assert_ne!(job("let a = 1;", Lang::Rust, &[(4, 5)]).sections, first.sections);
    }
}
