//! The plan, step by step, in the place of the diagram. Nothing here changes the database until
//! the last button.

mod outcome;
mod steps;
mod summary;

use egui::{Rect, RichText, Ui, UiBuilder};

use super::Request;
use crate::runtime::script_text;
use crate::state::{Applying, Editing, Review};
use crate::theme::{self, Palette};

const FOOTER: f32 = 48.0;
const MAX_WIDTH: f32 = 980.0;

/// What the connection allows, which the engine will check again on its own.
pub struct Target {
    pub name: String,
    /// Why the changes cannot be applied from here, if that is the case.
    pub refusal: Option<String>,
}

pub fn render(
    editing: &mut Editing,
    ui: &mut Ui,
    p: &Palette,
    rect: Rect,
    target: &Target,
) -> Option<Request> {
    ui.allocate_rect(rect, egui::Sense::hover());
    ui.painter().rect_filled(rect, 0.0, p.bg_canvas);
    let width = MAX_WIDTH.min(rect.width() - 32.0);
    let area = Rect::from_center_size(rect.center(), egui::vec2(width, rect.height()));
    if let Some(done) = &editing.outcome {
        let mut page = ui.new_child(UiBuilder::new().max_rect(area).id_salt("outcome"));
        return outcome::render(&mut page, p, done, target);
    }

    let has_errors = editing.errors() > 0;
    let dragged = editing.design.dragged();
    let review = editing.review.as_mut()?;
    review.poll();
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
    let is_running = editing.applying.is_some();
    let mut request = None;
    egui::ScrollArea::vertical()
        .id_salt("review_steps")
        .auto_shrink([false, false])
        .show(&mut ui_body, |ui| {
            ui.set_width(width - 14.0);
            ui.add_space(14.0);
            if let Some(failure) = &review.failure {
                request = outcome::failure(ui, p, failure);
            }
            summary::render(ui, p, &plan, target, has_errors);
            summary::problems(ui, p, &editing.problems);
            ui.add_enabled_ui(!is_running, |ui| {
                let can_apply = target.refusal.is_none();
                summary::losses(review, ui, p, &plan, can_apply);
            });
            summary::dragged(ui, p, &dragged);
            steps::render(ui, p, &plan);
            summary::checks(ui, p, &plan);
            ui.add_space(16.0);
        });

    let foot = Rect::from_min_max(egui::pos2(area.left(), body.bottom()), area.max);
    let line = egui::Stroke::new(1.0_f32, p.border_subtle);
    ui.painter().hline(rect.x_range(), foot.top(), line);
    let foot = foot.shrink2(egui::vec2(0.0, 8.0));
    let mut ui_foot = ui.new_child(UiBuilder::new().max_rect(foot).id_salt("review_foot"));
    let pressed = ui_foot.horizontal(|ui| {
        let script = script_buttons(review, ui, p);
        // Far from the button to apply, which comes back as soon as this ends: a click meant to
        // interrupt must not find it under the pointer.
        if let Some(applying) = &editing.applying {
            return script.or(running(applying, ui, p));
        }
        let layout = egui::Layout::right_to_left(egui::Align::Center);
        let apply = ui.with_layout(layout, |ui| apply_button(review, ui, p, target, has_errors));
        script.or(apply.inner)
    });
    pressed.inner.or(request)
}

fn script_buttons(review: &Review, ui: &mut Ui, p: &Palette) -> Option<Request> {
    let copy = ui.add(theme::secondary_button(p, "Copiar script"));
    if let (true, Some(plan)) = (copy.clicked(), review.plan()) {
        ui.ctx().copy_text(script_text(plan));
    }
    let save = ui.add(theme::secondary_button(p, "Guardar script"));
    theme::clicked_once(&save).then_some(Request::SaveScript)
}

fn running(applying: &Applying, ui: &mut Ui, p: &Palette) -> Option<Request> {
    let stop = ui
        .add(theme::secondary_button(p, "Interrumpir"))
        .on_hover_text("Lo que vaya en la transacción se deshace");
    let seconds = applying.started.elapsed().as_secs();
    let text = match applying.interrupted {
        true => "Interrumpiendo...".to_string(),
        false => format!("Aplicando los cambios... {seconds} s"),
    };
    ui.spinner();
    ui.label(RichText::new(text).color(p.text_secondary).size(12.5));
    theme::clicked_once(&stop).then_some(Request::InterruptDesign)
}

fn apply_button(
    review: &Review,
    ui: &mut Ui,
    p: &Palette,
    target: &Target,
    has_errors: bool,
) -> Option<Request> {
    // Without permission there is only the script, not a button that never works.
    if target.refusal.is_some() {
        return None;
    }
    let ready = review.ready_to_apply().is_some() && !has_errors;
    let apply = ui.add_enabled(ready, theme::primary_button(p, "Aplicar a la base"));
    let missing = review.unaccepted();
    if missing > 0 {
        let text = match missing {
            1 => "Falta aceptar 1 pérdida de datos".to_string(),
            n => format!("Falta aceptar {n} pérdidas de datos"),
        };
        ui.label(RichText::new(text).color(p.danger).size(12.0));
    }
    theme::clicked_once(&apply).then_some(Request::ApplyDesign)
}
