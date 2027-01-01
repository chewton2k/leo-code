use crate::state::{Provider, State, Thread, effort_label};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub const ON: &str = "on";
pub const SPEED: &str = "speed";
pub const FAST: &str = "fast";
pub const ULTRACODE: &str = "ultracode";
pub const CYBER: &str = "cyber";
pub const CONTEXT: &str = "context";

pub type Picks = BTreeMap<String, String>;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Choice {
    pub id: String,
    pub label: String,
    pub note: String,
}

impl Choice {
    pub fn new(id: &str, label: &str, note: &str) -> Self {
        Choice { id: id.into(), label: label.into(), note: note.into() }
    }

    pub fn level(id: &str, note: &str) -> Self {
        Choice::new(id, &effort_label(id), note)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Extra {
    pub id: String,
    pub label: String,
    pub note: String,
    pub choices: Vec<Choice>,
    pub default: String,
}

impl Extra {
    pub fn accepts(&self, value: &str) -> bool {
        if self.choices.is_empty() { matches!(value, "" | ON) } else { self.choices.iter().any(|c| c.id == value) }
    }

    pub fn value(&self, picks: &Picks) -> String {
        picks.get(&self.id).filter(|value| self.accepts(value)).unwrap_or(&self.default).clone()
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Offer {
    pub efforts: Vec<Choice>,
    pub default: String,
    pub extras: Vec<Extra>,
}

pub fn ultracode(picks: &Picks) -> bool {
    picks.get(ULTRACODE).is_some_and(|value| value == ON)
}

pub fn claude(model: &str) -> Vec<Extra> {
    let mut extras = vec![];
    if ["claude-fable-5-2", "claude-opus-5-5", "claude-opus-5"].contains(&model) {
        extras.push(Extra {
            id: SPEED.into(),
            label: "Speed".into(),
            choices: vec![Choice::new("standard", "Standard", ""), Choice::new(FAST, "Fast", "Faster replies that use up your plan or credits sooner")],
            default: "standard".into(),
            ..Default::default()
        });
    }
    let works = ["claude-opus-5", "claude-opus-4-8", "claude-sonnet-5-5", "claude-sonnet-5-6", "claude-haiku-5-5", "claude-fable-5"];
    if works.iter().any(|known| model.starts_with(known)) {
        extras.push(Extra {
            id: ULTRACODE.into(),
            label: "Ultracode".into(),
            note: "Thinks at Extra High and splits big work among several agents. Uses more of your plan.".into(),
            ..Default::default()
        });
    }
    extras
}

fn refused(t: &Thread) -> Vec<&'static str> {
    let foreign = t.fixing() || t.on_fork();
    let alone = foreign || t.walled || t.leads_only_through_leo();
    [(ULTRACODE, alone), (CYBER, foreign)].into_iter().filter(|(_, no)| *no).map(|(id, _)| id).collect()
}

fn allowed(t: &Thread, mut extras: Vec<Extra>) -> Vec<Extra> {
    let refused = refused(t);
    extras.retain(|extra| !refused.contains(&extra.id.as_str()));
    extras
}

pub fn picks(t: &Thread, offered: Vec<Extra>) -> Picks {
    let none = Picks::new();
    let own = if t.auto { &none } else { &t.options };
    allowed(t, offered).into_iter().map(|extra| (extra.id.clone(), extra.value(own))).collect()
}

impl State {
    pub fn offer(&self, provider: Provider, model: &str) -> Offer {
        let plain = || provider.efforts().iter().map(|id| Choice::level(id, "")).collect();
        match provider {
            Provider::Claude => Offer { efforts: plain(), extras: claude(model), ..Default::default() },
            Provider::Copilot => crate::copilot::offer(self, model),
            Provider::Codex | Provider::Agy => self.offers.get(model).cloned().unwrap_or_else(|| Offer { efforts: plain(), ..Default::default() }),
        }
    }

    pub fn extras_for(&self, t: &Thread) -> Vec<Extra> {
        self.extras_with(t, t.provider, t.run_model())
    }

    pub fn extras_with(&self, t: &Thread, provider: Provider, model: &str) -> Vec<Extra> {
        let refused = self.refused(t);
        self.offer(provider, model).extras.into_iter().filter(|extra| !refused.contains(&extra.id.as_str())).collect()
    }

    pub fn refused(&self, t: &Thread) -> Vec<&'static str> {
        if crate::core::from_fork(self, &t.id) { vec![ULTRACODE, CYBER] } else { refused(t) }
    }

    pub fn picks_for(&self, t: &Thread) -> Picks {
        picks(t, self.extras_for(t))
    }

    pub fn picks_on(&self, thread: &str, provider: Provider, model: &str) -> Picks {
        let own = self.thread(thread).filter(|t| t.provider == provider && t.model == model && !t.auto);
        own.map_or_else(|| self.last_picks(model), |t| t.options.clone())
    }

    pub fn fit_run_effort(&self, t: &mut Thread) {
        if !self.offers.contains_key(t.run_model()) {
            return;
        }
        let fit = |effort: &str| self.fit_effort(t.provider, t.run_model(), effort);
        let (own, backup) = (t.effort.as_deref().map(fit), t.overload.backup.as_ref().map(|(_, effort)| fit(effort)));
        t.effort = own.filter(|effort| !effort.is_empty());
        if let (Some((_, effort)), Some(fit)) = (&mut t.overload.backup, backup) {
            *effort = fit;
        }
    }

    pub fn level_word(&self, t: &Thread) -> Option<String> {
        if ultracode(&self.picks_for(t)) { Some("Ultracode".into()) } else { t.effort.as_deref().filter(|effort| !effort.is_empty()).map(effort_label) }
    }

    pub fn draft_picks(&self, provider: Provider, model: &str) -> Picks {
        let last = self.last_picks(model);
        self.offer(provider, model).extras.into_iter().map(|extra| (extra.id.clone(), extra.value(&last))).collect()
    }

    pub fn last_picks(&self, model: &str) -> Picks {
        self.settings.model_options.get(model).cloned().unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pick_the_model_does_not_offer_falls_back_to_its_default() {
        let extras = claude("claude-opus-5-5");
        let ids = |model: &str| claude(model).into_iter().map(|e| e.id).collect::<Vec<_>>();
        assert_eq!(ids("claude-opus-5-5"), [SPEED, ULTRACODE]);
        assert_eq!(ids("claude-opus-5-6"), [ULTRACODE]);
        assert!(ids("default").is_empty());
        let picks = |id: &str, value: &str| Picks::from([(id.to_string(), value.to_string())]);
        assert_eq!(extras[0].value(&picks(SPEED, FAST)), FAST);
        assert_eq!(extras[0].value(&picks(SPEED, "priority")), "standard", "a pick made for Codex means nothing to Claude");
        assert_eq!(extras[1].value(&picks(ULTRACODE, ON)), ON);
        assert_eq!(extras[1].value(&picks(ULTRACODE, "yes")), "");
    }

    #[test]
    fn auto_and_confined_threads_run_without_the_costly_options() {
        let mut t: Thread = serde_json::from_value(serde_json::json!({"id": "t", "project": "p", "title": "t", "provider": "claude", "model": "claude-opus-5-5", "status": "Idle"})).unwrap();
        t.options = Picks::from([(SPEED.into(), FAST.into()), (ULTRACODE.into(), ON.into())]);
        let st = State::default();
        assert_eq!(st.picks_for(&t), t.options);
        t.auto = true;
        assert_eq!(st.picks_for(&t)[SPEED], "standard");
        (t.auto, t.walled) = (false, true);
        assert_eq!(st.picks_for(&t).get(ULTRACODE), None, "it splits work outside leo's own walls");
        (t.walled, t.cwd) = (false, Some("/Users/x/.leo/worktrees/pr-7".into()));
        assert_eq!((st.picks_for(&t).get(ULTRACODE), st.level_word(&t)), (None, None), "a stranger's files never get it, so it is not shown");
        t.effort = Some(String::new());
        assert_eq!(st.level_word(&t), None, "a task moved to Copilot has no level to name");
        (t.walled, t.cwd) = (true, None);
        assert!(!serde_json::to_string(&Thread { options: Picks::new(), ..t }).unwrap().contains("options"));
    }
}
