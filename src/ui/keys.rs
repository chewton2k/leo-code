use std::collections::{BTreeMap, HashMap};

use eframe::egui::{self, Key, KeyboardShortcut, Modifiers as M};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Action {
    NewThread,
    OpenProject,
    Waiting,
    Changes,
    Terminal,
    Settings,
    Palette,
    Threads,
    Files,
    Symbols,
    Agents,
    Pulls,
    Issues,
    Sidebar,
    Filter,
    Find,
    PrevPrompt,
    NextPrompt,
    Shortcuts,
    Details,
    SendQueued,
    ThinkMore,
    ThinkLess,
}

pub enum Bound {
    Fixed(&'static str),
    Set(Action, M, Key),
}

const SHIFT_CMD: M = M::COMMAND.plus(M::SHIFT);
const ALT_CMD: M = M::COMMAND.plus(M::ALT);

pub fn caps(keys: &str) -> Vec<&str> {
    if keys.contains('+') {
        return keys.split('+').collect();
    }
    let rest = keys.trim_start_matches(['⌘', '⇧', '⌃', '⌥']);
    let (modifiers, key) = keys.split_at(keys.len() - rest.len());
    let mut out: Vec<&str> = modifiers.char_indices().map(|(at, c)| &modifiers[at..at + c.len_utf8()]).collect();
    if !key.is_empty() {
        out.push(key);
    }
    out
}

pub fn overlay_groups() -> [(&'static str, Vec<&'static (Bound, &'static str)>); 3] {
    let find_action = |action: Action| {
        SHORTCUTS
            .iter()
            .find(|(bound, _)| matches!(bound, Bound::Set(a, ..) if *a == action))
            .expect("every action is listed in SHORTCUTS")
    };
    let find_fixed = |keys: &str| {
        SHORTCUTS
            .iter()
            .find(|(bound, _)| matches!(bound, Bound::Fixed(k) if *k == keys))
            .expect("fixed shortcut is listed in SHORTCUTS")
    };
    [
        (
            "Threads",
            vec![
                find_action(Action::NewThread),
                find_action(Action::Threads),
                find_fixed("Ctrl+Tab"),
                find_fixed("Ctrl+Shift+Tab"),
                find_fixed("⌘1–9"),
                find_action(Action::Waiting),
                find_action(Action::Agents),
                find_action(Action::Filter),
            ],
        ),
        (
            "Window",
            vec![
                find_action(Action::OpenProject),
                find_action(Action::Pulls),
                find_action(Action::Issues),
                find_action(Action::Palette),
                find_action(Action::Changes),
                find_action(Action::Terminal),
                find_action(Action::Sidebar),
                find_action(Action::Settings),
                find_action(Action::Shortcuts),
                find_fixed("⌘Q"),
            ],
        ),
        (
            "In a thread",
            vec![
                find_fixed("⌘↵"),
                find_action(Action::SendQueued),
                find_action(Action::Files),
                find_action(Action::Symbols),
                find_action(Action::Find),
                find_action(Action::PrevPrompt),
                find_action(Action::NextPrompt),
                find_action(Action::ThinkMore),
                find_action(Action::ThinkLess),
                find_action(Action::Details),
                find_fixed("esc"),
            ],
        ),
    ]
}

pub fn shown(keys: &'static str, what: &'static str, send_on_enter: bool) -> (&'static str, &'static str) {
    if send_on_enter && keys == "⌘↵" { ("↵", "Send; ⇧↵ new line; ⌘↵ swaps queue and send now") } else { (keys, what) }
}

pub const SHORTCUTS: &[(Bound, &str)] = &[
    (Bound::Set(Action::NewThread, M::COMMAND, Key::N), "New thread"),
    (Bound::Set(Action::OpenProject, M::COMMAND, Key::O), "Open project"),
    (Bound::Fixed("⌘↵"), "Send, or send now while the agent works"),
    (Bound::Set(Action::SendQueued, M::CTRL, Key::Enter), "Send the next queued message now"),
    (Bound::Fixed("esc"), "Close overlay or settings, or stop the running turn"),
    (Bound::Set(Action::Waiting, M::COMMAND, Key::J), "Next agent waiting for you"),
    (Bound::Set(Action::Changes, M::COMMAND, Key::D), "Changes"),
    (Bound::Set(Action::Terminal, M::CTRL, Key::Backtick), "Terminal"),
    (Bound::Set(Action::Settings, M::COMMAND, Key::Comma), "Settings"),
    (Bound::Set(Action::Palette, M::COMMAND, Key::K), "Command palette"),
    (Bound::Set(Action::Threads, M::COMMAND, Key::T), "Switch thread"),
    (Bound::Set(Action::Files, M::COMMAND, Key::P), "Add a file to the draft"),
    (Bound::Set(Action::Symbols, SHIFT_CMD, Key::O), "Add a symbol to the draft"),
    (Bound::Set(Action::Agents, SHIFT_CMD, Key::A), "Agents overview"),
    (Bound::Set(Action::Pulls, SHIFT_CMD, Key::P), "Pull requests"),
    (Bound::Set(Action::Issues, SHIFT_CMD, Key::I), "Issues"),
    (Bound::Fixed("⌘Q"), "Hold or press twice to quit"),
    (Bound::Set(Action::Sidebar, M::COMMAND, Key::B), "Toggle sidebar"),
    (Bound::Set(Action::Filter, M::COMMAND, Key::F), "Filter threads and projects"),
    (Bound::Set(Action::Find, SHIFT_CMD, Key::F), "Find in this thread"),
    (Bound::Set(Action::PrevPrompt, ALT_CMD, Key::ArrowUp), "Previous message of yours"),
    (Bound::Set(Action::NextPrompt, ALT_CMD, Key::ArrowDown), "Next message of yours"),
    (Bound::Set(Action::ThinkMore, M::SHIFT, Key::ArrowUp), "Think more, while the message is empty"),
    (Bound::Set(Action::ThinkLess, M::SHIFT, Key::ArrowDown), "Think less, while the message is empty"),
    (Bound::Fixed("Ctrl+Tab"), "Next thread"),
    (Bound::Fixed("Ctrl+Shift+Tab"), "Previous thread"),
    (Bound::Fixed("⌘1–9"), "Go to thread 1–9"),
    (Bound::Set(Action::Shortcuts, M::COMMAND, Key::Slash), "Toggle shortcuts"),
    (Bound::Set(Action::Details, M::CTRL, Key::O), "Details: show thinking and tool output"),
];

fn default_of(action: Action) -> KeyboardShortcut {
    SHORTCUTS
        .iter()
        .find_map(|(bound, _)| match bound {
            Bound::Set(a, modifiers, key) if *a == action => Some(KeyboardShortcut::new(*modifiers, *key)),
            _ => None,
        })
        .expect("every action is listed in SHORTCUTS")
}

fn actions() -> impl Iterator<Item = (Action, &'static str)> {
    SHORTCUTS.iter().filter_map(|(bound, what)| match bound {
        Bound::Set(action, ..) => Some((*action, *what)),
        Bound::Fixed(_) => None,
    })
}

pub fn chord(modifiers: M, key: Key) -> KeyboardShortcut {
    let mut kept = M::NONE;
    for (held, flag) in [
        (modifiers.command, M::COMMAND),
        (modifiers.ctrl && (!modifiers.command || modifiers.mac_cmd), M::CTRL),
        (modifiers.alt, M::ALT),
        (modifiers.shift, M::SHIFT),
    ] {
        if held {
            kept = kept.plus(flag);
        }
    }
    KeyboardShortcut::new(kept, key)
}

pub fn write(shortcut: KeyboardShortcut) -> String {
    let m = shortcut.modifiers;
    [(m.command, "cmd"), (m.ctrl, "ctrl"), (m.alt, "alt"), (m.shift, "shift")]
        .into_iter()
        .filter_map(|(held, name)| held.then_some(name))
        .chain([shortcut.logical_key.name()])
        .collect::<Vec<_>>()
        .join("+")
}

pub fn read(text: &str) -> Option<KeyboardShortcut> {
    let mut parts: Vec<&str> = text.split('+').collect();
    let key = Key::from_name(parts.pop()?)?;
    let mut modifiers = M::NONE;
    for part in parts {
        modifiers = modifiers.plus(match part {
            "cmd" => M::COMMAND,
            "ctrl" => M::CTRL,
            "alt" => M::ALT,
            "shift" => M::SHIFT,
            _ => return None,
        });
    }
    Some(KeyboardShortcut::new(modifiers, key))
}

pub fn show(shortcut: KeyboardShortcut) -> String {
    let m = shortcut.modifiers;
    let held: String = [(m.ctrl, "⌃"), (m.alt, "⌥"), (m.shift, "⇧"), (m.command, "⌘")]
        .into_iter()
        .filter_map(|(held, symbol)| held.then_some(symbol))
        .collect();
    let key = match shortcut.logical_key {
        Key::ArrowUp => "↑",
        Key::ArrowDown => "↓",
        Key::ArrowLeft => "←",
        Key::ArrowRight => "→",
        Key::Enter => "↵",
        Key::Backtick => "`",
        Key::Comma => ",",
        Key::Slash => "/",
        key => key.symbol_or_name(),
    };
    format!("{held}{key}")
}

pub fn key_code(key: Key) -> Option<u16> {
    let name = match key {
        Key::Delete => "forwarddelete",
        Key::Minus => "-",
        Key::Quote => "'",
        Key::ArrowUp | Key::ArrowDown | Key::ArrowLeft | Key::ArrowRight => key.name(),
        key => key.symbol_or_name(),
    };
    crate::computer::parse_combo(name).ok().map(|(code, _)| code)
}

fn reserved(shortcut: KeyboardShortcut) -> bool {
    use Key::*;
    let KeyboardShortcut { modifiers: m, logical_key: key } = shortcut;
    let name = key.name();
    let function = name.len() > 1 && name.starts_with('F') && name[1..].parse::<u8>().is_ok();
    if !m.command {
        return !function && (!m.ctrl || name.len() == 1 && name.as_bytes()[0].is_ascii_uppercase() || key == Tab);
    }
    let plain = !m.alt && !m.ctrl;
    plain && (matches!(key, Q | C | V | X | A | Z | S | H | M | Enter | Backspace | Plus | Minus | Equals)
        || matches!(key, Num0 | Num1 | Num2 | Num3 | Num4 | Num5 | Num6 | Num7 | Num8 | Num9)
        || matches!(key, ArrowUp | ArrowDown | ArrowLeft | ArrowRight))
}

pub struct Keys(HashMap<Action, KeyboardShortcut>);

impl Keys {
    pub fn new(saved: &BTreeMap<String, String>) -> Self {
        Keys(actions()
            .map(|(action, _)| {
                let chosen = saved.get(&format!("{action:?}")).and_then(|text| read(text));
                (action, chosen.unwrap_or_else(|| {
                    let usual = default_of(action);
                    let taken = actions().any(|(other, _)| other != action && saved.get(&format!("{other:?}")).and_then(|text| read(text)) == Some(usual));
                    if taken { KeyboardShortcut::new(usual.modifiers.plus(if usual.modifiers.alt { M::CTRL } else { M::ALT }), usual.logical_key) } else { usual }
                }))
            })
            .collect())
    }

    pub fn chord(&self, action: Action) -> KeyboardShortcut {
        self.0[&action]
    }

    pub fn label(&self, action: Action) -> String {
        show(self.chord(action))
    }

    pub fn changed(&self, action: Action) -> bool {
        self.chord(action) != default_of(action)
    }

    pub fn default_chord(action: Action) -> KeyboardShortcut {
        default_of(action)
    }

    pub fn refusal(&self, action: Action, wanted: KeyboardShortcut) -> Option<String> {
        if wanted != default_of(action) && reserved(wanted) {
            return Some(format!("{} is kept for typing, the system or the terminal. Use ⌘ with another key.", show(wanted)));
        }
        actions()
            .find(|&(other, _)| other != action && self.chord(other) == wanted)
            .map(|(_, what)| format!("{} is already used by \"{what}\".", show(wanted)))
    }

    pub fn taken(&self, wanted: KeyboardShortcut) -> bool {
        let KeyboardShortcut { modifiers: m, logical_key: key } = wanted;
        let kept = m.command || m.ctrl && !m.alt && (!m.shift || key == Key::Tab);
        kept && reserved(wanted) || self.0.values().any(|chord| *chord == wanted)
    }

    pub fn consume(&self, ctx: &egui::Context, action: Action) -> bool {
        let wanted = self.chord(action);
        let held = |m: M| u8::from(m.command) + u8::from(m.ctrl) + u8::from(m.alt) + u8::from(m.shift);
        ctx.input_mut(|i| {
            let claimed = i.events.iter().any(|event| {
                let egui::Event::Key { key, pressed: true, modifiers, .. } = event else { return false };
                *key == wanted.logical_key
                    && self.0.values().any(|other| {
                        other.logical_key == *key && held(other.modifiers) > held(wanted.modifiers) && modifiers.matches_logically(other.modifiers)
                    })
            });
            !claimed && i.consume_shortcut(&wanted)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_shortcuts_are_unique_and_survive_saving() {
        let keys = Keys::new(&Default::default());
        for (action, what) in actions() {
            assert_eq!(keys.refusal(action, keys.chord(action)), None, "{what}");
            assert_eq!(read(&write(keys.chord(action))), Some(keys.chord(action)), "{what}");
        }
        assert_eq!(keys.label(Action::Symbols), "⇧⌘O");
        assert_eq!(keys.label(Action::PrevPrompt), "⌥⌘↑");
        assert_eq!(keys.label(Action::Terminal), "⌃`");
        assert_eq!((keys.label(Action::ThinkMore), keys.label(Action::ThinkLess)), ("⇧↑".to_owned(), "⇧↓".to_owned()));
        assert!(keys.refusal(Action::Changes, chord(M::SHIFT, Key::ArrowLeft)).is_some());
    }

    #[test]
    fn a_saved_shortcut_replaces_the_default_and_bad_ones_are_refused() {
        let saved = BTreeMap::from([("NewThread".to_owned(), "cmd+shift+N".to_owned()), ("Changes".to_owned(), "nonsense".to_owned())]);
        let keys = Keys::new(&saved);
        assert_eq!(keys.label(Action::NewThread), "⇧⌘N");
        assert!(keys.changed(Action::NewThread));
        assert_eq!(keys.label(Action::Changes), "⌘D");
        assert!(keys.refusal(Action::Changes, chord(M::COMMAND, Key::K)).unwrap().contains("Command palette"));
        assert!(keys.refusal(Action::Changes, chord(M::COMMAND, Key::C)).is_some());
        assert!(keys.refusal(Action::Changes, chord(M::NONE, Key::G)).is_some());
        assert!(keys.refusal(Action::Changes, chord(M::CTRL, Key::R)).is_some());
        assert_eq!(keys.refusal(Action::Changes, chord(M::NONE, Key::F5)), None);
        assert_eq!(keys.refusal(Action::Changes, chord(SHIFT_CMD, Key::D)), None);
    }

    #[test]
    fn a_saved_shortcut_keeps_its_keys_when_another_action_defaults_to_them() {
        let saved = BTreeMap::from([("Palette".to_owned(), "cmd+shift+P".to_owned())]);
        let keys = Keys::new(&saved);
        assert_eq!((keys.label(Action::Palette), keys.label(Action::Pulls)), ("⇧⌘P".to_owned(), "⌥⇧⌘P".to_owned()));
        assert_eq!(keys.label(Action::Issues), "⇧⌘I");
    }

    #[test]
    fn a_shortcut_with_more_modifiers_wins_over_one_it_contains() {
        let keys = Keys::new(&Default::default());
        let ctx = egui::Context::default();
        let press = egui::Event::Key { key: Key::F, physical_key: None, pressed: true, repeat: false, modifiers: SHIFT_CMD };
        let _ = ctx.run_ui(egui::RawInput { events: vec![press], ..Default::default() }, |ui| {
            assert!(!keys.consume(ui.ctx(), Action::Filter));
            assert!(keys.consume(ui.ctx(), Action::Find));
        });
    }

    #[test]
    fn overlay_groups_cover_every_shortcut_once() {
        let groups = overlay_groups();
        assert_eq!(groups.iter().map(|(name, _)| *name).collect::<Vec<_>>(), ["Threads", "Window", "In a thread"]);
        let total: usize = groups.iter().map(|(_, list)| list.len()).sum();
        assert_eq!(total, SHORTCUTS.len());
        for (bound, what) in SHORTCUTS {
            let count = groups
                .iter()
                .flat_map(|(_, list)| list.iter())
                .filter(|(b, w)| {
                    *w == *what
                        && match (b, bound) {
                            (Bound::Fixed(a), Bound::Fixed(b)) => a == b,
                            (Bound::Set(a, ..), Bound::Set(b, ..)) => a == b,
                            _ => false,
                        }
                })
                .count();
            assert_eq!(count, 1, "{what}");
        }
        assert_eq!(caps("⇧⌘O"), ["⇧", "⌘", "O"]);
        assert_eq!(caps("⌃`"), ["⌃", "`"]);
        assert_eq!(caps("Ctrl+Shift+Tab"), ["Ctrl", "Shift", "Tab"]);
        assert_eq!(caps("esc"), ["esc"]);
    }
}
