//! Says next to the field that a question kept some of what was being written in it. In a password
//! nobody would see it.

use egui::{Context, Id, Response, RichText, Ui};

use crate::theme::Palette;

/// The field, and whether it has not been drawn since.
type Lost = Option<(Id, bool)>;

fn lost_id() -> Id {
    Id::unique("connection_form_lost_writing")
}

pub(super) fn note(ctx: &Context, field: Option<Id>) {
    let lost: Lost = field.map(|id| (id, true));
    ctx.data_mut(|d| d.insert_temp(lost_id(), lost));
}

pub(super) fn below_text(ui: &mut Ui, p: &Palette, field: &Response) {
    if is_lost(ui, field).is_some() {
        let text = "Parte de lo que escribías no llegó aquí mientras estaba abierta la pregunta. \
                    Revísalo.";
        warn(ui, p, text);
    }
}

/// A password with a hole is emptied: it cannot be seen, and saving it would replace a good one.
/// `before` is what it had in this frame before drawing the field.
pub(super) fn below_password(
    ui: &mut Ui,
    p: &Palette,
    field: &Response,
    before: &str,
    value: &mut String,
) {
    let Some(must_empty) = is_lost(ui, field) else {
        return;
    };
    if must_empty {
        // What arrives together with the form is already of the new one.
        *value = value.strip_prefix(before).unwrap_or_default().to_string();
    }
    let text = "Se ha vaciado: parte de lo que escribías no llegó aquí mientras estaba abierta la \
                pregunta. Escríbelo entero otra vez.";
    warn(ui, p, text);
}

/// Until somebody writes in it again. Tells whether it is the first time that it is drawn.
fn is_lost(ui: &Ui, field: &Response) -> Option<bool> {
    let lost: Lost = ui.data(|d| d.get_temp(lost_id())).flatten();
    let (_, is_first) = lost.filter(|(id, _)| *id == field.id)?;
    let left: Lost = (is_first || !field.changed()).then_some((field.id, false));
    ui.data_mut(|d| d.insert_temp(lost_id(), left));
    left.map(|_| is_first)
}

fn warn(ui: &mut Ui, p: &Palette, text: &str) {
    ui.set_max_width(super::FIELD_WIDTH);
    ui.label(RichText::new(text).color(p.warning).small());
}
