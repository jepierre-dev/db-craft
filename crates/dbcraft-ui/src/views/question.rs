//! What every question has in common: it starts at the answer that does nothing.

use egui::{Context, Id, Response};

/// Whether the dialog was not there in the previous frame. To be asked once per frame.
pub fn is_new(ctx: &Context, dialog: Id) -> bool {
    let now = ctx.cumulative_pass_nr();
    let id = dialog.with("seen");
    let last = ctx.data_mut(|d| {
        let last: Option<u64> = d.get_temp(id);
        d.insert_temp(id, now);
        last
    });
    last.is_none_or(|last| now > last + 1)
}

/// The safe answer has the keyboard when the question appears, whoever had it before, and when
/// nobody has it: a reflex Enter destroys nothing.
pub fn start_at(safe: &Response, is_new: bool) {
    if is_new || safe.ctx.memory(|m| m.focused().is_none()) {
        safe.request_focus();
    }
}
