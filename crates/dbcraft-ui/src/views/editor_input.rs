use egui::{Event, ImeEvent, Key, Modifiers};

use crate::app::editing::{apply_edit, EditorCommand};
use crate::state::line_ops::Direction;
use crate::state::pairing;
use crate::state::text_edit::Edited;
use crate::state::{QueryTab, RunScope};

pub enum EditorAction {
    Run(RunScope),
    Explain,
    Edit(EditorCommand),
    Find { replace: bool },
}

/// Shortcuts of the focused editor. They are taken before the text box sees them, or it would
/// also apply its own meaning of the key.
pub fn take_shortcut(ui: &egui::Ui) -> Option<EditorAction> {
    use EditorAction::{Edit, Run};
    const CTRL: Modifiers = Modifiers::COMMAND;
    // The most specific first: a pattern also matches with extra Shift or Alt.
    let shortcuts = [
        (CTRL | Modifiers::SHIFT, Key::Enter, Run(RunScope::All)),
        (CTRL, Key::Enter, Run(RunScope::Current)),
        (CTRL | Modifiers::ALT, Key::L, Edit(EditorCommand::Format)),
        (CTRL, Key::Slash, Edit(EditorCommand::ToggleComment)),
        (CTRL, Key::D, Edit(EditorCommand::Duplicate)),
        (
            Modifiers::ALT | Modifiers::SHIFT,
            Key::ArrowUp,
            Edit(EditorCommand::Move(Direction::Up)),
        ),
        (
            Modifiers::ALT | Modifiers::SHIFT,
            Key::ArrowDown,
            Edit(EditorCommand::Move(Direction::Down)),
        ),
    ];
    ui.input_mut(|i| {
        shortcuts
            .into_iter()
            .find(|(modifiers, key, _)| i.consume_key(*modifiers, *key))
            .map(|(_, _, action)| action)
    })
}

/// Ctrl+F and Ctrl+R.
pub fn take_find_shortcut(ui: &egui::Ui) -> Option<EditorAction> {
    ui.input_mut(|i| {
        if i.consume_key(Modifiers::COMMAND, Key::F) {
            Some(EditorAction::Find { replace: false })
        } else if i.consume_key(Modifiers::COMMAND, Key::R) {
            Some(EditorAction::Find { replace: true })
        } else {
            None
        }
    })
}

/// Pairs parentheses and quotes as they are typed.
///
/// It only steps in when typing is all that happened in the frame: mixed with other keys the
/// order matters, and then the text box handles everything as usual.
pub fn pair_as_typed(ui: &egui::Ui, tab: &mut QueryTab) {
    let ctx = ui.ctx().clone();
    let (typed, backspaces, others) = ui.input(|i| {
        let mut typed = String::new();
        let (mut backspaces, mut others) = (0, false);
        for event in &i.events {
            match event {
                Event::Text(text) => typed.push_str(text),
                Event::Key {
                    key: Key::Backspace,
                    pressed: true,
                    modifiers,
                    ..
                } if modifiers.is_none() => backspaces += 1,
                Event::Key {
                    key,
                    pressed: true,
                    modifiers,
                    ..
                } => others |= modifiers.command || moves_or_edits(*key),
                Event::Paste(_) | Event::Cut | Event::PointerButton { .. } => others = true,
                Event::Ime(ime) => others |= !matches!(ime, ImeEvent::Disabled),
                _ => {}
            }
        }
        (typed, backspaces, others)
    });

    if !others && typed.is_empty() && backspaces == 1 {
        if let Some(edited) = pairing::backspace(&tab.sql, tab.valid_selection()) {
            ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Backspace));
            apply_edit(&ctx, tab, edited);
        }
        return;
    }
    if others || backspaces > 0 || !typed.contains(pairing::is_pair_char) {
        return;
    }
    if let Some(edited) = type_all(tab, &typed) {
        ui.input_mut(|i| i.events.retain(|e| !matches!(e, Event::Text(_))));
        apply_edit(&ctx, tab, edited);
    }
}

fn moves_or_edits(key: Key) -> bool {
    matches!(
        key,
        Key::Enter
            | Key::Tab
            | Key::Delete
            | Key::ArrowLeft
            | Key::ArrowRight
            | Key::ArrowUp
            | Key::ArrowDown
            | Key::Home
            | Key::End
            | Key::PageUp
            | Key::PageDown
    )
}

/// Types several characters in a row, as arrives after a slow frame. `None` when none of them
/// needed any help.
fn type_all(tab: &QueryTab, typed: &str) -> Option<Edited> {
    let mut current = Edited {
        sql: tab.sql.clone(),
        selection: tab.valid_selection(),
    };
    let mut paired = false;
    for c in typed.chars() {
        let edited = pairing::type_char(&current.sql, current.selection.clone(), c);
        paired |= edited.is_some();
        current = edited.unwrap_or_else(|| {
            let mut buffer = [0; 4];
            Edited::splice(
                &current.sql,
                current.selection.clone(),
                c.encode_utf8(&mut buffer),
            )
        });
    }
    paired.then_some(current)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn characters_typed_together_are_applied_in_order() {
        let mut tab = QueryTab::new("t", "SELECT ");
        tab.selection = 7..7;
        assert_eq!(type_all(&tab, "f('a')").unwrap().sql, "SELECT f('a')");
        assert_eq!(type_all(&tab, "abc"), None);
    }
}
