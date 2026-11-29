use crate::theme;
use eframe::egui::{self, Event, Key, Modifiers, Ui};
use egui_term::{BackendCommand, BackendSettings, ColorPalette, FontSettings, PtyEvent, TerminalBackend, TerminalFont, TerminalMode, TerminalTheme, TerminalView};
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

pub struct Terminal {
    pub cwd: String,
    pub focused: bool,
    backend: Option<TerminalBackend>,
    events: Receiver<(u64, PtyEvent)>,
    error: Option<String>,
    started_at: Instant,
}

impl Terminal {
    pub fn new(ctx: &egui::Context, cwd: &str) -> Self {
        let started_at = Instant::now();
        let (tx, events) = channel();
        let settings = BackendSettings {
            // A desktop launch can have no TERM. Set it for this PTY's shell only.
            shell: "/usr/bin/env".into(),
            args: vec!["TERM=xterm-256color".into(), std::env::var("SHELL").unwrap_or_else(|_| "/bin/zsh".into()), "-l".into()],
            working_directory: Some(cwd.into()),
        };
        let (backend, error) = match TerminalBackend::new(0, ctx.clone(), tx, settings) {
            Ok(b) => (Some(b), None),
            Err(e) => (None, Some(format!("Could not start a shell: {e}"))),
        };
        Terminal { cwd: cwd.to_string(), focused: true, backend, events, error, started_at }
    }

    /// Type a command into the shell, as if the user had.
    pub fn run(&mut self, command: &str) {
        if let Some(b) = &mut self.backend {
            b.process_command(BackendCommand::Write(format!("{command}\n").into_bytes()));
        }
    }

    pub fn failed_to_start(&self) -> bool {
        self.backend.is_none()
    }

    pub fn exited(&mut self) -> bool {
        for (_, event) in self.events.try_iter() {
            match event {
                // shortcut: use observation time until PTY events carry an exit timestamp.
                PtyEvent::ChildExit(status) if !status.success() && self.started_at.elapsed() < Duration::from_secs(2) => {
                    self.error = Some(format!("Shell startup failed ({status}). Check startup files."));
                }
                PtyEvent::Exit => return true,
                _ => {}
            }
        }
        false
    }

    pub fn startup_error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    pub fn show(&mut self, ui: &mut Ui, allow_keyboard: bool) {
        let Some(backend) = &mut self.backend else {
            ui.label(egui::RichText::new(self.error.as_deref().unwrap_or("")).color(theme::p().faint));
            return;
        };
        let size = ui.available_size();
        let rect = egui::Rect::from_min_size(ui.cursor().min, size);
        let (pressed, pos) = ui.input(|i| (i.pointer.any_pressed(), i.pointer.interact_pos()));
        if pressed && let Some(p) = pos {
            self.focused = rect.contains(p);
        }
        let take_focus = self.focused && allow_keyboard && !egui::Popup::is_any_open(ui.ctx())
            && ui.memory(|m| m.top_modal_layer().is_none());
        let palette = ColorPalette {
            background: egui::ecolor::HexColor::Hex6(theme::p().terminal_bg).to_string(),
            foreground: egui::ecolor::HexColor::Hex6(theme::p().text).to_string(),
            ..Default::default()
        };
        let view = TerminalView::new(ui, backend)
            .set_focus(take_focus)
            .set_size(size)
            .set_theme(TerminalTheme::new(Box::new(palette)))
            .set_font(TerminalFont::new(FontSettings { font_type: theme::mono(12.0) }));
        let response = ui.add(view);
        if !response.has_focus() {
            return;
        }
        ui.memory_mut(|m| m.set_focus_lock_filter(response.id, egui::EventFilter {
            tab: true, horizontal_arrows: true, vertical_arrows: true, escape: true,
        }));
        // shortcut: forward common shell keys until egui_term separates keyboard focus from mouse hover.
        if !response.contains_pointer() {
            let (events, modifiers) = ui.input(|i| (i.events.clone(), i.modifiers));
            let app_cursor = backend.last_content().terminal_mode.contains(TerminalMode::APP_CURSOR);
            for event in events {
                let input = match event {
                    Event::Copy if cfg!(target_os = "macos") || modifiers.shift => {
                        ui.ctx().copy_text(backend.selectable_content());
                        continue;
                    }
                    Event::Copy => vec![3],
                    Event::Paste(text) if cfg!(target_os = "macos") || modifiers.shift => text.into_bytes(),
                    Event::Paste(_) => vec![22],
                    Event::Text(text) => text.into_bytes(),
                    Event::Key { key, pressed: true, modifiers, .. } => key_bytes(key, modifiers, app_cursor),
                    _ => continue,
                };
                if !input.is_empty() {
                    backend.process_command(BackendCommand::Write(input));
                }
            }
        }
    }
}

fn key_bytes(key: Key, modifiers: Modifiers, app_cursor: bool) -> Vec<u8> {
    if modifiers.mac_cmd {
        return vec![];
    }
    if modifiers.ctrl && !modifiers.alt && let [letter @ b'A'..=b'Z'] = key.name().as_bytes() {
        return vec![letter - b'A' + 1];
    }
    let sequence = match key {
        Key::Enter => "\r",
        Key::Tab if modifiers.shift => "\x1b[Z",
        Key::Tab => "\t",
        Key::Escape => "\x1b",
        Key::Backspace if modifiers.alt => "\x1b\x7f",
        Key::Backspace => "\x7f",
        Key::Insert => "\x1b[2~",
        Key::Delete => "\x1b[3~",
        Key::PageUp => "\x1b[5~",
        Key::PageDown => "\x1b[6~",
        Key::ArrowUp | Key::ArrowDown | Key::ArrowRight | Key::ArrowLeft | Key::Home | Key::End => {
            let end = match key {
                Key::ArrowUp => b'A', Key::ArrowDown => b'B', Key::ArrowRight => b'C', Key::ArrowLeft => b'D',
                Key::Home => b'H', _ => b'F',
            };
            let modifier = u8::from(modifiers.shift) + 2 * u8::from(modifiers.alt) + 4 * u8::from(modifiers.ctrl);
            if modifier != 0 {
                return vec![27, b'[', b'1', b';', b'1' + modifier, end];
            }
            return vec![27, if app_cursor { b'O' } else { b'[' }, end];
        }
        _ => "",
    };
    sequence.as_bytes().to_vec()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn focused_terminal_keys_send_shell_controls_without_hover() {
        assert_eq!(key_bytes(Key::C, Modifiers::CTRL, false), b"\x03");
        assert_eq!(key_bytes(Key::C, Modifiers::MAC_CMD | Modifiers::COMMAND, false), b"");
        assert_eq!(key_bytes(Key::Backspace, Modifiers::NONE, false), b"\x7f");
        assert_eq!(key_bytes(Key::Delete, Modifiers::NONE, false), b"\x1b[3~");
        assert_eq!(key_bytes(Key::ArrowLeft, Modifiers::NONE, true), b"\x1bOD");
        assert_eq!(key_bytes(Key::ArrowLeft, Modifiers::ALT, false), b"\x1b[1;3D");
        assert_eq!(key_bytes(Key::A, Modifiers::NONE, false), b"");
    }

    #[test]
    fn terminal_keeps_keyboard_input_after_the_pointer_leaves() {
        use std::os::unix::process::ExitStatusExt;

        let ctx = egui::Context::default();
        let (tx, events) = channel();
        let backend = TerminalBackend::new(0, ctx.clone(), tx, BackendSettings {
            shell: "/bin/sh".into(),
            args: vec!["-c".into(), "stty -echo -icanon && printf 'READY\\n' && exec cat -v".into()],
            working_directory: None,
        }).unwrap();
        let mut terminal = Terminal { cwd: "/".into(), focused: true, backend: Some(backend), events, error: None, started_at: Instant::now() };
        let frame = |terminal: &mut Terminal, events| {
            let _ = ctx.run_ui(egui::RawInput { events, screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(600.0, 400.0))), ..Default::default() }, |ui| {
                ui.set_max_size(egui::vec2(300.0, 150.0));
                terminal.show(ui, true);
            });
        };
        let wait_for = |terminal: &mut Terminal, text: &str| {
            let until = Instant::now() + Duration::from_secs(2);
            while Instant::now() < until {
                let grid = &terminal.backend.as_mut().unwrap().sync().grid;
                if grid.display_iter().map(|cell| cell.c).collect::<String>().contains(text) {
                    return true;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            false
        };
        let press = |key, modifiers| Event::Key { key, physical_key: Some(key), pressed: true, repeat: false, modifiers };
        frame(&mut terminal, vec![Event::PointerMoved(egui::pos2(40.0, 40.0))]);
        assert!(wait_for(&mut terminal, "READY"));
        frame(&mut terminal, vec![
            Event::PointerMoved(egui::pos2(500.0, 300.0)), Event::Text("x".into()),
            press(Key::Backspace, Modifiers::NONE), press(Key::Delete, Modifiers::NONE),
        ]);
        assert!(wait_for(&mut terminal, "x^?^[[3~"));
        frame(&mut terminal, vec![press(Key::C, Modifiers::CTRL)]);
        let until = Instant::now() + Duration::from_secs(2);
        while let Ok((_, event)) = terminal.events.recv_timeout(until.saturating_duration_since(Instant::now())) {
            if let PtyEvent::ChildExit(status) = event {
                assert_eq!(status.signal(), Some(libc::SIGINT));
                return;
            }
        }
        panic!("Ctrl+C did not interrupt the foreground program");
    }

    #[test]
    fn only_a_shell_exit_dismisses_the_terminal() {
        let (tx, events) = channel();
        let mut terminal = Terminal {
            cwd: "/".into(), focused: false, backend: None, events, error: Some("Shell failed to start".into()), started_at: Instant::now(),
        };
        assert!(terminal.failed_to_start());
        tx.send((0, PtyEvent::Wakeup)).unwrap();
        assert!(!terminal.exited());
        tx.send((0, PtyEvent::Exit)).unwrap();
        assert!(terminal.exited());
    }

    #[test]
    fn early_nonzero_exit_is_explained_when_pty_exit_arrives() {
        use std::os::unix::process::ExitStatusExt;
        use std::process::ExitStatus;

        let (tx, events) = channel();
        let mut terminal = Terminal { cwd: "/".into(), focused: false, backend: None, events, error: None, started_at: Instant::now() };
        tx.send((0, PtyEvent::ChildExit(ExitStatus::from_raw(7 << 8)))).unwrap();
        assert!(!terminal.exited());
        tx.send((0, PtyEvent::Exit)).unwrap();
        assert!(terminal.exited());
        assert!(terminal.startup_error().unwrap().contains("exit status: 7"));
    }
}
