//! What the form does with the answer of a test: it has its room from the start, and it goes to the
//! field to correct only if nobody is doing anything else.

use std::time::Duration;

use egui::{Context, Event, Id, TextStyle, Ui};

use crate::state::ConnectionForm;

/// Lines of a result that are seen without scrolling.
const LINES: f32 = 4.0;
/// What a banner adds around its text.
const BANNER: f32 = 18.0;
/// For how long the mouse has to be still. While it moves, it may be about to press something.
const STILL_SECONDS: f32 = 0.5;

pub(super) fn room(ui: &Ui) -> f32 {
    LINES * ui.text_style_height(&TextStyle::Body) + BANNER
}

/// To be called before the fields are drawn, or the one to correct would not be the first to know.
pub(super) fn go_to_what_failed(form: &mut ConnectionForm, ctx: &Context) {
    if form.test_id.is_some() || form.to_correct.is_some() {
        form.touched |= ctx.input(|i| i.events.iter().any(is_done_by_somebody));
    }
    let Some(error) = &form.to_correct else {
        return;
    };
    if form.touched {
        form.to_correct = None;
        return;
    }
    let still = ctx.input(|i| i.pointer.time_since_last_movement());
    if still >= STILL_SECONDS {
        form.ssh.point_to(error);
        form.to_correct = None;
    } else {
        ctx.request_repaint_after(Duration::from_secs_f32(STILL_SECONDS - still + 0.01));
    }
}

fn is_done_by_somebody(event: &Event) -> bool {
    matches!(
        event,
        Event::PointerButton { pressed: true, .. }
            | Event::Key { pressed: true, .. }
            | Event::Text(_)
            | Event::Paste(_)
            | Event::Cut
            | Event::Ime(_)
    )
}

/// The height of the fields when the test began, and of the window. The section of the tunnel
/// unfolds to show what failed, and the buttons would go down.
fn height_id(ui: &Ui) -> Id {
    ui.scope_id().with("height_of_fields")
}

/// The most that the fields can take.
pub(super) fn held_height(ui: &Ui, form: &ConnectionForm) -> f32 {
    let is_held = form.test_id.is_some() || form.test_status.is_some();
    let screen = ui.ctx().content_rect().height();
    let known: Option<(f32, f32)> = ui.data(|d| d.get_temp(height_id(ui)));
    match known {
        Some((height, of)) if is_held && of == screen => height,
        _ => f32::INFINITY,
    }
}

pub(super) fn hold_height(ui: &Ui, height: f32) {
    let known = (height, ui.ctx().content_rect().height());
    ui.data_mut(|d| d.insert_temp(height_id(ui), known));
}
