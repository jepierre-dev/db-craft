use dbcraft_core::ResultSet;
use egui::{Event, Key, Modifiers};

use crate::state::{CellPos, QueryTab};
use crate::views::grid_select::{everything, extend_to, select_range};
use crate::views::results_grid::{copy, toggle_delete, GridRequests};

const NAVIGATION: [Key; 8] = [
    Key::ArrowUp,
    Key::ArrowDown,
    Key::ArrowLeft,
    Key::ArrowRight,
    Key::PageUp,
    Key::PageDown,
    Key::Home,
    Key::End,
];

/// Keyboard of the results table. Shift extends the selection instead of moving it.
pub fn handle(
    ui: &egui::Ui,
    rs: &ResultSet,
    tab: &mut QueryTab,
    editable: bool,
    requests: &mut GridRequests,
) {
    if ui.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::A)) {
        select_range(tab, everything(rs));
        return;
    }
    let Some(cell) = tab
        .selected_cell
        .filter(|c| c.row < rs.rows.len() && c.col < rs.columns.len())
    else {
        return;
    };
    if ui.input(|i| i.events.iter().any(|e| matches!(e, Event::Copy))) {
        copy(ui, rs, tab, requests);
    }
    let pressed = |key| ui.input_mut(|i| i.consume_key(Modifiers::NONE, key));
    if pressed(Key::Escape) {
        tab.selected_cell = None;
        tab.view.anchor = None;
        return;
    }
    if editable && pressed(Key::Delete) {
        toggle_delete(rs, tab, cell.row);
        return;
    }

    let page = tab.view.grid.page();
    let last = CellPos {
        row: rs.rows.len() - 1,
        col: rs.columns.len() - 1,
    };
    let (key, modifiers) = ui.input_mut(|i| {
        let modifiers = i.modifiers;
        let mut keys = NAVIGATION.into_iter();
        // With the modifiers as they are, or `Ctrl+Home` would not match.
        (keys.find(|key| i.consume_key(modifiers, *key)), modifiers)
    });
    let Some(key) = key else {
        return;
    };
    let to = destination(cell, last, page, key, modifiers.command);
    // At the last row, insisting asks for the next page.
    requests.more |= to.row == last.row && matches!(key, Key::ArrowDown | Key::PageDown | Key::End);
    if modifiers.shift {
        extend_to(tab, to);
    } else {
        tab.view.anchor = None;
        tab.selected_cell = Some(to);
    }
    tab.view.grid.reveal(to.row, to.col, rs.rows.len());
}

fn destination(cell: CellPos, last: CellPos, page: usize, key: Key, command: bool) -> CellPos {
    let CellPos { row, col } = cell;
    let (row, col) = match (key, command) {
        (Key::ArrowUp, true) => (0, col),
        (Key::ArrowDown, true) => (last.row, col),
        (Key::ArrowLeft, true) => (row, 0),
        (Key::ArrowRight, true) => (row, last.col),
        (Key::Home, true) => (0, 0),
        (Key::End, true) => (last.row, last.col),
        (Key::ArrowUp, false) => (row.saturating_sub(1), col),
        (Key::ArrowDown, false) => (row + 1, col),
        (Key::ArrowLeft, false) => (row, col.saturating_sub(1)),
        (Key::ArrowRight, false) => (row, col + 1),
        (Key::PageUp, _) => (row.saturating_sub(page), col),
        (Key::PageDown, _) => (row + page, col),
        (Key::Home, false) => (row, 0),
        (Key::End, false) => (row, last.col),
        _ => (row, col),
    };
    CellPos {
        row: row.min(last.row),
        col: col.min(last.col),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_never_leave_the_table() {
        let last = CellPos { row: 99, col: 4 };
        let go = |row, col, key, command| {
            let to = destination(CellPos { row, col }, last, 20, key, command);
            (to.row, to.col)
        };
        assert_eq!(go(0, 0, Key::ArrowUp, false), (0, 0));
        assert_eq!(go(99, 4, Key::ArrowRight, false), (99, 4));
        assert_eq!(go(90, 2, Key::PageDown, false), (99, 2));
        assert_eq!(go(50, 2, Key::Home, false), (50, 0));
        assert_eq!(go(50, 2, Key::End, true), (99, 4));
        assert_eq!(go(50, 2, Key::ArrowDown, true), (99, 2));
    }
}
