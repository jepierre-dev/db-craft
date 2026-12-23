//! What is selected in the grid: one rectangle of cells, changed with the mouse or from code.
use dbcraft_core::{CellRange, ResultSet};
use egui::{PointerButton, Rect};

use crate::state::{selected_range, CellPos, QueryTab};

pub fn select_with_mouse(
    ui: &egui::Ui,
    response: &egui::Response,
    cells: Rect,
    rs: &ResultSet,
    tab: &mut QueryTab,
) {
    let Some(pointer) = response.interact_pointer_pos().or(response.hover_pos()) else {
        return;
    };
    let rows = rs.rows.len();
    let local = pointer - cells.min;
    let Some((row, col)) = tab.view.grid.cell_at(local.x, local.y, rows) else {
        return;
    };
    let on_gutter = local.x < 0.0;
    let to = CellPos { row, col };
    let (pressed, shift) = ui.input(|i| {
        let left = i.pointer.button_pressed(PointerButton::Primary);
        (left && response.contains_pointer(), i.modifiers.shift)
    });

    if pressed {
        // Whatever had the keyboard, usually the editor, gives it to the grid.
        ui.memory_mut(|m| {
            if let Some(focused) = m.focused() {
                m.surrender_focus(focused);
            }
        });
        if on_gutter {
            select_rows(tab, row, shift, rs.columns.len());
        } else if shift {
            extend_to(tab, to);
        } else {
            tab.view.anchor = None;
            tab.selected_cell = Some(to);
        }
    } else if response.dragged_by(PointerButton::Primary) {
        let started_on_gutter = ui
            .input(|i| i.pointer.press_origin())
            .is_some_and(|origin| origin.x < cells.left());
        if started_on_gutter {
            select_rows(tab, row, true, rs.columns.len());
        } else {
            extend_to(tab, to);
        }
        // Dragging past an edge scrolls towards it.
        if !cells.contains(pointer) {
            tab.view.grid.reveal(row, col, rows);
            let push = if local.y < 0.0 {
                -1.0
            } else if local.y > cells.height() {
                1.0
            } else {
                0.0
            };
            let top = tab.view.grid.top() + push * 18.0;
            let left = tab.view.grid.left();
            tab.view.grid.scroll_to(left, top, rows);
            ui.ctx().request_repaint();
        }
    } else if response.secondary_clicked() {
        // The menu acts on the selection, so it must include the cell under the pointer.
        let selected = tab
            .selected_cell
            .is_some_and(|c| selected_range(c, tab.view.anchor).contains(row, col));
        if !selected {
            tab.view.anchor = None;
            tab.selected_cell = Some(to);
        }
    }
}

/// Moves the active corner of the selection, leaving the other one where it was.
pub fn extend_to(tab: &mut QueryTab, to: CellPos) {
    let start = tab.view.anchor.or(tab.selected_cell).unwrap_or(to);
    tab.view.anchor = (start != to).then_some(start);
    tab.selected_cell = Some(to);
}

pub fn select_rows(tab: &mut QueryTab, row: usize, extend: bool, columns: usize) {
    let first = match (extend, tab.view.anchor.or(tab.selected_cell)) {
        (true, Some(start)) => start.row,
        _ => row,
    };
    let last_col = columns.saturating_sub(1);
    tab.view.anchor = Some(CellPos {
        row: first,
        col: last_col,
    });
    tab.selected_cell = Some(CellPos { row, col: 0 });
}

pub fn select_range(tab: &mut QueryTab, range: CellRange) {
    if range.cells() == 0 {
        return;
    }
    tab.selected_cell = Some(CellPos {
        row: range.rows.start,
        col: range.cols.start,
    });
    tab.view.anchor = Some(CellPos {
        row: range.rows.end - 1,
        col: range.cols.end - 1,
    });
}

/// Every row read so far.
pub fn everything(rs: &ResultSet) -> CellRange {
    CellRange {
        rows: 0..rs.rows.len(),
        cols: 0..rs.columns.len(),
    }
}

/// Used by the header to select a whole column.
pub fn select_column(rs: &ResultSet, tab: &mut QueryTab, col: usize) {
    let rows = 0..rs.rows.len();
    select_range(
        tab,
        CellRange {
            rows,
            cols: col..col + 1,
        },
    );
}
