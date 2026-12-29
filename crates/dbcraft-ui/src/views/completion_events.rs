use egui::{Event, ImeEvent, Key, Modifiers};

use crate::state::completion::{Typed, VISIBLE_ROWS};
use crate::state::{CompletionState, ListKey};

pub fn list_key(event: &Event) -> Option<ListKey> {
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

pub fn event_of(key: ListKey) -> Event {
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

/// Ctrl+Space, and nothing else held. Also on a Mac, where Cmd+Space opens Spotlight.
pub fn is_ask(event: &Event) -> bool {
    matches!(event, Event::Key { key: Key::Space, pressed: true, modifiers, .. }
        if modifiers.ctrl && !modifiers.mac_cmd && !modifiers.shift && !modifiers.alt)
}

pub fn pressed_key(event: &Event) -> Option<Key> {
    match event {
        Event::Key {
            key, pressed: true, ..
        } => Some(*key),
        _ => None,
    }
}

/// Sent again by the system because the key is held.
pub fn is_repeated(event: &Event) -> bool {
    matches!(event, Event::Key { repeat: true, .. })
}

pub fn is_input(event: &Event) -> bool {
    matches!(
        event,
        Event::Text(_) | Event::Paste(_) | Event::Cut | Event::Key { pressed: true, .. }
    )
}

pub fn typed(events: &[Event]) -> Typed {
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
            } if !may_write(modifiers) || !writes(*key) => return Typed::Nothing,
            Event::Paste(_) | Event::Cut => return Typed::Nothing,
            _ => {}
        }
    }
    typed
}

/// A dead key arrives as the key of a character without the character, which comes later along
/// with the next one. Input methods tell it openly.
pub fn follow_composition(state: &mut CompletionState, events: &[Event]) {
    for (at, event) in events.iter().enumerate() {
        match event {
            Event::Ime(ImeEvent::Preedit { text, .. }) => state.composing = !text.is_empty(),
            Event::Ime(ImeEvent::Commit(_)) | Event::Text(_) => {
                state.composing = false;
            }
            Event::Key {
                key,
                pressed: true,
                modifiers,
                ..
            } => {
                let could_write = writes(*key) && may_write(modifiers);
                let has_text = matches!(events.get(at + 1), Some(Event::Text(_)));
                state.composing = could_write && !has_text;
            }
            _ => {}
        }
    }
}

/// Whether a key writes with these held. AltGr arrives as Ctrl and Alt together. On a Mac Ctrl is
/// not `command`, and does not write either.
fn may_write(modifiers: &Modifiers) -> bool {
    (modifiers.ctrl || modifiers.command) == modifiers.alt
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

    /// egui says `command` for Cmd on a Mac, and for Ctrl along with `ctrl` anywhere else.
    #[test]
    fn suggestions_are_asked_with_the_ctrl_key_of_every_system() {
        let ctrl = Modifiers::CTRL | Modifiers::COMMAND;
        let cmd = Modifiers::MAC_CMD | Modifiers::COMMAND;
        for asks in [ctrl, Modifiers::CTRL] {
            assert!(is_ask(&key(Key::Space, asks)), "{asks:?}");
            assert!(!is_ask(&key(Key::Space, asks | Modifiers::SHIFT)));
            assert!(!is_ask(&key(Key::Space, asks | Modifiers::ALT)));
        }
        for other in [cmd, cmd | Modifiers::CTRL, Modifiers::NONE] {
            assert!(!is_ask(&key(Key::Space, other)), "{other:?}");
        }
        // On a Mac it is not half of a character either, which would keep the list closed.
        let mut state = CompletionState::new(true);
        follow_composition(&mut state, &[key(Key::Space, Modifiers::CTRL)]);
        assert!(!state.composing);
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
