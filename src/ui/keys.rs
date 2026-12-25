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
    Sidebar,
    Filter,
    Find,
    PrevPrompt,
    NextPrompt,
    Shortcuts,
    Details,
    SendQueued,
}

pub enum Bound {
    Fixed(&'static str),
    Set(Action, M, Key),
}

const SHIFT_CMD: M = M::COMMAND.plus(M::SHIFT);
const ALT_CMD: M = M::COMMAND.plus(M::ALT);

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
    (Bound::Fixed("⌘Q"), "Hold or press twice to quit"),
    (Bound::Set(Action::Sidebar, M::COMMAND, Key::B), "Toggle sidebar"),
    (Bound::Set(Action::Filter, M::COMMAND, Key::F), "Filter threads and projects"),
    (Bound::Set(Action::Find, SHIFT_CMD, Key::F), "Find in this thread"),
    (Bound::Set(Action::PrevPrompt, ALT_CMD, Key::ArrowUp), "Previous message of yours"),
    (Bound::Set(Action::NextPrompt, ALT_CMD, Key::ArrowDown), "Next message of yours"),
    (Bound::Fixed("Ctrl+Tab"), "Next thread"),
    (Bound::Fixed("Ctrl+Shift+Tab"), "Previous thread"),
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

fn read(text: &str) -> Option<KeyboardShortcut> {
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

fn show(shortcut: KeyboardShortcut) -> String {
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
                (action, chosen.unwrap_or_else(|| default_of(action)))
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
    fn a_shortcut_with_more_modifiers_wins_over_one_it_contains() {
        let keys = Keys::new(&Default::default());
        let ctx = egui::Context::default();
        let press = egui::Event::Key { key: Key::F, physical_key: None, pressed: true, repeat: false, modifiers: SHIFT_CMD };
        let _ = ctx.run_ui(egui::RawInput { events: vec![press], ..Default::default() }, |ui| {
            assert!(!keys.consume(ui.ctx(), Action::Filter));
            assert!(keys.consume(ui.ctx(), Action::Find));
        });
    }
}
