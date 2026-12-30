//! Says next to the field that a question kept some of what was being written in it. In a password
//! nobody would see it.

use egui::text_edit::TextEditState;
use egui::{Context, Id, Response, RichText, Ui};

use crate::theme::Palette;

/// A field that lost something.
#[derive(Clone, Copy)]
struct Lost {
    field: Id,
    /// It has not been drawn since.
    is_first: bool,
}

/// One question may come after another with the keyboard in a different field.
type AllLost = Vec<Lost>;

fn lost_id() -> Id {
    Id::unique("connection_form_lost_writing")
}

pub(super) fn note(ctx: &Context, field: Id) {
    set(ctx, field, Some(true));
}

/// Another form knows nothing about it.
pub(super) fn forget_all(ctx: &Context) {
    ctx.data_mut(|d| d.insert_temp(lost_id(), AllLost::new()));
}

fn set(ctx: &Context, field: Id, is_first: Option<bool>) {
    ctx.data_mut(|d| {
        let all: &mut AllLost = d.get_temp_mut_or_default(lost_id());
        all.retain(|lost| lost.field != field);
        all.extend(is_first.map(|is_first| Lost { field, is_first }));
    });
}

/// Until somebody writes in it again: what is missing can be seen.
pub(super) fn below_text(ui: &mut Ui, p: &Palette, field: &Response) {
    let Some(is_first) = is_lost(ui, field) else {
        return;
    };
    if !is_first && field.changed() {
        set(ui.ctx(), field.id, None);
        return;
    }
    let text = "Parte de lo que escribías no llegó aquí mientras estaba abierta la pregunta. \
                Revísalo.";
    warn(ui, p, text);
}

/// A password with a hole is emptied: it cannot be seen, and saving it would replace a good one.
/// `before` is what it had in this frame before drawing the field.
///
/// Whoever goes on writing without looking leaves only the end of it, so it is said until the
/// field is emptied by hand, however much is written.
pub(super) fn below_password(
    ui: &mut Ui,
    p: &Palette,
    field: &Response,
    before: &str,
    value: &mut String,
) {
    let Some(is_first) = is_lost(ui, field) else {
        return;
    };
    if is_first {
        // What arrives together with the form is already of the new one.
        *value = value.strip_prefix(before).unwrap_or_default().to_string();
        forget_undo(ui.ctx(), field.id);
    } else if field.changed() && starts_from_nothing(before, value) {
        set(ui.ctx(), field.id, None);
        return;
    }
    let text = if value.is_empty() {
        "Se ha vaciado: parte de lo que escribías no llegó aquí mientras estaba abierta la \
         pregunta. Escríbelo entero otra vez."
    } else {
        "Aquí solo está lo que escribiste después de la pregunta: lo de antes se ha vaciado. Si \
         falta algo, bórralo y escríbelo entero, o sustituirá a lo que ya estaba guardado."
    };
    warn(ui, p, text);
}

/// Undoing would bring back what was emptied, and until then it would still be kept there.
fn forget_undo(ctx: &Context, field: Id) {
    if let Some(mut state) = TextEditState::load(ctx, field) {
        state.clear_undoer();
        state.store(ctx, field);
    }
}

/// It has been erased, or all of it selected and written over.
fn starts_from_nothing(before: &str, value: &str) -> bool {
    let is_written_over = value.chars().count() == 1 && before.chars().count() > 1;
    value.is_empty() || (is_written_over && !before.contains(value))
}

/// Tells whether it is the first time that it is drawn since.
fn is_lost(ui: &Ui, field: &Response) -> Option<bool> {
    let all: AllLost = ui.data(|d| d.get_temp(lost_id()))?;
    let lost = all.into_iter().find(|lost| lost.field == field.id)?;
    if lost.is_first {
        set(ui.ctx(), field.id, Some(false));
    }
    Some(lost.is_first)
}

fn warn(ui: &mut Ui, p: &Palette, text: &str) {
    ui.set_max_width(super::FIELD_WIDTH);
    ui.label(RichText::new(text).color(p.warning).small());
}
