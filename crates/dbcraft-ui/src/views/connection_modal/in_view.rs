//! Keeps in view the field in use when a message takes room from the form.

use egui::text_edit::TextEditState;
use egui::{Context, Id, Rect, TextEdit, Ui};

use super::lost_writing;
use crate::views::question;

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

/// A widget with the keyboard, and its cursor if it is a text.
type Keyboard = Option<(Id, Option<TextEditState>)>;

/// Until the question has gone the layer of the form gets no keyboard, and egui takes it away again.
const PASSES_TO_RETURN: u8 = 3;

fn keyboard_id() -> Id {
    Id::unique("connection_form_keyboard")
}

/// Who has the keyboard while the form is drawn. A question hides it, and then egui forgets who
/// had it.
pub(super) fn remember_keyboard(ctx: &Context) {
    if ctx.data(|d| d.get_temp(keyboard_id()).unwrap_or(0_u8)) > 0 {
        return;
    }
    let focused = ctx.memory(|m| m.focused());
    let had: Keyboard = focused.map(|id| (id, TextEditState::load(ctx, id)));
    ctx.data_mut(|d| d.insert_temp(keyboard_id(), had));
}

/// To be called before drawing the form, so that what is typed in this frame gets there too.
pub(super) fn return_keyboard(ctx: &Context, is_another_form: bool) {
    let is_back = question::is_new(ctx, keyboard_id());
    let had: Keyboard = ctx.data(|d| d.get_temp(keyboard_id())).flatten();
    let left = match is_back {
        true if is_another_form => 0,
        true => PASSES_TO_RETURN,
        false => ctx.data(|d| d.get_temp(keyboard_id()).unwrap_or(0_u8)),
    };
    ctx.data_mut(|d| d.insert_temp(keyboard_id(), left.saturating_sub(1)));
    if is_back {
        let text = had.as_ref().filter(|(_, state)| state.is_some());
        let lost = question::take_lost_writing(ctx) && !is_another_form;
        if is_another_form {
            lost_writing::forget_all(ctx);
        } else if let Some((id, _)) = text.filter(|_| lost) {
            lost_writing::note(ctx, *id);
        }
    }
    let Some((id, state)) = had.filter(|_| left > 0) else {
        return;
    };
    ctx.memory_mut(|m| m.request_focus(id));
    if let Some(state) = state.filter(|_| is_back) {
        state.store(ctx, id);
    }
    ctx.request_repaint();
}

pub(super) fn forget_keyboard(ctx: &Context) {
    ctx.data_mut(|d| d.insert_temp(keyboard_id(), Keyboard::None));
    question::take_lost_writing(ctx);
    lost_writing::forget_all(ctx);
}
