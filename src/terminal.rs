use crate::theme;
use eframe::egui::{self, Ui};
use egui_term::{BackendSettings, ColorPalette, FontSettings, PtyEvent, TerminalBackend, TerminalFont, TerminalTheme, TerminalView};
use std::sync::mpsc::{Receiver, channel};

pub struct Terminal {
    pub cwd: String,
    pub focused: bool,
    backend: Option<TerminalBackend>,
    events: Receiver<(u64, PtyEvent)>,
    error: Option<String>,
}

impl Terminal {
    pub fn new(ctx: &egui::Context, cwd: &str) -> Self {
        let (tx, events) = channel();
        let settings = BackendSettings {
            shell: std::env::var("SHELL").unwrap_or_else(|_| "/bin/zsh".into()),
            args: vec!["-l".into()],
            working_directory: Some(cwd.into()),
        };
        let (backend, error) = match TerminalBackend::new(0, ctx.clone(), tx, settings) {
            Ok(b) => (Some(b), None),
            Err(e) => (None, Some(format!("Could not start a shell: {e}"))),
        };
        Terminal { cwd: cwd.to_string(), focused: true, backend, events, error }
    }

    /// Type a command into the shell, as if the user had.
    pub fn run(&mut self, command: &str) {
        if let Some(b) = &mut self.backend {
            b.process_command(egui_term::BackendCommand::Write(format!("{command}\n").into_bytes()));
        }
    }

    pub fn show(&mut self, ui: &mut Ui) {
        if let Ok((_, PtyEvent::Exit)) = self.events.try_recv() {
            self.backend = None;
            self.error = Some("Shell exited. Toggle the terminal to start a new one".into());
        }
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
        let palette = ColorPalette {
            background: if ui.ctx().theme() == egui::Theme::Light { "#f4f2ec" } else { "#141311" }.into(),
            foreground: egui::ecolor::HexColor::Hex6(theme::p().text).to_string(),
            ..Default::default()
        };
        let view = TerminalView::new(ui, backend)
            .set_focus(self.focused)
            .set_size(size)
            .set_theme(TerminalTheme::new(Box::new(palette)))
            .set_font(TerminalFont::new(FontSettings { font_type: theme::mono(12.0) }));
        ui.add(view);
    }
}
