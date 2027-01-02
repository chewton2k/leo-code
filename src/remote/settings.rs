use super::{Reach, Remote, validate_choice};
use crate::core::Core;
use crate::state::*;
use crate::theme::{CHAT_SIZES, CHAT_WIDTHS, INTERFACE_FONTS, TRANSCRIPT_FONTS};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::net::IpAddr;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

const STORAGE_TTL: Duration = Duration::from_secs(300);
const ARCHIVED_CAP: usize = 200;
const ON_MAC: &str = "Change on your Mac";

pub(super) type Usage = (Option<u64>, Vec<(String, Option<u64>)>, (usize, u64));

#[derive(Default)]
struct Facts {
    reach: Option<Reach>,
    storage: Option<Usage>,
    programs: HashMap<Provider, (String, bool)>,
}

fn facts(core: &Arc<Core>, remote: &Remote) -> Facts {
    let mut storage = remote.storage.lock().unwrap();
    if storage.0.is_none_or(|at| at.elapsed() > STORAGE_TTL) {
        storage.0 = Some(Instant::now());
        let core = core.clone();
        std::thread::spawn(move || {
            let finished = core.finished_copies(&[]);
            let (data, worktrees) = core.storage_usage();
            let bytes = worktrees.iter().filter(|(path, _)| finished.iter().any(|copy| copy.path == *path)).filter_map(|(_, bytes)| *bytes).sum();
            let usage = (data, worktrees, (finished.len(), bytes));
            if let Some(remote) = core.remote.get() {
                remote.storage.lock().unwrap().1 = Some(usage);
            }
        });
    }
    let programs = Provider::ALL.into_iter().filter_map(|p| core.program(p).map(|program| (p, (program.version.clone(), program.outdated())))).collect();
    Facts { reach: Some(remote.reach()), storage: storage.1.clone(), programs }
}

fn size(bytes: Option<u64>) -> String {
    match bytes {
        Some(bytes) if bytes >= 1 << 30 => format!("{:.1} GiB", bytes as f64 / (1u64 << 30) as f64),
        Some(bytes) => format!("{:.1} MiB", bytes as f64 / (1u64 << 20) as f64),
        None => "Unavailable".into(),
    }
}

fn on_off(on: bool) -> &'static str {
    if on { "On" } else { "Off" }
}

fn locked(label: &str, value: impl Into<String>) -> Value {
    json!({"label": label, "note": ON_MAC, "value": value.into(), "lock": true})
}

fn info(label: &str, note: impl Into<String>, value: impl Into<String>) -> Value {
    json!({"label": label, "note": note.into(), "value": value.into()})
}

fn screen(id: &str, title: &str, summary: impl Into<String>, footer: &str, rows: Vec<Value>) -> Value {
    json!({"id": id, "title": title, "summary": summary.into(), "footer": footer, "rows": rows})
}

pub(crate) fn with_current(offered: &[f32], current: f32, label: impl Fn(f32) -> String) -> Vec<(f32, String)> {
    let mut sizes = offered.to_vec();
    if !sizes.contains(&current) {
        sizes.push(current);
        sizes.sort_by(f32::total_cmp);
    }
    sizes.into_iter().map(|size| (size, label(size))).collect()
}

fn labelled(sizes: &[(f32, String)]) -> Vec<(Value, &str)> {
    sizes.iter().map(|(size, label)| (json!(size), label.as_str())).collect()
}

fn groups(state: &State, facts: &Facts) -> Value {
    let settings = &state.settings;
    let all = serde_json::to_value(settings).unwrap_or_default();
    let toggle = |field: &str, label: &str, note: &str| json!({"field": field, "label": label, "note": note, "value": all[field]});
    let choice = |field: &str, label: &str, note: &str, options: Vec<(Value, &str)>| {
        json!({"field": field, "label": label, "note": note, "value": all[field], "options": options})
    };

    let order = settings.normalized_order();
    let mut providers: Vec<Value> = order
        .iter()
        .enumerate()
        .map(|(at, &p)| info(p.label(), format!("Priority {}", at + 1), on_off(settings.prefs(p).enabled)))
        .collect();
    providers.push(locked("CLI paths & sign-in", ""));
    let enabled = Provider::ALL.into_iter().filter(|&p| settings.prefs(p).enabled).count();

    let reach = match &facts.reach {
        Some(Reach::Listening(_)) => "Connected",
        Some(Reach::Starting(_)) => "Connecting",
        Some(Reach::SignIn(_)) => "Sign in on your Mac",
        Some(Reach::Failed(_)) => "Not connected",
        Some(Reach::Off) | None => "Off",
    };
    let phone = vec![
        locked("Phone access", on_off(settings.remote)),
        info("Status", "Over your tailnet", reach),
        json!({"label": "Pairing token", "note": "Never shown on your phone", "value": "Hidden", "lock": true}),
    ];

    let named = |fonts: &[(&str, &'static str)], saved: &str| fonts.iter().find(|(key, _)| *key == saved).map(|(_, label)| *label);
    let own = named(&TRANSCRIPT_FONTS[1..], &settings.transcript_font);
    let font = own.or_else(|| named(&INTERFACE_FONTS, &settings.interface_font)).unwrap_or(INTERFACE_FONTS[0].1);
    let zooms = with_current(&[0.8, 0.9, 1.0, 1.1, 1.25, 1.5], settings.ui_zoom, |zoom| format!("{:.0}%", zoom * 100.0));
    let sizes = with_current(&CHAT_SIZES, settings.transcript_size, |size| size.to_string());
    let reading = vec![
        choice("ui_zoom", "Everything", "", labelled(&zooms)),
        choice("transcript_font", "Chat font", "", TRANSCRIPT_FONTS.iter().map(|&(key, label)| (json!(key), label)).collect()),
        choice("transcript_size", "Chat text", "", labelled(&sizes)),
        choice("chat_width", "Chat width", "", CHAT_WIDTHS.iter().map(|&(width, label)| (json!(width), label)).collect()),
        choice("send_on_enter", "Send message with", "", vec![(json!(false), "⌘↵"), (json!(true), "Enter")]),
        choice("steer_mid_turn", "While agent is working", "", vec![(json!(false), "Queue"), (json!(true), "Steer")]),
    ];

    let sound = crate::ui::sound_label(settings);
    let notifications = vec![
        toggle("notify", "Notify me", "Banners on your Mac while Leo Code is in the background"),
        toggle("notify_sound", "Play sound", "A macOS tone with each banner"),
        choice("sound_name", "Sound", "", crate::ui::sound_choices(settings).into_iter().map(|(file, label)| (json!(file), label)).collect()),
        toggle("notify_finished", "Agent finishes", "A turn ended with a reply ready"),
        toggle("notify_approval", "Needs approval", "An agent paused for you"),
        toggle("notify_failed", "Agent fails", "An error, crash, or limit"),
        toggle("phone_quiet", "Quiet while I use Leo", "Alerts reach your phone after 2 minutes away"),
    ];
    let alerts = match (settings.notify, settings.notify_sound) {
        (false, _) => "Off".into(),
        (true, false) => "On".into(),
        (true, true) => format!("On · {sound}"),
    };

    let model = model_label(state, &settings.model);
    let effort = effort_label(if settings.effort.is_empty() { "high" } else { &settings.effort });
    let defaults = vec![
        json!({
            "field": "model",
            "label": "Default model",
            "note": "Where new threads start",
            "text": if settings.model == AUTO { model.clone() } else { format!("{model} · {effort}") },
            "value": {"provider": settings.model_provider().name(), "model": settings.model, "effort": settings.effort},
        }),
        json!({"action": "favorites", "label": "Favorites", "value": format!("{} starred", settings.favorite_models.len())}),
        choice("fresh_copies", "New copies start from", "Falls back to your folder when offline", vec![(json!(true), "Latest main"), (json!(false), "This folder")]),
        choice("terse_replies", "Reply style", "Applies to every agent", vec![(json!(true), "Short"), (json!(false), "Standard")]),
        toggle("auto_continue", "Auto-continue plans", "Nudge an agent that stops with open steps"),
    ];

    let freed = state.projects.iter().filter(|p| p.overrides.autonomous == Some(true)).count();
    let freed_threads = state.threads.iter().filter(|t| t.approvals == Some(true)).count();
    let runs = match (settings.autonomous, freed) {
        (true, _) => "Run freely".to_string(),
        (false, 0) if freed_threads == 1 => "Run freely in 1 thread".to_string(),
        (false, 0) if freed_threads > 1 => format!("Run freely in {freed_threads} threads"),
        (false, 0) => "Ask first".to_string(),
        (false, 1) => "Run freely in 1 project".to_string(),
        (false, n) => format!("Run freely in {n} projects"),
    };
    let approvals = if settings.autonomous || freed + freed_threads > 0 {
        let mut row = choice("autonomous", "Command approvals", "Ask first covers every project and thread. Only your Mac can turn Run freely back on.", vec![(json!(false), "Ask first"), (json!(true), "Run freely")]);
        row["value"] = json!(true);
        row
    } else {
        locked("Command approvals", "Ask first")
    };
    let mut permissions = vec![
        approvals,
        locked("Let agents use this Mac", on_off(settings.computer_use)),
        locked("Agents running at once", settings.max_procs.to_string()),
        locked("Worker profiles", format!("{} saved", settings.profiles.len())),
    ];
    permissions.extend(settings.tools.iter().map(|tool| info(&tool.name, "Tool for every agent", on_off(tool.on))));

    let projects: Vec<Value> = state
        .projects
        .iter()
        .map(|p| {
            let notes = [p.archived.then_some("Closed"), (!p.setup.is_empty()).then_some("Setup command set"), p.muted.then_some("Muted")];
            json!({"label": p.name, "note": notes.into_iter().flatten().collect::<Vec<_>>().join(" · "), "value": "", "lock": true})
        })
        .collect();

    let sort = match settings.sidebar_sort {
        SidebarSort::Recent => "Recent",
        SidebarSort::Created => "Newest",
        SidebarSort::Alphabetical => "A–Z",
        SidebarSort::Status => "Status",
        SidebarSort::Manual => "Your order",
    };
    let thread_rows = vec![
        choice("settle_days", "Settle finished threads", "After this long with nothing new. A merged or closed pull request settles at once.", vec![(json!(0), "Never"), (json!(1), "1 day"), (json!(3), "3 days"), (json!(7), "7 days")]),
        choice("sidebar_sort", "Sort by", "", vec![(json!(SidebarSort::Recent), "Recent"), (json!(SidebarSort::Created), "Newest"), (json!(SidebarSort::Alphabetical), "A–Z"), (json!(SidebarSort::Status), "Status"), (json!(SidebarSort::Manual), "Your order")]),
        toggle("row_status", "Status word", ""),
        toggle("row_plan", "Plan progress", ""),
        toggle("row_branch", "Worktree branch", ""),
    ];

    let (total, storage) = match &facts.storage {
        Some((data, worktrees, (finished, freed))) => {
            let total = worktrees.iter().filter_map(|(_, bytes)| *bytes).chain(*data).sum();
            let mut rows = vec![info("Leo data", "", size(*data))];
            if *finished > 0 {
                let copies = if *finished == 1 { "copy" } else { "copies" };
                rows.push(info(&format!("{finished} finished {copies}"), "Remove on your Mac", size(Some(*freed))));
            }
            rows.extend(worktrees.iter().map(|(path, bytes)| {
                let name = Path::new(path).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                info(&name, "Worktree", size(*bytes))
            }));
            rows.push(locked("Clear build files", ""));
            (size(Some(total)), rows)
        }
        None => ("…".into(), vec![info("Calculating storage…", "", "")]),
    };

    let about = vec![
        info("Version", "", env!("CARGO_PKG_VERSION")),
        info("Updates", state.update_status.clone(), if settings.auto_update { "Automatic" } else { "Manual" }),
        info("Threads", "", state.threads.iter().filter(|t| !t.archived && !state.in_side_chat(t)).count().to_string()),
        info("Agent processes", "", state.procs.len().to_string()),
    ];

    let shelved: Vec<&Thread> = state.threads.iter().rev().filter(|t| t.archived && t.parent.is_none() && !t.is_side_chat()).collect();
    let archived: Vec<Value> = shelved
        .iter()
        .take(ARCHIVED_CAP)
        .map(|t| {
            let title = if t.title.is_empty() { &t.name } else { &t.title };
            let place = state.place(t).map_or("", |(name, _)| name);
            info(title, [place, t.provider.short_label()].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" · "), "")
        })
        .collect();

    let schedules: Vec<Value> = state.schedules.iter().filter_map(|task| {
        let project = state.project(&task.project).filter(|p| !p.archived)?;
        Some(info(&task.name, &project.name, on_off(task.enabled)))
    }).collect();

    json!([
        {"label": "Connections", "screens": [
            screen("providers", "Providers", format!("{enabled} of {} on", Provider::ALL.len()), "Change providers on your Mac.", providers),
            screen("phone", "Phone access", reach, "Pairing and access are managed on your Mac.", phone),
        ]},
        {"label": "", "screens": [
            screen("reading", "Reading & layout", format!("{}% · {font}", (settings.ui_zoom * 100.0).round()), "These change Leo Code on your Mac.", reading),
            screen("notifications", "Mac notifications", alerts, "These change notifications on your Mac.", notifications),
        ]},
        {"label": "Agents", "screens": [
            screen("defaults", "Model & defaults", model, "", defaults),
            screen("permissions", "Permissions", runs, "Your phone cannot loosen what agents can do.", permissions),
        ]},
        {"label": "Code", "screens": [
            screen("projects", "Projects", state.projects.len().to_string(), "Add and configure projects on your Mac.", projects),
            screen("schedules", "Scheduled tasks", schedules.len().to_string(), "Manage scheduled tasks on your Mac.", schedules),
            screen("rows", "Thread rows", sort, "These change the sidebar on your Mac.", thread_rows),
        ]},
        {"label": "", "screens": [
            screen("storage", "Storage & cache", total, "Clear storage on your Mac.", storage),
            screen("about", "About", format!("v{}", env!("CARGO_PKG_VERSION")), "", about),
            screen("archived", "Archived", shelved.len().to_string(), "", archived),
        ]},
    ])
}

fn provider_details(state: &State, facts: &Facts) -> Vec<Value> {
    let settings = &state.settings;
    settings
        .normalized_order()
        .into_iter()
        .enumerate()
        .map(|(at, p)| {
            json!({
                "id": p.name(),
                "label": p.label(),
                "short": p.short_label(),
                "enabled": settings.prefs(p).enabled,
                "priority": at + 1,
                "autoSwitch": settings.auto_switch,
                "version": facts.programs.get(&p).map(|(version, _)| version),
                "update": facts.programs.get(&p).is_some_and(|(_, newer)| *newer),
            })
        })
        .collect()
}

fn model(state: &State, facts: &Facts) -> Value {
    json!({
        "api": 1,
        "version": env!("CARGO_PKG_VERSION"),
        "groups": groups(state, facts),
        "providers": provider_details(state, facts),
        "theme": state.settings.theme,
        "background": super::phone_sky(&state.settings.background),
        "backgroundStrength": state.settings.background_strength,
        "accent": crate::theme::accent_id(&state.settings.accent),
        "reduceMotion": state.settings.reduce_motion,
        "steerMidTurn": state.settings.steer_mid_turn,
    })
}

pub(super) fn read(core: &Arc<Core>, remote: &Remote) -> Value {
    let facts = facts(core, remote);
    model(&core.lock(), &facts)
}

fn same_value(a: &Value, b: &Value) -> bool {
    match (a.as_f64(), b.as_f64()) {
        (Some(a), Some(b)) => a as f32 == b as f32,
        _ => a == b,
    }
}

fn apply(state: &mut State, field: &str, value: &Value, was: Option<&Value>) -> Result<Value, u16> {
    if field == "autonomous" && value != &Value::Bool(false) {
        return Err(403);
    }
    let listed = groups(state, &Facts::default());
    let row = listed
        .as_array()
        .into_iter()
        .flatten()
        .flat_map(|g| g["screens"].as_array().into_iter().flatten())
        .flat_map(|s| s["rows"].as_array().into_iter().flatten())
        .find(|row| row["field"] == field)
        .ok_or(403u16)?;
    if was.is_some_and(|was| !same_value(was, &row["value"])) {
        return Err(409);
    }
    if field == "model" {
        let provider: Provider = serde_json::from_value(value["provider"].clone()).map_err(|_| 400u16)?;
        let chosen = value["model"].as_str().ok_or(400u16)?;
        let (chosen, effort) = validate_choice(state, provider, Some(chosen), value.get("effort"), true)?;
        state.settings.model = chosen;
        state.settings.effort = effort.unwrap_or_default();
        return Ok(json!({"provider": value["provider"], "model": state.settings.model, "effort": state.settings.effort}));
    }
    let allowed = match row["options"].as_array() {
        Some(options) => options.iter().map(|o| &o[0]).find(|o| same_value(o, value)).ok_or(400u16)?,
        None => Some(value).filter(|v| v.is_boolean()).ok_or(400u16)?,
    };
    let mut all = serde_json::to_value(&state.settings).map_err(|_| 500u16)?;
    all[field] = allowed.clone();
    state.settings = serde_json::from_value(all).map_err(|_| 400u16)?;
    if field == "autonomous" {
        for project in &mut state.projects {
            project.overrides.autonomous = project.overrides.autonomous.filter(|&freely| !freely);
        }
        for thread in &mut state.threads {
            thread.approvals = thread.approvals.filter(|&freely| !freely);
        }
    }
    Ok(allowed.clone())
}

pub(super) fn change(core: &Arc<Core>, remote: &Remote, body: &Value, peer: IpAddr) -> Result<Value, u16> {
    let field = body["field"].as_str().ok_or(400u16)?;
    let applied = core.update(|st| {
        let applied = apply(st, field, &body["value"], body.get("was"))?;
        core.store.save_meta(st);
        Ok::<Value, u16>(applied)
    })?;
    core.log_event("remote", "", json!({"action": "setting", "field": field, "value": applied, "peer": peer.to_string()}));
    Ok(read(core, remote))
}
