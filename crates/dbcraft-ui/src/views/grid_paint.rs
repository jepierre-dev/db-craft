use std::sync::Arc;

use dbcraft_core::{CellRange, CellRef, PendingRows, ResultSet, RowAccess};
use egui::text::{LayoutJob, TextFormat, TextWrapping};
use egui::{Color32, FontId, Galley, Pos2, Rect, Stroke, StrokeKind, Vec2};

use crate::state::grid::ROW_HEIGHT;
use crate::state::QueryTab;
use crate::theme::Palette;

/// Text worth laying out in a cell; the inspector shows the rest.
const MAX_CHARS: usize = 400;
const PADDING: f32 = 6.0;
const LOST: &str = "no disponible";

pub struct Painted {
    /// Area of the cells, without header, row numbers or scroll bars.
    pub cells: Rect,
    pub gutter: f32,
    pub selection: Option<CellRange>,
    pub hover: Option<Pos2>,
}

#[derive(Clone, Copy)]
struct Look {
    active: bool,
    selected: bool,
    modified: bool,
    deleted: bool,
    lost: bool,
}

/// Paints the visible rows and nothing else. Returns the text under the pointer when it does
/// not fit in its cell, and adds to `load` the rows that have to come from disk.
pub fn paint_rows(
    ui: &egui::Ui,
    p: &Palette,
    rs: &ResultSet,
    tab: &QueryTab,
    painted: &Painted,
    load: &mut Vec<PendingRows>,
) -> Option<String> {
    let grid = &tab.view.grid;
    let area = painted.cells;
    let painter = ui.painter_at(area);
    let numbers = ui.painter_at(Rect::from_min_max(
        Pos2::new(area.left() - painted.gutter, area.top()),
        area.left_bottom(),
    ));
    let lines = Stroke::new(1.0_f32, p.border_subtle);
    let mut cut_text = None;
    // The only text buffer of the frame, reused by every cell.
    let mut text = String::new();

    for row in grid.visible_rows(rs.rows.len()) {
        let top = area.top() + grid.row_offset(row);
        let line = Rect::from_min_size(
            Pos2::new(area.left() - painted.gutter, top),
            Vec2::new(painted.gutter + area.width(), ROW_HEIGHT),
        );
        if row % 2 == 1 {
            painter.rect_filled(line, 0.0, p.row_stripe);
            numbers.rect_filled(line, 0.0, p.row_stripe);
        }
        let deleted = tab.changes.deleted_rows.contains(&row);
        paint_number(&numbers, p, line, painted, row, deleted, &mut text);

        let mut lost = false;
        let view = match rs.rows.access(row) {
            Some(RowAccess::Ready(view)) => Some(view),
            Some(RowAccess::Pending(rows)) => {
                lost = rows.is_lost();
                if rows.claim() {
                    load.push(rows);
                }
                None
            }
            None => break,
        };
        for (col, x, width) in grid.visible_columns() {
            let rect = Rect::from_min_size(
                Pos2::new(area.left() + x, top),
                Vec2::new(width, ROW_HEIGHT),
            );
            painter.vline(rect.right() - 0.5, rect.y_range(), lines);
            let staged = tab.changes.updates.get(&(row, col));
            let active = tab
                .selected_cell
                .is_some_and(|c| (c.row, c.col) == (row, col));
            let look = Look {
                active,
                selected: painted
                    .selection
                    .as_ref()
                    .is_some_and(|s| s.contains(row, col)),
                modified: staged.is_some(),
                deleted,
                lost,
            };
            let cell = match (staged, &view) {
                (Some(value), _) => Some(CellRef::from(value)),
                (None, Some(view)) => Some(view.cell(col)),
                (None, None) => None,
            };
            let elided = paint_cell(&painter, p, rect, cell, look, &mut text);
            if elided && painted.hover.is_some_and(|pos| rect.contains(pos)) {
                if let Some(cell) = cell {
                    let mut full = String::new();
                    if cell.write_line(&mut full, MAX_CHARS) {
                        full.push('…');
                    }
                    cut_text = Some(full);
                }
            }
        }
    }
    cut_text
}

fn paint_number(
    painter: &egui::Painter,
    p: &Palette,
    line: Rect,
    painted: &Painted,
    row: usize,
    deleted: bool,
    text: &mut String,
) {
    let selected = painted
        .selection
        .as_ref()
        .is_some_and(|s| s.rows.contains(&row));
    let color = match (deleted, selected) {
        (true, _) => p.danger,
        (_, true) => p.text_primary,
        _ => p.text_muted,
    };
    // Rows to delete also say so with a mark: color alone is not enough.
    text.clear();
    let _ = std::fmt::Write::write_fmt(
        text,
        format_args!("{}{}", if deleted { "× " } else { "" }, row + 1),
    );
    painter.text(
        Pos2::new(line.left() + painted.gutter - PADDING, line.center().y),
        egui::Align2::RIGHT_CENTER,
        text.as_str(),
        FontId::monospace(12.0),
        color,
    );
}

/// Returns true if the text did not fit.
fn paint_cell(
    painter: &egui::Painter,
    p: &Palette,
    rect: Rect,
    cell: Option<CellRef<'_>>,
    look: Look,
    text: &mut String,
) -> bool {
    if look.selected {
        painter.rect_filled(rect, 0.0, p.bg_selected);
    } else if look.modified {
        painter.rect_filled(rect, 0.0, p.warning_bg);
    }
    if look.active {
        let stroke = Stroke::new(1.5_f32, p.accent);
        painter.rect_stroke(rect, 0.0, stroke, StrokeKind::Inside);
    }
    let Some(cell) = cell else {
        if look.lost {
            // Its row could not be read: it must not look like NULL or like an empty text.
            let font = FontId::proportional(12.0);
            let width = rect.width() - PADDING * 2.0;
            let galley = layout(painter, LOST, font, p.warning, width, true, false);
            let y = rect.center().y - galley.size().y * 0.5;
            painter.galley(Pos2::new(rect.left() + PADDING, y), galley, p.warning);
            return false;
        }
        // Its row is on the way from the temporary file.
        let center = rect.left_center() + Vec2::new(PADDING, 0.0);
        let align = egui::Align2::LEFT_CENTER;
        painter.text(center, align, "…", FontId::proportional(13.0), p.text_muted);
        return false;
    };

    let is_number = cell.is_number();
    let width = rect.width() - PADDING * 2.0;
    // No glyph is narrower than 3 px at this size, so more characters could never be seen.
    let max_chars = ((width / 3.0) as usize).clamp(8, MAX_CHARS);
    let cut = cell.write_line(text, max_chars);
    let color = if look.deleted {
        p.danger
    } else if look.selected {
        p.text_primary
    } else if look.modified {
        p.warning
    } else if cell.is_null() {
        p.null_fg
    } else {
        p.text_primary
    };
    let font = match (is_number, cell.is_null()) {
        (true, _) => FontId::monospace(13.0),
        (_, true) => FontId::proportional(12.0),
        _ => FontId::proportional(13.0),
    };
    let galley = layout(
        painter,
        text,
        font,
        color,
        width,
        cell.is_null(),
        look.deleted,
    );
    let elided = cut || galley.elided;
    let x = if is_number {
        rect.right() - PADDING - galley.size().x
    } else {
        rect.left() + PADDING
    };
    let y = rect.center().y - galley.size().y * 0.5;
    painter.galley(Pos2::new(x, y), galley, color);
    elided
}

fn layout(
    painter: &egui::Painter,
    text: &str,
    font: FontId,
    color: Color32,
    width: f32,
    italics: bool,
    strikethrough: bool,
) -> Arc<Galley> {
    let mut format = TextFormat::simple(font, color);
    format.italics = italics;
    if strikethrough {
        format.strikethrough = Stroke::new(1.0_f32, color);
    }
    let mut job = LayoutJob::single_section(text.to_owned(), format);
    job.wrap = TextWrapping::truncate_at_width(width.max(0.0));
    job.break_on_newline = false;
    painter.layout_job(job)
}
