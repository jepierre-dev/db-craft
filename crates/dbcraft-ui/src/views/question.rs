//! What every question has in common: it starts at the answer that does nothing, and only accepts
//! what was pressed for it. A key or a click on its way to what was there before is not an answer.

use std::time::Duration;

use egui::accesskit::Action;
use egui::text_edit::TextEditState;
use egui::{
    Context, CornerRadius, Event, FocusDirection, Id, ImeEvent, Key, PointerButton, Response,
    Stroke, StrokeKind, Ui,
};

use crate::state::write_reading::LONGEST_FRAME;
use crate::theme::{self, Palette};

/// Time to notice a question, without any key. Only what is spent drawing it counts: if the app
/// stalls, the person may have pressed something before seeing anything.
pub const SETTLE_SECONDS: f64 = 0.6;

/// What is known of the question on screen between frames.
#[derive(Clone, Copy)]
struct Watch {
    question: Id,
    pass: u64,
    /// For how long it has been there since it appeared, or since the last sign after that of
    /// somebody who had not noticed it.
    seen_for: f64,
    /// When that was last added up.
    looked_at: f64,
    /// When it was enough.
    settled_at: Option<f64>,
    /// The last press of the mouse began after that.
    pressed_in_time: bool,
    had_focus: bool,
    /// Something that was being written has been dropped, no matter how many times it starts again.
    missed_writing: bool,
}

impl Watch {
    fn new(question: Id, pass: u64, now: f64, had_focus: bool) -> Self {
        Self {
            question,
            pass,
            seen_for: 0.0,
            looked_at: now,
            settled_at: None,
            pressed_in_time: false,
            had_focus,
            missed_writing: false,
        }
    }

    fn start_again(&mut self, now: f64) {
        *self = Self {
            missed_writing: self.missed_writing,
            ..Self::new(self.question, self.pass, now, self.had_focus)
        };
    }

    /// Adds the time since the last frame. Twice in the same one adds nothing.
    fn look(&mut self, now: f64) {
        self.seen_for += (now - self.looked_at).clamp(0.0, LONGEST_FRAME);
        self.looked_at = now;
        // Adding up steps does not give the exact number.
        if self.settled_at.is_none() && self.seen_for >= SETTLE_SECONDS - 1e-6 {
            self.settled_at = Some(now);
        }
    }
}

/// How the buttons of the question behave in this frame.
#[derive(Clone, Copy)]
pub struct Moment {
    /// It has just appeared, or the person has come back to it.
    pub restarted: bool,
    /// Enough time has passed for the person to have seen what is asked.
    pub settled: bool,
    /// Something was written before that, and it is nowhere. For a question with a field.
    pub missed_writing: bool,
    /// The last press of the mouse began when that was already so.
    pressed_in_time: bool,
}

fn watch_id(modal: Id) -> Id {
    modal.with("question_watch")
}

/// The modal of the question that has the keyboard, and the pass in which it was drawn.
fn on_top_id() -> Id {
    Id::unique("question_on_top")
}

fn lost_id() -> Id {
    Id::unique("question_lost_writing")
}

/// To be called once per frame before drawing the question. `question` tells apart the ones that
/// use the same modal, or one would inherit the time of the one it replaces.
pub fn watch(ctx: &Context, modal: Id, question: Id) -> Moment {
    let pass = ctx.cumulative_pass_nr();
    let last: Option<Watch> = ctx.data(|d| d.get_temp(watch_id(modal)));
    let last = last.filter(|w| w.question == question && pass <= w.pass + 1);
    let top = ctx.memory(|m| m.top_modal_layer());
    let is_covered = last.is_some() && top.is_none_or(|layer| layer.id != modal);
    let (now, is_focused, is_pressed, left) = ctx.input(|i| {
        // While the window is minimized or covered there are no frames: it may have been left and
        // come back to since the last one, and only the event tells.
        let left = i.events.contains(&Event::WindowFocused(false));
        (i.time, i.focused, i.pointer.primary_pressed(), left)
    });
    let mut watch = last.unwrap_or(Watch::new(question, pass, now, is_focused));
    watch.look(now);
    // The click that brings the window to the front is not an answer either.
    let is_back = is_focused && (!watch.had_focus || left);
    let restarted = last.is_none() || is_covered || is_back;
    // Letters with the keyboard on a button: whoever writes them is not looking.
    let is_writing =
        !is_in_a_text(ctx) && ctx.input(|i| i.events.iter().any(|e| writes(e) && !is_space(e)));
    if restarted || is_writing {
        watch.start_again(now);
    }
    if is_pressed {
        watch.pressed_in_time = watch.settled_at.is_some();
    }
    watch.pass = pass;
    watch.had_focus = is_focused;
    if watch.settled_at.is_none() && is_focused && !is_covered {
        // Without frames the time would not go by.
        ctx.request_repaint_after(Duration::from_secs_f64(LONGEST_FRAME / 2.0));
    }
    let settled = is_focused && watch.settled_at.is_some();
    if !settled && !is_covered && ctx.input_mut(|i| drop_keys(&mut i.events)) {
        watch.missed_writing = true;
        note_lost(ctx);
    }
    ctx.data_mut(|d| {
        d.insert_temp(watch_id(modal), watch);
        if !is_covered {
            d.insert_temp(on_top_id(), (modal, pass));
        }
    });
    Moment {
        restarted,
        settled,
        missed_writing: watch.missed_writing,
        pressed_in_time: watch.pressed_in_time,
    }
}

/// Takes away the keys that were not for the question, before egui moves the keyboard with them.
/// `held_from_before` tells whether a key that went down before that moment is still down.
pub fn filter_keys(
    ctx: &Context,
    events: &mut Vec<Event>,
    now: f64,
    held_from_before: impl Fn(f64) -> bool,
) {
    let on_top: Option<(Id, u64)> = ctx.data(|d| d.get_temp(on_top_id()));
    let on_top = on_top.filter(|(_, pass)| ctx.cumulative_pass_nr() <= pass + 1);
    let Some(id) = on_top.map(|(modal, _)| watch_id(modal)) else {
        return;
    };
    let Some(mut watch) = ctx.data(|d| d.get_temp::<Watch>(id)) else {
        return;
    };
    watch.look(now);
    // Until then, any that is down.
    let is_held = held_from_before(watch.settled_at.unwrap_or(f64::INFINITY));
    if watch.settled_at.is_some() && !is_held {
        ctx.data_mut(|d| d.insert_temp(id, watch));
        return;
    }
    // Escape says no: whoever presses it again and again must not wait forever to be heard.
    let is_other_key = |event: &Event| is_from_keyboard(event) && !is_escape(event);
    if is_held || events.iter().any(is_other_key) {
        watch.start_again(now);
    }
    if drop_keys(events) {
        watch.missed_writing = true;
        note_lost(ctx);
    }
    ctx.data_mut(|d| d.insert_temp(id, watch));
}

/// The field has been emptied by hand: whatever was missing, now it starts from nothing.
pub fn forget_missed_writing(ctx: &Context, modal: Id) {
    let id = watch_id(modal);
    if let Some(mut watch) = ctx.data(|d| d.get_temp::<Watch>(id)) {
        watch.missed_writing = false;
        ctx.data_mut(|d| d.insert_temp(id, watch));
    }
}

fn is_from_keyboard(event: &Event) -> bool {
    matches!(event, Event::Key { pressed: true, .. }) || writes(event)
}

/// Whether it would have changed a text.
fn writes(event: &Event) -> bool {
    match event {
        Event::Text(_) | Event::Paste(_) | Event::Cut => true,
        // An empty one only says that it is over.
        Event::Ime(ImeEvent::Preedit { text, .. }) => !text.is_empty(),
        Event::Ime(ime) => matches!(
            ime,
            ImeEvent::Commit(_) | ImeEvent::DeleteSurrounding { .. }
        ),
        Event::Key { key, pressed, .. } => *pressed && matches!(key, Key::Backspace | Key::Delete),
        _ => false,
    }
}

fn is_space(event: &Event) -> bool {
    matches!(event, Event::Text(text) if text == " ")
}

fn is_escape(event: &Event) -> bool {
    matches!(
        event,
        Event::Key {
            key: Key::Escape,
            ..
        }
    )
}

/// Escape always means "no", and the ones that scroll neither answer nor move the keyboard.
fn is_harmless(event: &Event) -> bool {
    use Key::{End, Escape, Home, PageDown, PageUp};
    matches!(
        event,
        Event::Key {
            key: Escape | PageUp | PageDown | Home | End,
            ..
        }
    )
}

/// Returns whether something that was being written is among them.
fn drop_keys(events: &mut Vec<Event>) -> bool {
    let lost = events.iter().any(writes);
    events.retain(|event| !is_from_keyboard(event) || is_harmless(event));
    lost
}

fn is_in_a_text(ctx: &Context) -> bool {
    let focused = ctx.memory(|m| m.focused());
    focused.is_some_and(|id| TextEditState::load(ctx, id).is_some())
}

/// Something that was being written stays in the question, or is dropped by it.
pub fn note_lost(ctx: &Context) {
    ctx.data_mut(|d| d.insert_temp(lost_id(), true));
}

/// Whether a question has kept something that was being written, since the last time this was
/// asked.
pub fn take_lost_writing(ctx: &Context) -> bool {
    ctx.data_mut(|d| d.remove_temp(lost_id())).unwrap_or(false)
}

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

/// For a dialog that accepts nothing: where the keyboard is when it appears, and when nobody has it.
pub fn start_at(first: &Response, is_new: bool) {
    if is_new || first.ctx.memory(|m| m.focused().is_none()) {
        first.request_focus();
    }
}

impl Moment {
    /// The safe answer keeps the keyboard until the question has settled, whoever had it before,
    /// and gets it when nobody has it: a reflex Enter destroys nothing.
    pub fn start_at(self, safe: &Response) {
        let ctx = &safe.ctx;
        if !self.settled {
            ctx.memory_mut(|m| m.move_focus(FocusDirection::None));
        }
        let is_nobodys = ctx.memory(|m| m.focused().is_none());
        if is_nobodys || (!self.settled && !safe.has_focus()) {
            safe.request_focus();
        }
        // It closes the question, and may have been the space between two words.
        if self.settled && safe.has_focus() && ctx.input(|i| i.events.iter().any(is_space)) {
            note_lost(ctx);
        }
    }

    /// For a dialog without a safe answer: nobody has the keyboard until it has settled.
    pub fn start_at_nobody(self, ctx: &Context) {
        if !self.settled {
            ctx.memory_mut(|m| {
                m.move_focus(FocusDirection::None);
                m.stop_text_input();
            });
        }
    }

    /// For what must not be accepted by reflex: a click that began after the question settled, a
    /// Space on the button once somebody has taken the keyboard there, or a screen reader. Enter
    /// never does it.
    pub fn accepts(self, button: &Response) -> bool {
        self.is_answer(button, &[Key::Space])
    }

    /// The same, and Enter too.
    pub fn accepts_with_enter(self, button: &Response) -> bool {
        self.is_answer(button, &[Key::Space, Key::Enter])
    }

    fn is_answer(self, button: &Response, keys: &[Key]) -> bool {
        if !self.settled || !button.enabled() {
            return false;
        }
        let is_new_press = |event: &Event| {
            matches!(event, Event::Key { key, pressed: true, repeat: false, .. }
                if keys.contains(key))
        };
        let (is_pressed, is_asked) = button.ctx.input(|i| {
            let is_asked = i.has_accesskit_action_request(button.id, Action::Click);
            (i.events.iter().any(is_new_press), is_asked)
        });
        // Not with the Tab that has brought the keyboard in this same frame.
        let had_keyboard = button.has_focus() && !button.gained_focus();
        let is_clicked = self.pressed_in_time
            && button.clicked_by(PointerButton::Primary)
            && theme::clicked_once(button);
        is_clicked || (is_pressed && had_keyboard) || is_asked
    }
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
