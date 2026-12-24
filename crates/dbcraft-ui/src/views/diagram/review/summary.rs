use dbcraft_core::domain::schema::{MigrationPlan, StepPhase};
use dbcraft_schema::Problem;
use egui::{Margin, RichText, Ui};

use super::super::panel::problem_text;
use super::Target;
use crate::state::Review;
use crate::theme::{self, Palette};
use crate::views::count;

pub fn render(ui: &mut Ui, p: &Palette, plan: &MigrationPlan, target: &Target, has_errors: bool) {
    let title = format!("{} en «{}»", count(plan.steps.len(), "paso"), target.name);
    ui.label(
        RichText::new(title)
            .color(p.text_primary)
            .size(16.0)
            .strong(),
    );
    let outside = plan
        .steps
        .iter()
        .filter(|s| s.phase != StepPhase::Transaction);
    let text = match outside.count() {
        0 if plan.steps.len() == 1 => {
            "Va en una transacción: si falla, no cambia nada.".to_string()
        }
        0 => "Van juntos en una transacción: se aplican todos o ninguno.".to_string(),
        n => format!(
            "{} fuera de la transacción: si algo falla después, eso queda hecho.",
            match n {
                1 => "1 paso va".to_string(),
                n => format!("{n} pasos van"),
            }
        ),
    };
    ui.label(RichText::new(text).color(p.text_secondary).size(12.5));
    ui.add_space(6.0);
    if let Some(refusal) = &target.refusal {
        theme::status_banner(ui, refusal, p.warning, p.warning_bg, p.warning);
    }
    if !plan.unsupported.is_empty() {
        let text = format!(
            "Este plan no se puede aplicar todavía:\n· {}",
            plan.unsupported.join("\n· ")
        );
        theme::status_banner(ui, &text, p.danger, p.danger_bg, p.danger_border);
    }
    if has_errors {
        let text = "El diseño tiene errores. Vuelve al diagrama para corregirlos antes de aplicar.";
        theme::status_banner(ui, text, p.danger, p.danger_bg, p.danger_border);
    }
}

/// The same that the panel says, because here is where it is decided.
pub fn problems(ui: &mut Ui, p: &Palette, problems: &[Problem]) {
    if problems.is_empty() {
        return;
    }
    ui.add_space(8.0);
    ui.label(
        RichText::new("Avisos del diseño")
            .color(p.text_primary)
            .strong(),
    );
    for problem in problems {
        ui.label(problem_text(p, problem));
    }
}

/// What the plan would lose, to be accepted one by one where it can be applied.
pub fn losses(
    review: &mut Review,
    ui: &mut Ui,
    p: &Palette,
    plan: &MigrationPlan,
    can_apply: bool,
) {
    if plan.destructive.is_empty() {
        return;
    }
    ui.add_space(10.0);
    egui::Frame::new()
        .fill(p.danger_bg)
        .stroke(egui::Stroke::new(1.0_f32, p.danger_border))
        .corner_radius(6)
        .inner_margin(Margin::symmetric(12, 10))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            let title = match can_apply {
                true => "Se perderán datos. Marca cada pérdida que aceptes:",
                false => "El script pierde datos:",
            };
            ui.label(RichText::new(title).color(p.danger).strong());
            for loss in &plan.destructive {
                let text = format!("{}: {}", loss.description, review.count_text(loss));
                if !can_apply {
                    ui.label(RichText::new(format!("· {text}")).color(p.text_primary));
                    continue;
                }
                let mut accepted = review.accepted.contains(&loss.object);
                let check = theme::checkbox(ui, p, &mut accepted, &text);
                // A double click does not accept a loss and take it back.
                if theme::clicked_once(&check) {
                    match accepted {
                        true => review.accepted.insert(loss.object.clone()),
                        false => review.accepted.remove(&loss.object),
                    };
                }
            }
        });
}

/// What nobody asked for, above all in other tables.
pub fn dragged(ui: &mut Ui, p: &Palette, dragged: &[String]) {
    if dragged.is_empty() {
        return;
    }
    let text = format!(
        "También se elimina, porque depende de lo que quitas:\n· {}",
        dragged.join("\n· ")
    );
    ui.add_space(8.0);
    theme::status_banner(ui, &text, p.warning, p.warning_bg, p.warning);
}

pub fn checks(ui: &mut Ui, p: &Palette, plan: &MigrationPlan) {
    if plan.checks.is_empty() {
        return;
    }
    let checks = match plan.checks.len() {
        1 => "se hace 1 comprobación".to_string(),
        n => format!("se hacen {n} comprobaciones"),
    };
    let text =
        format!("Antes de empezar {checks} sobre los datos. Si alguna falla, no se cambia nada.");
    ui.add_space(8.0);
    ui.label(RichText::new(text).color(p.text_secondary).size(12.5));
}
