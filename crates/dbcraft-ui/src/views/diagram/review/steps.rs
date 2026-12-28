use dbcraft_core::domain::schema::{MigrationPlan, MigrationStep, Risk, StepPhase};
use egui::{FontId, Margin, RichText, TextEdit, Ui};

use crate::theme::{self, exact_text, sql_highlight, Palette};

/// What will be run, in order, with its risk and its reason.
pub fn render(ui: &mut Ui, p: &Palette, plan: &MigrationPlan) {
    let phases = [
        (StepPhase::BeforeTransaction, "Antes de la transacción"),
        (StepPhase::Transaction, "En la transacción"),
        (StepPhase::AfterTransaction, "Después de la transacción"),
    ];
    let is_split = plan.steps.iter().any(|s| s.phase != plan.steps[0].phase);
    let mut number = 0;
    for (phase, title) in phases {
        let in_phase: Vec<_> = plan.steps_in(phase).collect();
        if in_phase.is_empty() {
            continue;
        }
        ui.add_space(12.0);
        if is_split {
            ui.label(RichText::new(title).color(p.text_secondary).strong());
        }
        for (_, one) in in_phase {
            number += 1;
            step(ui, p, number, one);
        }
    }
}

fn step(ui: &mut Ui, p: &Palette, number: usize, step: &MigrationStep) {
    egui::Frame::new()
        .fill(p.bg_panel)
        .stroke(egui::Stroke::new(1.0_f32, p.border_subtle))
        .corner_radius(6)
        .inner_margin(Margin::symmetric(12, 9))
        .outer_margin(Margin::symmetric(0, 3))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.label(RichText::new(format!("{number}.")).color(p.text_muted));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let (label, fg, bg) = match step.risk {
                        Risk::Safe => ("Sin riesgo", p.success, p.success_bg),
                        Risk::Caution => ("Con cuidado", p.warning, p.warning_bg),
                        Risk::Destructive => ("Pierde datos", p.danger, p.danger_bg),
                    };
                    theme::pill_badge(ui, label, fg, bg, None);
                    ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                        let text = RichText::new(&step.explanation).color(p.text_primary);
                        ui.add(egui::Label::new(text).wrap());
                    });
                });
            });
            let font = FontId::monospace(12.0);
            let mut layouter = |ui: &Ui, text: &dyn egui::TextBuffer, wrap: f32| {
                let job = sql_highlight::highlight_sql(text.as_str(), font.clone(), p, wrap);
                exact_text::layout(ui, job)
            };
            ui.add(
                TextEdit::multiline(&mut step.sql.as_str())
                    .margin(theme::TEXT_MARGIN)
                    .desired_width(ui.available_width())
                    .desired_rows(1)
                    .layouter(&mut layouter),
            );
        });
}
