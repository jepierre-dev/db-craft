//! Keeps in view the field in use when a message takes room from the form.

use egui::{Id, Rect, TextEdit, Ui};

/// Space left between the field and the edge of the form.
const MARGIN: f32 = 8.0;

/// The text field of this dialog that has the keyboard: somebody may be typing in it.
/// The SQL editor behind the dialog does not count.
fn typing_in(ui: &Ui) -> Option<Id> {
    let id = ui.memory(|m| m.focused())?;
    let field = ui.ctx().read_response(id)?;
    let is_text = TextEdit::load_state(ui.ctx(), id).is_some();
    (is_text && field.layer_id == ui.layer_id()).then_some(id)
}

pub(super) fn is_typing(ui: &Ui) -> bool {
    typing_in(ui).is_some()
}

/// To be called at the end of what scrolls. The buttons take the keyboard away from the field
/// that was being filled in, so the last one is remembered.
pub(super) fn keep_last_field(ui: &Ui) {
    let id = ui.scope_id().with("last_field");
    // What is really seen: the dialog takes a few frames to get its final size.
    let room = ui.clip_rect().height();
    let (last, before) = ui
        .data(|d| d.get_temp::<(Option<Id>, f32)>(id))
        .unwrap_or((None, room));
    let last = typing_in(ui).or(last);
    if room < before {
        if let Some(field) = last.and_then(|id| ui.ctx().read_response(id)) {
            show(ui, field.rect);
        }
    }
    ui.data_mut(|d| d.insert_temp(id, (last, room)));
}

pub(super) fn show(ui: &Ui, field: Rect) {
    ui.scroll_to_rect(field.expand(MARGIN), None);
}
