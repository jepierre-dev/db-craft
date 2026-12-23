use std::hash::{DefaultHasher, Hash, Hasher};
use std::ops::Range;
use std::time::Instant;

use egui::text::CCursor;
use egui::{Event, EventFilter, Galley, ImeEvent, Key, Modifiers, Pos2, Response};

use crate::state::completion::{Accepted, Outcome, Place, Typed, VISIBLE_ROWS};
use crate::state::{CompletionState, Field, ListKey};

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
            if is_ask(event) {
                state.ask(Instant::now());
                return false;
            }
            let key = list_key(event).filter(|k| !(escape_is_taken && *k == ListKey::Escape));
            let outcome = match key {
                Some(key) if accepted.is_none() => state.press(key, after_text),
                _ => Outcome::Pass,
            };
            after_text |= is_input(event);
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
    pub field: Field,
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
    let on_list = pressed.is_some_and(|at| state.area.is_some_and(|a| a.contains(at)));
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
    if state.anchor.is_none() {
        state.close();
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

fn list_key(event: &Event) -> Option<ListKey> {
    let Event::Key {
        key,
        pressed: true,
        modifiers: Modifiers::NONE,
        ..
    } = event
    else {
        return None;
    };
    Some(match key {
        Key::ArrowUp => ListKey::Move(-1),
        Key::ArrowDown => ListKey::Move(1),
        Key::PageUp => ListKey::Move(-(VISIBLE_ROWS as isize)),
        Key::PageDown => ListKey::Move(VISIBLE_ROWS as isize),
        Key::Escape => ListKey::Escape,
        Key::Tab => ListKey::Tab,
        Key::Enter => ListKey::Enter,
        _ => return None,
    })
}

fn event_of(key: ListKey) -> Event {
    Event::Key {
        key: if key == ListKey::Tab {
            Key::Tab
        } else {
            Key::Enter
        },
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: Modifiers::NONE,
    }
}

/// Ctrl+Space, and nothing else held.
fn is_ask(event: &Event) -> bool {
    matches!(event, Event::Key { key: Key::Space, pressed: true, modifiers, .. }
        if modifiers.command && !modifiers.shift && !modifiers.alt)
}

fn is_input(event: &Event) -> bool {
    matches!(
        event,
        Event::Text(_) | Event::Paste(_) | Event::Cut | Event::Key { pressed: true, .. }
    )
}

fn typed(events: &[Event]) -> Typed {
    let mut typed = Typed::Nothing;
    for event in events {
        match event {
            Event::Text(text) | Event::Ime(ImeEvent::Commit(text)) => {
                if let Some(c) = text.chars().next_back() {
                    typed = Typed::Char(c);
                }
            }
            Event::Key {
                key: Key::Backspace | Key::Delete,
                pressed: true,
                ..
            } => typed = Typed::Erased,
            // The key of a character comes with it.
            Event::Key {
                key,
                pressed: true,
                modifiers,
                ..
            } if modifiers.command != modifiers.alt || !writes(*key) => return Typed::Nothing,
            Event::Paste(_) | Event::Cut => return Typed::Nothing,
            _ => {}
        }
    }
    typed
}

/// A dead key arrives as the key of a character without the character, which comes later along
/// with the next one. Input methods tell it openly.
fn follow_composition(state: &mut CompletionState, events: &[Event]) {
    for (at, event) in events.iter().enumerate() {
        match event {
            Event::Ime(ImeEvent::Enabled) => state.composing = true,
            Event::Ime(ImeEvent::Preedit(text)) => state.composing = !text.is_empty(),
            Event::Ime(ImeEvent::Commit(_) | ImeEvent::Disabled) | Event::Text(_) => {
                state.composing = false;
            }
            Event::Key {
                key,
                pressed: true,
                modifiers,
                ..
            } => {
                // AltGr arrives as Ctrl and Alt together.
                let could_write = writes(*key) && modifiers.command == modifiers.alt;
                let has_text = matches!(events.get(at + 1), Some(Event::Text(_)));
                state.composing = could_write && !has_text;
            }
            _ => {}
        }
    }
}

/// Whether the key is that of a character.
fn writes(key: Key) -> bool {
    let name = key.name();
    let is_function = name.len() > 1 && name[1..].bytes().all(|b| b.is_ascii_digit());
    !is_function
        && !matches!(
            key,
            Key::ArrowDown
                | Key::ArrowLeft
                | Key::ArrowRight
                | Key::ArrowUp
                | Key::Escape
                | Key::Tab
                | Key::Backspace
                | Key::Enter
                | Key::Insert
                | Key::Delete
                | Key::Home
                | Key::End
                | Key::PageUp
                | Key::PageDown
                | Key::Copy
                | Key::Cut
                | Key::Paste
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(key: Key, modifiers: Modifiers) -> Event {
        Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers,
        }
    }

    fn text(text: &str) -> Event {
        Event::Text(text.to_string())
    }

    #[test]
    fn a_dead_key_is_half_a_character() {
        let mut state = CompletionState::new(true);
        let dead = key(Key::Quote, Modifiers::NONE);
        follow_composition(&mut state, &[key(Key::A, Modifiers::NONE), text("a"), dead]);
        assert!(state.composing);
        follow_composition(&mut state, &[key(Key::A, Modifiers::NONE), text("á")]);
        assert!(!state.composing);
        let alt_gr = Modifiers::COMMAND | Modifiers::CTRL | Modifiers::ALT;
        follow_composition(&mut state, &[key(Key::Num4, alt_gr)]);
        assert!(state.composing, "~ in a Spanish keyboard");
        for other in [
            key(Key::F2, Modifiers::NONE),
            key(Key::C, Modifiers::COMMAND),
        ] {
            state.composing = true;
            follow_composition(&mut state, &[other]);
            assert!(!state.composing);
        }
    }

    #[test]
    fn typing_mixed_with_anything_else_does_not_count() {
        let letter = || [key(Key::A, Modifiers::NONE), text("a")];
        assert_eq!(typed(&letter()), Typed::Char('a'));
        let mut events = letter().to_vec();
        events.push(key(Key::Backspace, Modifiers::NONE));
        assert_eq!(typed(&events), Typed::Erased);
        events.push(key(Key::Home, Modifiers::NONE));
        assert_eq!(typed(&events), Typed::Nothing);
        assert_eq!(typed(&[Event::Paste("a".into())]), Typed::Nothing);
        assert_eq!(typed(&[key(Key::Z, Modifiers::COMMAND)]), Typed::Nothing);
    }
}
