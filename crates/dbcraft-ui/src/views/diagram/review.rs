use dbcraft_core::domain::schema::{MigrationPlan, MigrationStep, Risk, StepPhase};
use egui::{FontId, Margin, Rect, RichText, TextEdit, Ui, UiBuilder};

use super::Request;
use crate::state::{Editing, Review};
use crate::theme::{self, sql_highlight, Palette};
use crate::views::count;

const FOOTER: f32 = 48.0;
const MAX_WIDTH: f32 = 980.0;

/// What the connection allows, which the engine will check again on its own.
pub struct Target {
    pub name: String,
    /// Why the changes cannot be applied from here, if that is the case.
    pub refusal: Option<String>,
}

/// The plan, step by step, in the place of the diagram. Nothing here changes the database until
/// the last button.
pub fn render(
    editing: &mut Editing,
    ui: &mut Ui,
    p: &Palette,
    rect: Rect,
    target: &Target,
) -> Option<Request> {
    let has_errors = editing.errors() > 0;
    let review = editing.review.as_mut()?;
    review.poll();
    ui.allocate_rect(rect, egui::Sense::hover());
    ui.painter().rect_filled(rect, 0.0, p.bg_canvas);
    let width = MAX_WIDTH.min(rect.width() - 32.0);
    let area = Rect::from_center_size(rect.center(), egui::vec2(width, rect.height()));

    let mut body = area;
    body.max.y -= FOOTER;
    let mut ui_body = ui.new_child(UiBuilder::new().max_rect(body).id_salt("review_body"));
    if let Some(error) = &review.error {
        ui_body.add_space(16.0);
        theme::status_banner(&mut ui_body, error, p.danger, p.danger_bg, p.danger_border);
        return None;
    }
    let Some(plan) = review.migration.as_ref().map(|m| m.plan.clone()) else {
        ui_body.add_space(40.0);
        ui_body.vertical_centered(|ui| {
            ui.spinner();
            ui.label(RichText::new("Preparando el plan...").color(p.text_muted));
        });
        return None;
    };
    egui::ScrollArea::vertical()
        .id_salt("review_steps")
        .auto_shrink([false, false])
        .show(&mut ui_body, |ui| {
            ui.set_width(width - 14.0);
            ui.add_space(14.0);
            summary(ui, p, &plan, target, has_errors);
            losses(review, ui, p, &plan, target.refusal.is_none());
            steps(ui, p, &plan);
            checks(ui, p, &plan);
            ui.add_space(16.0);
        });

    let foot = Rect::from_min_max(egui::pos2(area.left(), body.bottom()), area.max);
    ui.painter().hline(
        rect.x_range(),
        foot.top(),
        egui::Stroke::new(1.0_f32, p.border_subtle),
    );
    let foot = foot.shrink2(egui::vec2(0.0, 8.0));
    let mut ui_foot = ui.new_child(UiBuilder::new().max_rect(foot).id_salt("review_foot"));
    footer(review, &mut ui_foot, p, &plan, target, has_errors)
}

fn summary(ui: &mut Ui, p: &Palette, plan: &MigrationPlan, target: &Target, has_errors: bool) {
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

/// What the plan would lose, to be accepted one by one where it can be applied.
fn losses(review: &mut Review, ui: &mut Ui, p: &Palette, plan: &MigrationPlan, can_apply: bool) {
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
                if !can_apply {
                    let text = format!("· {}", loss.description);
                    ui.label(RichText::new(text).color(p.text_primary));
                    continue;
                }
                let mut accepted = review.accepted.contains(&loss.object);
                if theme::checkbox(ui, p, &mut accepted, &loss.description).changed() {
                    match accepted {
                        true => review.accepted.insert(loss.object.clone()),
                        false => review.accepted.remove(&loss.object),
                    };
                }
            }
        });
}

fn steps(ui: &mut Ui, p: &Palette, plan: &MigrationPlan) {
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
            let mut layouter = |ui: &Ui, text: &str, wrap: f32| {
                let job = sql_highlight::highlight_sql(text, font.clone(), p, wrap);
                ui.fonts(|f| f.layout_job(job))
            };
            ui.add(
                TextEdit::multiline(&mut step.sql.as_str())
                    .desired_width(ui.available_width())
                    .desired_rows(1)
                    .layouter(&mut layouter),
            );
        });
}

fn checks(ui: &mut Ui, p: &Palette, plan: &MigrationPlan) {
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

fn footer(
    review: &Review,
    ui: &mut Ui,
    p: &Palette,
    plan: &MigrationPlan,
    target: &Target,
    has_errors: bool,
) -> Option<Request> {
    let mut request = None;
    ui.horizontal(|ui| {
        if ui
            .add(theme::secondary_button(p, "Copiar script"))
            .clicked()
        {
            ui.ctx().copy_text(plan.to_sql());
        }
        if ui
            .add(theme::secondary_button(p, "Guardar script"))
            .clicked()
        {
            request = Some(Request::SaveScript);
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            // Without permission there is only the script, not a button that never works.
            if target.refusal.is_some() {
                return;
            }
            let missing = review.unaccepted();
            let ready = missing == 0 && plan.unsupported.is_empty() && !has_errors;
            let ready = ready && !plan.is_empty();
            let apply = ui.add_enabled(ready, theme::primary_button(p, "Aplicar a la base"));
            if apply.clicked() {
                request = Some(Request::ApplyDesign);
            }
            if missing > 0 {
                let text = match missing {
                    1 => "Falta aceptar 1 pérdida de datos".to_string(),
                    n => format!("Falta aceptar {n} pérdidas de datos"),
                };
                ui.label(RichText::new(text).color(p.danger).size(12.0));
            }
        });
    });
    request
}
