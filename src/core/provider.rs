use super::*;

pub(super) struct Listed<'a> {
    pub(super) codex_live: &'a [String; 3],
    pub(super) codex: &'a [(String, String)],
    pub(super) agy: &'a [(String, String)],
}

const PICTURE_SIDE: u32 = 8000;
const PICTURE_PIXELS: u64 = 200_000_000;

fn shrunk(dir: &std::path::Path, path: &str) -> Option<String> {
    let heavy = std::fs::metadata(path).ok()?.len() > claude::IMAGE_CAP;
    let (wide, tall) = image::image_dimensions(path).unwrap_or((2000, 2000));
    if !heavy && wide.max(tall) <= PICTURE_SIDE || u64::from(wide) * u64::from(tall) > PICTURE_PIXELS {
        return None;
    }
    let side = wide.max(tall).min(2000).to_string();
    let dir = dir.join("attachments");
    std::fs::create_dir_all(&dir).ok()?;
    let out = dir.join(format!("{}.jpg", uuid::Uuid::new_v4()));
    let mut sips = std::process::Command::new("/usr/bin/sips");
    sips.args(["-Z", &side, "-s", "format", "jpeg", path, "--out"]).arg(&out);
    let _ = crate::env::run_capped(&mut sips, std::time::Duration::from_secs(20), 4 << 10);
    let made = std::fs::metadata(&out).is_ok_and(|m| m.len() > 0 && m.len() <= claude::IMAGE_CAP);
    if !made {
        let _ = std::fs::remove_file(&out);
        return None;
    }
    Some(out.to_string_lossy().into_owned())
}

impl Core {
    pub fn load_enabled_usage(self: &Arc<Self>) {
        let enabled = Self::enabled_usage(&self.lock());
        self.load_usage(enabled);
    }

    pub(crate) fn enabled_usage(st: &State) -> [bool; Provider::ALL.len()] {
        Provider::ALL.map(|provider| st.settings.prefs(provider).enabled)
    }

    pub fn load_usage(self: &Arc<Self>, requested: [bool; Provider::ALL.len()]) {
        if cfg!(test) {
            return;
        }
        for (provider, requested) in Provider::ALL.into_iter().zip(requested) {
            if requested && !self.program_held(provider) {
                let read = match provider {
                    Provider::Claude => claude::read_usage,
                    Provider::Codex => codex::read_usage,
                    Provider::Agy => crate::agy::read_usage,
                    Provider::Copilot => crate::copilot::read_usage,
                };
                drop(self.fetch_plan(provider, read));
            }
        }
    }

    pub(super) fn send_turn(self: &Arc<Self>, provider: Provider, thread: &str, turn: u64, text: &str, images: &[String], compact: bool) -> Result<(), String> {
        #[cfg(test)]
        if self.replies.lock().unwrap().is_some() {
            return Ok(());
        }
        let dir = {
            let st = self.lock();
            st.thread(thread).map(|t| thread_dir(&st, t)).unwrap_or_default()
        };
        if !dir.is_empty() && !std::path::Path::new(&dir).is_dir() {
            return Err(format!("This thread's folder is missing: {dir}. Put it back, then try again."));
        }
        let images = &images.iter().map(|path| shrunk(self.store.dir(), path).unwrap_or_else(|| path.clone())).collect::<Vec<_>>();
        match provider {
            Provider::Claude => claude::send(self, thread, turn, text, images),
            Provider::Codex if compact => codex::compact(self, thread, turn),
            Provider::Codex => codex::send(self, thread, turn, text, images),
            Provider::Copilot => crate::copilot::send(self, thread, turn, text, images, compact),
            Provider::Agy => crate::agy::send(self, thread, turn, text, images, compact),
        }
    }

    pub(super) fn deliver(&self, provider: Provider, thread: &str, turn: u64, text: &str) -> Result<(), String> {
        match provider {
            Provider::Claude => claude::steer(self, thread, turn, text),
            Provider::Codex => codex::steer(self, thread, turn, text),
            Provider::Copilot => crate::copilot::steer(self, thread, turn, text),
            Provider::Agy => crate::agy::steer(self, thread, turn, text),
        }
    }

    pub(super) fn send_answer(
        self: &Arc<Self>,
        thread: &str,
        (provider, turn, request): (Provider, u64, String),
        asked: Option<(Vec<Question>, Vec<Vec<String>>)>,
        allow: bool,
        server: Option<Arc<codex::Server>>,
    ) -> bool {
        match (provider, asked) {
            (Provider::Copilot, answers) => crate::copilot::answer(self, thread, turn, &request, allow, answers.map(|(_, a)| a)),
            (Provider::Claude, Some((qs, answers))) => claude::answer_question(self, thread, turn, &request, &qs, &answers),
            (Provider::Codex, Some((qs, answers))) => codex::answer_question(&server.unwrap(), &request, &qs, &answers),
            (Provider::Agy, Some((qs, answers))) => crate::agy::answer_question(self, thread, turn, &request, &qs, &answers),
            (Provider::Claude, None) => claude::answer(self, thread, turn, &request, allow),
            (Provider::Codex, None) => codex::answer(&server.unwrap(), &request, allow),
            (Provider::Agy, None) => crate::agy::answer(self, thread, turn, &request, allow),
        }
    }

    pub(crate) fn expire_stop(self: &Arc<Self>, thread: &str, provider: Provider, turn: u64) {
        if provider != Provider::Codex || !codex::retire_stalled_turn(self, thread, turn) {
            self.end_turn(thread, turn, TurnEnd::StopTimedOut);
        }
    }

    pub(super) fn interrupt(self: &Arc<Self>, thread: &str, provider: Provider, turn: u64) {
        match provider {
            Provider::Claude => {
                let (core, id) = (self.clone(), thread.to_string());
                std::thread::spawn(move || claude::interrupt(&core, &id, turn));
            }
            Provider::Codex => codex::interrupt(self, thread, turn),
            Provider::Copilot => crate::copilot::interrupt(self, thread, turn),
            Provider::Agy => crate::agy::interrupt(self, thread, turn),
        }
    }

    pub(super) fn take_process(&self, provider: Provider, thread: &str) -> Option<u32> {
        match provider {
            Provider::Claude => self.claude.lock().unwrap().remove(thread).map(|p| p.pid),
            Provider::Agy => self.agy.lock().unwrap_or_else(|e| e.into_inner()).remove(thread).map(|p| p.pid),
            Provider::Copilot => self.copilot.lock().unwrap().remove(thread).map(|p| p.pid),
            Provider::Codex => None,
        }
    }

    pub(crate) fn kill_agent(&self, thread: &str) {
        let claude = self.claude.lock().unwrap().remove(thread).map(|p| p.pid);
        let agy = self.agy.lock().unwrap_or_else(|e| e.into_inner()).remove(thread).map(|p| {
            crate::agy::end_commands(self.store.dir(), thread, &p);
            p.pid
        });
        let copilot = self.take_process(Provider::Copilot, thread);
        claude.into_iter().chain(agy).chain(copilot).for_each(kill_group);
    }

    pub(super) fn agent_pids(&self, threads: &[String]) -> Vec<u32> {
        let claude = self.claude.lock().unwrap();
        let agy = self.agy.lock().unwrap_or_else(|e| e.into_inner());
        let copilot = self.copilot.lock().unwrap();
        threads.iter().flat_map(|id| claude.get(id).map(|p| p.pid).into_iter().chain(agy.get(id).map(|p| p.pid)).chain(copilot.get(id).map(|p| p.pid))).collect()
    }

    pub(super) fn end_processes(&self, threads: &[String], mut pids: Vec<u32>) -> Result<(), String> {
        pids.extend(threads.iter().flat_map(|id| {
            let claude = self.claude.lock().unwrap().remove(id).map(|p| p.pid);
            let agy = self.agy.lock().unwrap_or_else(|e| e.into_inner()).remove(id).map(|p| p.pid);
            claude.into_iter().chain(agy).chain(self.take_process(Provider::Copilot, id))
        }));
        pids.iter().for_each(|&pid| kill_group(pid));
        let deadline = Instant::now() + STOP_LIMIT;
        while pids.iter().any(|&pid| group_alive(pid)) {
            if Instant::now() > deadline {
                return Err("its agent is still running".into());
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        Ok(())
    }

    pub(crate) fn reap_claude(&self, limit: Duration) {
        let st = self.lock();
        let focus = self.focus.lock().unwrap();
        self.claude.lock().unwrap().retain(|id, proc| {
            let thread = st.thread(id);
            let unattended = thread.is_some_and(|t| {
                t.is_worker() && t.session.is_some() && t.status == Status::Idle && focus.as_deref() != Some(id.as_str())
            });
            if !thread.is_some_and(Thread::has_running_helpers) && proc.can_reap(limit, unattended, thread.is_some_and(Thread::busy)) {
                kill_group(proc.pid);
                return false;
            }
            true
        });
    }
}

pub(super) fn reset_at(provider: Provider, why: &str, now: i64, codex_reset: Option<i64>, copilot_reset: Option<i64>) -> Option<i64> {
    match provider {
        Provider::Claude => claude::reset_at(why, now),
        Provider::Agy => crate::agy::reset_at(why, now),
        Provider::Codex => codex_reset,
        Provider::Copilot => crate::copilot::reset_at(why, copilot_reset),
    }
}

pub(super) fn resume_at(provider: Provider, why: &str, now: i64, codex_reset: Option<i64>, copilot_reset: Option<i64>) -> Option<i64> {
    let at = reset_at(provider, why, now, codex_reset, copilot_reset);
    match provider {
        // Claude's error only gives the reset to the minute.
        Provider::Claude => at.map(|at| at + 60),
        Provider::Codex | Provider::Agy | Provider::Copilot => at.filter(|at| *at > now),
    }
}

pub(super) fn fallback_model(next: Provider, by_tier: bool, tier: &str, settings: &Settings, listed: Listed) -> (String, String) {
    if by_tier {
        return match next {
            Provider::Claude => {
                let (model, effort) = claude_for_tier(tier);
                (model.to_string(), effort.to_string())
            }
            Provider::Codex => {
                let (model, effort) = codex_for_tier(tier, listed.codex_live, listed.codex);
                (model, effort.to_string())
            }
            Provider::Copilot => ("copilot:auto".into(), String::new()),
            Provider::Agy => agy_for_tier(tier, &settings.agy, listed.agy),
        };
    }
    let prefs = settings.prefs(next);
    let model = if !prefs.model.is_empty() {
        prefs.model.clone()
    } else {
        match next {
            Provider::Claude => "claude-opus-5-6".into(),
            Provider::Codex => listed.codex.first().map(|(id, _)| id.clone()).unwrap_or_else(|| "default".into()),
            Provider::Copilot => "copilot:auto".into(),
            Provider::Agy => listed.agy.first().map(|(id, _)| id.clone()).unwrap_or_else(|| "gemini-helium".into()),
        }
    };
    let unset = if next == Provider::Copilot { "" } else { "high" };
    let effort = if !prefs.effort.is_empty() { prefs.effort.clone() } else { unset.into() };
    (model, effort)
}

pub(super) fn backup_model(provider: Provider, model: &str, settings: &Settings, listed: Listed) -> Option<(String, String)> {
    let below = crate::mcp::lead_rank(provider, model)?.checked_sub(1)?;
    let tier = crate::mcp::TIERS[below.min(crate::mcp::TIERS.len() - 1)];
    let (backup, effort) = match provider {
        Provider::Agy => agy_for_tier(tier, &Default::default(), listed.agy),
        _ => fallback_model(provider, true, tier, settings, listed),
    };
    (backup != "default" && backup != model).then_some((backup, effort))
}

fn agy_for_tier(tier: &str, prefs: &crate::state::ProviderPrefs, listed: &[(String, String)]) -> (String, String) {
    let model = if prefs.model.is_empty() { crate::agy::model_for(tier, listed) } else { prefs.model.clone() };
    let effort = if !prefs.effort.is_empty() {
        prefs.effort.clone()
    } else {
        match tier {
            "small" => "low".into(),
            "large" => "high".into(),
            _ => "medium".into(),
        }
    };
    (model, effort)
}

fn claude_for_tier(tier: &str) -> (&'static str, &'static str) {
    let (_, model, effort) = crate::mcp::route(tier, Some(Provider::Claude), "default")
        .or_else(|_| crate::mcp::route(crate::mcp::DEFAULT_TIER, Some(Provider::Claude), "default"))
        .expect("medium is a valid tier");
    (model, effort)
}

/// Codex's model and effort for a delegation tier (the tier table and model picks of mcp.rs).
/// `live` holds the server's small, mid and top picks; `listed` is the model list.
pub(super) fn codex_for_tier(tier: &str, live: &[String; 3], listed: &[(String, String)]) -> (String, &'static str) {
    let pick = crate::mcp::codex_tier_index(tier)
        .unwrap_or_else(|| crate::mcp::codex_tier_index(crate::mcp::DEFAULT_TIER).expect("medium is a valid tier"));
    let (tier, _, _) = crate::mcp::CODEX_TIERS[pick];
    let model = crate::mcp::tier_model(tier, live[pick].clone(), listed);
    let (_, _, effort) = crate::mcp::route(tier, Some(Provider::Codex), &model).expect("known tier");
    (model, effort)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_picture_too_big_to_send_is_shrunk_and_the_rest_go_as_they_are() {
        let dir = crate::core::tests::TestDir::new();
        std::fs::create_dir_all(&dir.0).unwrap();
        let at = |name: &str| dir.0.join(name).to_string_lossy().into_owned();
        let mut seed = 7u32;
        let noise = image::RgbImage::from_fn(1700, 1300, |_, _| {
            image::Rgb(std::array::from_fn(|_| {
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                (seed >> 24) as u8
            }))
        });
        noise.save(at("big.png")).unwrap();
        image::RgbImage::new(9000, 40).save(at("wide.png")).unwrap();
        image::RgbImage::new(40, 40).save(at("small.png")).unwrap();
        std::fs::write(at("broken.png"), vec![1u8; claude::IMAGE_CAP as usize + 1]).unwrap();
        assert!(std::fs::metadata(at("big.png")).unwrap().len() > claude::IMAGE_CAP);
        for big in ["big.png", "wide.png"] {
            let out = shrunk(&dir.0, &at(big)).expect(big);
            assert!(std::fs::metadata(&out).unwrap().len() <= claude::IMAGE_CAP);
            let (w, h) = image::image_dimensions(&out).unwrap();
            assert_eq!(w.max(h), if big == "big.png" { 1700 } else { 2000 }, "{big}: {w}x{h}");
        }
        for kept in ["small.png", "broken.png", "missing.png"] {
            assert_eq!(shrunk(&dir.0, &at(kept)), None, "{kept}");
        }
        assert_eq!(std::fs::read_dir(dir.0.join("attachments")).unwrap().count(), 2);
    }

    #[test]
    fn each_provider_resumes_at_its_own_reset() {
        let (now, codex) = (1_000_000, Some(1_500_000));
        assert_eq!(resume_at(Provider::Codex, "usage limit", now, codex, None), codex);
        assert_eq!(resume_at(Provider::Codex, "usage limit", now, Some(now), None), None);
        assert_eq!(resume_at(Provider::Agy, "quota exhausted, resets in 1h0m5s", now, codex, None), Some(now + 3605));
        assert_eq!(resume_at(Provider::Agy, "quota exhausted", now, codex, None), None);
        let copilot = |why, reset| resume_at(Provider::Copilot, why, now, codex, reset);
        assert_eq!(copilot(crate::copilot::EXHAUSTED, Some(now + 60)), Some(now + 60));
        assert_eq!(copilot(crate::copilot::EXHAUSTED, Some(0)), None);
        assert_eq!(copilot("Copilot session.error: rate_limit", Some(now + 60)), None);
    }

    #[test]
    fn the_backup_is_the_next_model_down_from_the_one_in_use() {
        let settings = Settings::default();
        let live = ["luna-1".to_string(), "sol-1".to_string(), "astra-1".to_string()];
        let codex = [];
        let backup = |provider, model: &str| {
            backup_model(provider, model, &settings, Listed { codex_live: &live, codex: &codex, agy: &[] }).map(|b| b.0)
        };
        assert_eq!(backup(Provider::Claude, "claude-fable-5-2").as_deref(), Some("claude-opus-5-6"));
        assert_eq!(backup(Provider::Claude, "claude-opus-5-6").as_deref(), Some("claude-sonnet-5-6"));
        assert_eq!(backup(Provider::Claude, "claude-sonnet-5-6").as_deref(), Some("claude-haiku-5-5"));
        assert_eq!(backup(Provider::Claude, "claude-haiku-5-5"), None);
        assert_eq!(backup(Provider::Claude, "default"), None);
        assert_eq!(backup(Provider::Codex, "gpt-9-astra").as_deref(), Some("sol-1"));
        assert_eq!(backup(Provider::Codex, "gpt-9-sol").as_deref(), Some("luna-1"));
        assert_eq!(backup(Provider::Codex, "gpt-9-luna"), None);
    }
}
