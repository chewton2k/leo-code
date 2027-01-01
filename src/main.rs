mod ui;
mod agy;
mod asked;
mod chats;
mod claude;
mod codex;
mod copilot;
mod compact;
mod computer;
mod confine;
mod core;
mod draft;
mod driver;
#[cfg(test)]
mod e2e;
mod env;
mod git;
mod git_log;
mod github;
mod mac;
mod machine;
mod mcp;
mod memory;
mod remote;
mod gate;
mod graph;
mod search;
mod keychain;
mod skills;
mod state;
mod store;
mod terminal;
mod theme;
mod tools;
mod trackers;
mod update;
mod usage_log;
mod viewed;

use eframe::egui;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

fn main() -> eframe::Result {
    // Internal modes run by the Claude Bash hook; they never open a window.
    if let Some(code) = compact::cli(&std::env::args_os().skip(1).collect::<Vec<_>>()) {
        std::process::exit(code);
    }
    machine::record(std::env::var("HOME").unwrap_or_else(|_| "/".into()));
    let prev_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let msg = info
            .payload()
            .downcast_ref::<&str>()
            .copied()
            .or_else(|| info.payload().downcast_ref::<String>().map(String::as_str))
            .unwrap_or("panic");
        let loc = info.location().map(|l| format!("{}:{}", l.file(), l.line())).unwrap_or_default();
        store::Store::log_panic(&store::Store::default_dir(), msg, &loc);
        prev_hook(info);
    }));
    let size = std::env::var("LEO_SIZE").ok().and_then(|s| {
        let (w, h) = s.split_once('x')?;
        Some([w.parse().ok()?, h.parse().ok()?])
    });
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Leo Code")
            // eframe sets the Dock icon at runtime, replacing the bundle's with its own unless given one.
            .with_icon(eframe::icon_data::from_png_bytes(include_bytes!("../assets/icon.png")).expect("assets/icon.png is a valid PNG"))
            .with_inner_size(size.unwrap_or([1200.0, 780.0]))
            .with_min_inner_size([760.0, 480.0])
            // Content runs under a transparent title bar, as in leo notes.
            .with_fullsize_content_view(true)
            .with_titlebar_shown(false)
            .with_title_shown(false)
            .with_fullscreen(std::env::var("LEO_FULLSCREEN").is_ok())
            // Scripted runs stay on top: macOS stops painting an occluded window, so shots would go stale.
            .with_window_level(if std::env::var("LEO_SCRIPT").is_ok() {
                egui::WindowLevel::AlwaysOnTop
            } else {
                egui::WindowLevel::Normal
            }),
        wgpu_options: eframe::egui_wgpu::WgpuConfiguration {
            surface: eframe::egui_wgpu::SurfaceConfig {
                desired_maximum_frame_latency: Some(1),
                ..eframe::egui_wgpu::SurfaceConfig::LOW_LATENCY
            },
            wgpu_setup: eframe::egui_wgpu::WgpuSetup::CreateNew(eframe::egui_wgpu::WgpuSetupCreateNew {
                instance_descriptor: eframe::wgpu::InstanceDescriptor {
                    backends: eframe::wgpu::Backends::PRIMARY,
                    ..eframe::wgpu::InstanceDescriptor::new_without_display_handle()
                },
                power_preference: eframe::wgpu::PowerPreference::LowPower,
                ..eframe::egui_wgpu::WgpuSetupCreateNew::without_display_handle()
            }),
            ..Default::default()
        },
        ..Default::default()
    };
    let restart = Arc::new(Mutex::new(None::<PathBuf>));
    eframe::run_native(
        "Leo Code",
        options,
        Box::new(|cc| {
            mac::clear_native_quit_shortcut();
            cc.egui_ctx.options_mut(|options| options.quit_shortcuts.clear());
            theme::install(&cc.egui_ctx);
            ui::watch_notification_clicks(&cc.egui_ctx);
            let ctx = cc.egui_ctx.clone();
            let dir = store::Store::default_dir();
            let store = store::Store::open(dir.clone());
            let lock = store.lock()?;
            let started = std::time::SystemTime::now();
            let core = core::Core::new(store, move || ctx.request_repaint_after(std::time::Duration::from_millis(33)));
            ui::watch_quit(&cc.egui_ctx, &core);
            let cleanup = core.clone();
            std::thread::spawn(move || {
                cleanup.reconcile_storage(started);
                cleanup.refresh_repos();
            });
            if let Err(e) = mcp::start(&core, dir.join("mcp")) {
                eprintln!("leo: {e}");
            }
            remote::start(&core);
            core.load_enabled_usage();
            core::schedule::start(&core);
            core::pulls::start(&core);
            let mut app = ui::App::new(core, lock, restart.clone());
            app.check_providers(&cc.egui_ctx);
            Ok(Box::new(app))
        }),
    )?;
    // The old instance must release the data directory lock before the new one starts.
    if let Some(bundle) = restart.lock().unwrap().take() {
        match std::process::Command::new("/usr/bin/open").arg("-n").arg(bundle).status() {
            Ok(status) if status.success() => {}
            result => eprintln!("leo: could not reopen the updated app: {result:?}"),
        }
    }
    Ok(())
}
