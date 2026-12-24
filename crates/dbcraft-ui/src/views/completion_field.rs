use std::hash::{DefaultHasher, Hash, Hasher};
use std::ops::Range;
use std::time::Instant;

use egui::text::CCursor;
use egui::{EventFilter, Galley, Pos2, Response};

use crate::state::completion::{Accepted, Outcome, Place, Typed};
use crate::state::{CompletedField, CompletionState, ListKey};
use crate::views::completion_events::{
    event_of, follow_composition, is_ask, is_input, is_repeated, list_key, pressed_key, typed,
};

/// Handles the keys of the list before the text box sees them. The caller has already taken its
/// own shortcuts, and puts what was accepted in its place.
pub fn before(
    ui: &egui::Ui,
    state: &mut CompletionState,
    escape_is_taken: bool,
) -> (Option<Accepted>, Typed) {
    ui.input_mut(|i| {
        follow_composition(state, &i.events);
        if state.composing {
            if let Some(key) = state.give_up_waiting() {
                i.events.insert(0, event_of(key));
            }
            state.close();
            return (None, Typed::Nothing);
        }
        let mut accepted = None;
        match state.release() {
            Some((_, Outcome::Accept(chosen))) => accepted = Some(chosen),
            Some((key, Outcome::Pass)) => i.events.insert(0, event_of(key)),
            Some((_, Outcome::Taken)) => {}
            None if i.events.iter().any(is_input) => {
                if let Some(key) = state.give_up_waiting() {
                    i.events.insert(0, event_of(key));
                }
            }
            None => {}
        }

        let mut after_text = false;
        i.events.retain(|event| {
            let repeated = is_repeated(event);
            if is_ask(event) {
                if !repeated {
                    state.ask(Instant::now());
                }
                return false;
            }
            if state.spent.is_some() && state.spent == pressed_key(event) {
                if repeated {
                    return false;
                }
                state.spent = None;
            }
            let key = list_key(event).filter(|k| !(escape_is_taken && *k == ListKey::Escape));
            let outcome = match key {
                Some(key) if accepted.is_none() && state.area.is_some() => {
                    state.press(key, after_text)
                }
                _ => Outcome::Pass,
            };
            after_text |= is_input(event);
            if outcome != Outcome::Pass && matches!(key, Some(ListKey::Tab | ListKey::Enter)) {
                state.spent = pressed_key(event);
            }
            match outcome {
                Outcome::Accept(chosen) => accepted = Some(chosen),
                Outcome::Taken => {}
                Outcome::Pass => return true,
            }
            false
        });
        (accepted, typed(&i.events))
    })
}

/// The text box as it was left at the end of the frame.
pub struct Written<'a> {
    pub field: CompletedField,
    pub text: &'a str,
    pub version: u64,
    /// In bytes. The end is where the cursor is.
    pub selection: Range<usize>,
}

/// Follows what was written. `drawn` is the text as laid out, and where.
pub fn after(
    ui: &egui::Ui,
    state: &mut CompletionState,
    response: &Response,
    written: &Written,
    typed: Typed,
    drawn: (&Galley, Pos2),
) {
    let pressed = ui.input(
        |i| match (i.pointer.any_pressed(), i.pointer.interact_pos()) {
            (true, Some(at)) => Some(at),
            _ => None,
        },
    );
    let clicked = state.clicked.map(|(_, area)| area);
    let areas = [state.area, clicked];
    let on_list = pressed.is_some_and(|at| areas.iter().flatten().any(|a| a.contains(at)));
    if on_list {
        // Pressing anywhere else takes the keyboard from a text box.
        response.request_focus();
    }
    if !(response.has_focus() || on_list) || !ui.input(|i| i.focused) {
        return;
    }
    let cursor = written.selection.end;
    let place = Place {
        field: written.field,
        version: written.version,
        cursor,
    };
    state.follow(Instant::now(), place, typed, written.text);
    if !written.selection.is_empty() || state.composing || (pressed.is_some() && !on_list) {
        state.close();
    }
    let Some(start) = state.list.as_ref().map(|l| l.found.replace.start) else {
        return;
    };
    let ahead = written.text.get(..start.min(cursor));
    state.anchor = ahead
        .map(|text| CCursor::new(text.chars().count()))
        .map(|at| drawn.0.pos_from_ccursor(at).translate(drawn.1.to_vec2()))
        .filter(|word| ui.clip_rect().intersects(*word));
    // Out of sight, perhaps only until the text box scrolls to the cursor.
    if state.anchor.is_none() {
        return;
    }
    // Otherwise egui would use these to move the keyboard to another widget.
    let all = EventFilter {
        tab: true,
        horizontal_arrows: true,
        vertical_arrows: true,
        escape: true,
    };
    ui.memory_mut(|m| m.set_focus_lock_filter(response.id, all));
}

/// Version of a text that nobody numbers. Only for short ones.
pub fn version_of(text: &str) -> u64 {
    let mut hasher = DefaultHasher::new();
    text.hash(&mut hasher);
    hasher.finish()
}
