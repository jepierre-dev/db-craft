//! What every question has in common: it starts at the answer that does nothing.

use egui::{
    Context, CornerRadius, Event, Id, Key, PointerButton, Response, Stroke, StrokeKind, Ui,
};

use crate::theme::{self, Palette};

/// Time to notice a question: a click or a key meant for what was there before is ignored.
pub const SETTLE_SECONDS: f64 = 0.6;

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

/// For what must not be accepted by reflex. Enter never does it, not even with the focus on the
/// button. Space does, so that the mouse is not needed.
pub fn deliberate(button: &Response) -> bool {
    let space = |event: &Event| {
        matches!(
            event,
            Event::Key {
                key: Key::Space,
                pressed: true,
                repeat: false,
                ..
            }
        )
    };
    (button.clicked_by(PointerButton::Primary) && theme::clicked_once(button))
        || button.has_focus() && button.ctx.input(|i| i.events.iter().any(space))
}

/// Which button the keyboard would press matters here more than anywhere else.
pub fn show_focus(ui: &Ui, p: &Palette, button: &Response) {
    if button.has_focus() {
        let stroke = Stroke::new(1.5_f32, p.accent_fg);
        let radius = CornerRadius::same(6);
        ui.painter()
            .rect_stroke(button.rect, radius, stroke, StrokeKind::Outside);
    }
}
