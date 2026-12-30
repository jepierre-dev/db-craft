use std::ops::Range;

use dbcraft_core::format_statements_in;
use egui::text::{CCursor, CCursorRange};
use egui::text_edit::TextEditState;
use uuid::Uuid;

use crate::app::undo_memory::forget_limit;
use crate::app::DbCraftApp;
use crate::state::line_ops::{duplicate, move_lines, toggle_comment, Direction};
use crate::state::text_edit::{char_range, Edited};
use crate::state::{Level, QueryTab};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EditorCommand {
    ToggleComment,
    Duplicate,
    Move(Direction),
    Format,
}

pub fn editor_id(tab: Uuid) -> egui::Id {
    egui::Id::unique(("sql_editor", tab))
}

pub fn filter_id(tab: Uuid) -> egui::Id {
    egui::Id::unique(("result_filter", tab))
}

/// Applies an edit made by us, so that a single Ctrl+Z reverts exactly that.
pub fn apply_edit(ctx: &egui::Context, tab: &mut QueryTab, edited: Edited) {
    let selection = tab.valid_selection();
    tab.selection = edited.selection.clone();
    tab.cursor = tab.selection.end;
    edit_text(ctx, editor_id(tab.id), &mut tab.sql, selection, edited);
    tab.touch();
}

/// The same for any text box, which had `selection` selected.
pub fn edit_text(
    ctx: &egui::Context,
    id: egui::Id,
    text: &mut String,
    selection: Range<usize>,
    edited: Edited,
) {
    let mut state = TextEditState::load(ctx, id).unwrap_or_default();
    let before = (cursor_range(text, selection), std::mem::take(text));
    *text = edited.sql;
    let range = cursor_range(text, edited.selection);
    let after = (range, text.clone());

    let mut undoer = state.undoer();
    undoer.add_undo(&before);
    // Feeding the new state is what discards the redo steps of the previous one.
    undoer.feed_state(ctx.input(|i| i.time), &after);
    undoer.add_undo(&after);
    state.set_undoer(undoer);
    state.cursor.set_char_range(Some(range));
    state.store(ctx, id);
}

/// Makes the text box show the cursor and the selection of the tab.
pub fn place_cursor(ctx: &egui::Context, tab: &QueryTab) {
    let id = editor_id(tab.id);
    let mut state = TextEditState::load(ctx, id).unwrap_or_default();
    let range = cursor_range(&tab.sql, tab.valid_selection());
    state.cursor.set_char_range(Some(range));
    state.store(ctx, id);
}

/// Drops the cursor and the undo steps of an editor whose text is no longer the same.
pub fn forget_editor(ctx: &egui::Context, tab: Uuid) {
    ctx.data_mut(|d| d.remove::<TextEditState>(editor_id(tab)));
    forget_limit(ctx, tab);
}

fn cursor_range(sql: &str, selection: Range<usize>) -> CCursorRange {
    let chars = char_range(sql, selection);
    CCursorRange::two(CCursor::new(chars.start), CCursor::new(chars.end))
}

impl DbCraftApp {
    pub(crate) fn focus_active_editor(&mut self) {
        self.focus_editor = true;
        if let Some(tab) = self.tabs.get(self.active_tab_idx) {
            place_cursor(&self.ctx, tab);
        }
    }

    pub(crate) fn run_editor_command(&mut self, command: EditorCommand) {
        let Some(tab) = self.tabs.get(self.active_tab_idx) else {
            return;
        };
        let (sql, selection) = (&tab.sql, tab.valid_selection());
        let edited = match command {
            EditorCommand::ToggleComment => toggle_comment(sql, selection),
            EditorCommand::Duplicate => duplicate(sql, selection),
            EditorCommand::Move(direction) => move_lines(sql, selection, direction),
            EditorCommand::Format => {
                self.format_active_tab();
                return;
            }
        };
        self.edit_active_tab(edited);
    }

    pub(crate) fn edit_active_tab(&mut self, edited: Option<Edited>) {
        if let (Some(tab), Some(edited)) = (self.tabs.get_mut(self.active_tab_idx), edited) {
            apply_edit(&self.ctx, tab, edited);
            self.reveal_cursor = true;
        }
    }

    pub(crate) fn select_in_active_tab(&mut self, selection: Range<usize>) {
        if let Some(tab) = self.tabs.get_mut(self.active_tab_idx) {
            tab.cursor = selection.end;
            tab.selection = selection;
            place_cursor(&self.ctx, tab);
            self.reveal_cursor = true;
        }
    }

    /// Formats the statements of the selection or, without one, the whole console.
    fn format_active_tab(&mut self) {
        let Some(tab) = self.tabs.get(self.active_tab_idx) else {
            return;
        };
        if tab.sql.trim().is_empty() {
            return;
        }
        let range = if tab.selection.is_empty() {
            0..tab.sql.len()
        } else {
            tab.valid_selection()
        };
        let Some((range, text)) = format_statements_in(&tab.sql, range, self.active_engine())
        else {
            self.messages.notify(
                Level::Warning,
                "No se formateó: hay texto que no se puede interpretar sin riesgo, por ejemplo \
                 corchetes o comillas sin cerrar.",
            );
            return;
        };
        if tab.sql[range.clone()] == text {
            return;
        }
        let cursor = same_place(&tab.sql, &range, tab.cursor, &text);
        let mut edited = Edited::splice(&tab.sql, range, &text);
        edited.selection = cursor..cursor;
        self.edit_active_tab(Some(edited));
    }
}

/// Where the cursor goes after formatting: next to the same character, ignoring white space.
fn same_place(sql: &str, range: &Range<usize>, cursor: usize, formatted: &str) -> usize {
    if cursor <= range.start {
        return cursor;
    }
    if cursor > range.end {
        return cursor - range.len() + formatted.len();
    }
    let visible = |text: &str| text.chars().filter(|c| !c.is_whitespace()).count();
    let mut left = visible(&sql[range.start..cursor]);
    for (at, c) in formatted.char_indices() {
        if left == 0 {
            return range.start + at;
        }
        if !c.is_whitespace() {
            left -= 1;
        }
    }
    range.start + formatted.len()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::text_edit::byte_offset;
    use crate::test_frames::{draw, with_modifiers};
    use egui::{Event, Key, Modifiers};

    /// Draws one frame of a focused text box over the tab, as the real editor does.
    fn frame(ctx: &egui::Context, tab: &mut QueryTab, key: Option<Key>) {
        let modifiers = Modifiers::COMMAND;
        let events = key.map(|key| Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers,
        });
        let input = egui::RawInput {
            events: with_modifiers(modifiers, events.into_iter().collect()),
            ..egui::RawInput::default()
        };
        draw(ctx, input, |ui| {
            egui::CentralPanel::default().show(ui, |ui| {
                let id = editor_id(tab.id);
                ui.memory_mut(|m| m.request_focus(id));
                let output = egui::TextEdit::multiline(&mut tab.sql).id(id).show(ui);
                if let Some(range) = output.cursor_range {
                    let at = byte_offset(&tab.sql, range.primary.index.0);
                    tab.selection = at..at;
                }
            });
        });
    }

    #[test]
    fn each_command_is_one_undo_step_and_can_be_redone() {
        let ctx = crate::test_frames::context();
        let mut tab = QueryTab::new("t", "uno\ndos");
        frame(&ctx, &mut tab, None);
        for _ in 0..2 {
            let edited = duplicate(&tab.sql, 0..0).unwrap();
            apply_edit(&ctx, &mut tab, edited);
            frame(&ctx, &mut tab, None);
        }
        assert_eq!(tab.sql, "uno\nuno\nuno\ndos");
        frame(&ctx, &mut tab, Some(Key::Z));
        assert_eq!(tab.sql, "uno\nuno\ndos");
        frame(&ctx, &mut tab, Some(Key::Z));
        assert_eq!(tab.sql, "uno\ndos");
        frame(&ctx, &mut tab, Some(Key::Y));
        assert_eq!(tab.sql, "uno\nuno\ndos");
    }

    #[test]
    fn a_command_after_undoing_discards_the_old_redo() {
        let ctx = crate::test_frames::context();
        let mut tab = QueryTab::new("t", "a");
        frame(&ctx, &mut tab, None);
        apply_edit(&ctx, &mut tab, Edited::splice("a", 1..1, "b"));
        frame(&ctx, &mut tab, Some(Key::Z));
        assert_eq!(tab.sql, "a");
        apply_edit(&ctx, &mut tab, Edited::splice("a", 1..1, "c"));
        frame(&ctx, &mut tab, Some(Key::Y));
        assert_eq!(tab.sql, "ac");
    }

    #[test]
    fn formatting_keeps_the_cursor_next_to_the_same_character() {
        let sql = "x; select  a from t";
        let formatted = "SELECT a\nFROM t";
        let at = same_place(sql, &(3..19), 12, formatted);
        assert_eq!(at, 3 + "SELECT a".len());
        assert_eq!(same_place(sql, &(3..19), 1, formatted), 1);
    }
}
