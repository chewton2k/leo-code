use super::*;
use super::checks::Tone;
use crate::core::opinion::{BUILD, Level, Opinion, plan_card, plan_offer};
use crate::core::pr_helper::available;

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Choice {
    Build,
    Ask(Provider),
    Revise,
    Cancel,
}

pub(super) struct PlanCheck<'a> {
    pub by: Provider,
    pub state: Option<Reviewed>,
    pub running: bool,
    pub opinion: &'a Opinion,
    pub reviewers: &'a [Provider],
    pub act: bool,
}

pub(super) fn show(ui: &mut Ui, id: egui::Id, check: PlanCheck) -> Option<Choice> {
    let PlanCheck { by, state, running, opinion, reviewers, act } = check;
    let (status, tone) = match state {
        None => (String::new(), Tone::Quiet),
        Some(Reviewed::Running) if running => (format!("Asking {}", by.short_label()), Tone::Running),
        Some(Reviewed::Running) => ("Stopped".into(), Tone::Quiet),
        Some(Reviewed::Found(0)) => ("No gaps".into(), Tone::Good),
        Some(Reviewed::Found(_)) => (opinion.tally(), Tone::Warn),
        Some(Reviewed::Failed) => ("Unavailable".into(), Tone::Bad),
    };
    let found = matches!(state, Some(Reviewed::Found(1..)));
    let edge = match tone {
        Tone::Good | Tone::Warn | Tone::Bad => tone.color().gamma_multiply(0.45),
        _ => Color32::TRANSPARENT,
    };
    let mut choice = None;
    card(p().raised).shadow(lift()).stroke(Stroke::new(1.0, edge)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.spacing_mut().item_spacing.y = 10.0;
        ui.horizontal(|ui| {
            ui.set_min_height(24.0);
            ui.spacing_mut().item_spacing.x = 8.0;
            if state.is_some() {
                ui.add(provider_logo(by, 14.0));
            }
            ui.label(RichText::new(format!("Plan · {} steps", opinion.steps.len())).font(medium(13.5)).color(p().text));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if state.is_some() {
                    chip(ui, &status, tone.color(), tone.color().gamma_multiply(0.14));
                } else {
                    ui.label(RichText::new("Read-only check").size(12.0).color(p().faint));
                }
            });
        });
        match state {
            Some(Reviewed::Failed) => {
                ui.add(egui::Label::new(RichText::new(&opinion.error).size(12.5).color(p().muted)).wrap());
            }
            _ if found => {
                for concern in &opinion.concerns {
                    let (color, word) = match concern.level {
                        Level::Gap => (p().bad, "Gap"),
                        Level::Risk => (p().warn, "Risk"),
                        Level::Note => (p().link, "Note"),
                    };
                    marked(ui, &concern.comment, |ui, at| {
                        ui.painter().circle_filled(at, 3.5, color);
                    })
                    .on_hover_text(word);
                }
            }
            _ => {
                for step in &opinion.steps {
                    marked(ui, step, |ui, at| {
                        ui.painter().circle_stroke(at, 4.0, Stroke::new(1.0, p().faint));
                    });
                }
            }
        }
        if !act {
            return;
        }
        if running {
            ui.horizontal(|ui| {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.add(secondary_button("Cancel")).clicked() {
                        choice = Some(Choice::Cancel);
                    }
                });
            });
            return;
        }
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            let half = egui::vec2(((ui.available_width() - 8.0) / 2.0).floor(), 30.0);
            match state {
                None => {
                    if ui.add(secondary_button("Build now").min_size(half)).clicked() {
                        choice = Some(Choice::Build);
                    }
                    ui.spacing_mut().item_spacing.x = 2.0;
                    let picked = ui.data(|d| d.get_temp::<Provider>(id)).filter(|p| reviewers.contains(p)).unwrap_or(by);
                    let label = format!("Ask {}", picked.short_label());
                    if ui.add(primary_button(&label).logo(picked).min_size(egui::vec2(half.x - 32.0, half.y))).clicked() {
                        choice = Some(Choice::Ask(picked));
                    }
                    ui.spacing_mut().button_padding.x = 0.0;
                    let caret = ui.add(primary_button(icon::CARET_DOWN).glyph().min_size(egui::vec2(30.0, half.y)));
                    let caret = caret.on_hover_text("Choose who reviews");
                    caret.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, "Choose who reviews"));
                    egui::Popup::menu(&caret).show(|ui| {
                        ui.set_min_width(180.0);
                        for provider in Provider::ALL {
                            let usable = reviewers.contains(&provider);
                            let why = "unavailable";
                            let name = RichText::new(provider.short_label());
                            let button = egui::Button::new((provider_logo(provider, 14.0), name))
                                .right_text(RichText::new(if usable { "" } else { why }).size(11.5).color(p().faint))
                                .selected(provider == picked);
                            if ui.add_enabled(usable, button).clicked() {
                                ui.data_mut(|d| d.insert_temp(id, provider));
                                ui.close();
                            }
                        }
                    });
                }
                Some(state) => {
                    let approved = state == Reviewed::Found(0);
                    let retry = !approved && !found;
                    let left = if approved { "Ask again" } else if found || retry { "Build anyway" } else { "Build now" };
                    let right = if approved { "Build now" } else if found { "Revise plan" } else { "Retry" };
                    if ui.add(secondary_button(left).min_size(half)).clicked() {
                        choice = Some(if approved { Choice::Ask(by) } else { Choice::Build });
                    }
                    if ui.add(primary_button(right).min_size(half)).clicked() {
                        choice = Some(if approved { Choice::Build } else if found { Choice::Revise } else { Choice::Ask(by) });
                    }
                }
            }
        });
    });
    choice
}

fn marked(ui: &mut Ui, text: &str, mark: impl FnOnce(&Ui, egui::Pos2)) -> egui::Response {
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        let (slot, _) = ui.allocate_exact_size(egui::vec2(12.0, 17.0), Sense::hover());
        mark(ui, slot.center());
        ui.add(egui::Label::new(RichText::new(text).color(p().text)).wrap());
    })
    .response
}

impl App {
    fn reviewers(&self) -> Vec<Provider> {
        let signed = self.core.signed_in();
        available(&self.core.lock().settings, signed)
    }

    pub(super) fn plan_offer_card(&mut self, ui: &mut Ui, t: &Thread) {
        if self.in_side_chat {
            return;
        }
        let Some(steps) = plan_offer(t) else { return };
        let model = self.core.lock().settings.copilot.model.clone();
        let reviewers: Vec<_> = self.reviewers().into_iter().filter(|&p| t.independent(p, &model)).collect();
        let Some(by) = crate::core::auto_reviewer(&self.core.lock(), t.provider, |p| reviewers.contains(&p)) else { return };
        let opinion = Opinion { steps, ..Default::default() };
        let check = PlanCheck { by, state: None, running: false, opinion: &opinion, reviewers: &reviewers, act: true };
        match show(ui, egui::Id::new(("plan-offer", &t.id)), check) {
            Some(Choice::Build) => self.core.send(&t.id, BUILD),
            Some(Choice::Ask(by)) => self.core.ask_opinion(&t.id, by),
            _ => {}
        }
    }

    pub(super) fn opinion_card(&mut self, ui: &mut Ui, t: &Thread, item: &Item, by: Provider, state: Reviewed) {
        let opinion = item.opinion();
        let running = state == Reviewed::Running && self.core.reviewing(&item.id);
        let act = !self.in_side_chat && plan_card(t, &item.id);
        let check = PlanCheck { by, state: Some(state), running, opinion: &opinion, reviewers: &[], act };
        match show(ui, egui::Id::new(("plan-check", &item.id)), check) {
            Some(Choice::Build) => self.core.send(&t.id, BUILD),
            Some(Choice::Ask(by)) => self.core.ask_opinion(&t.id, by),
            Some(Choice::Revise) => self.core.send(&t.id, &opinion.revise_request()),
            Some(Choice::Cancel) => self.core.cancel_opinion(&t.id, &item.id),
            None => {}
        }
    }
}
