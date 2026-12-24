use dbcraft_core::{ColumnMeta, ResultSet, SortDirection};
use egui::{CursorIcon, FontId, Id, Pos2, Rect, Sense, Shape, Stroke, Vec2};

use crate::state::QueryTab;
use crate::theme::{self, Palette};
use crate::views::grid_select::select_column;
use crate::views::results_grid::GridRequests;

const SORT_WIDTH: f32 = 20.0;
const GRIP: f32 = 6.0;

/// Names of the columns. Clicking one selects it, its arrow sorts by it and its right edge
/// changes the width.
#[allow(clippy::too_many_arguments)]
pub fn render(
    ui: &mut egui::Ui,
    p: &Palette,
    id: Id,
    rs: &ResultSet,
    tab: &mut QueryTab,
    area: Rect,
    cells: Rect,
    sortable: bool,
    requests: &mut GridRequests,
) {
    let bar = Rect::from_min_max(area.min, Pos2::new(area.right(), cells.top()));
    ui.painter().rect_filled(bar, 0.0, p.bg_panel);
    let line = Stroke::new(1.0_f32, p.border);
    ui.painter().hline(bar.x_range(), bar.bottom() - 0.5, line);

    let clip = Rect::from_min_max(Pos2::new(cells.left(), bar.top()), cells.right_top());
    let visible: Vec<_> = tab.view.grid.visible_columns().collect();
    for (col, x, width) in visible {
        let Some(column) = rs.columns.get(col) else {
            break;
        };
        let rect = Rect::from_min_size(
            Pos2::new(cells.left() + x, bar.top()),
            Vec2::new(width, bar.height()),
        );
        let shown = rect.intersect(clip);
        let response = ui
            .interact(shown, id.with(("header", col)), Sense::click())
            .on_hover_text(describe(column, sortable));
        let direction = tab.view.query.direction(&column.name).filter(|_| sortable);
        paint(ui, p, column, rect, clip, sortable);

        if sortable {
            let arrow = Rect::from_min_max(
                Pos2::new(rect.right() - GRIP - SORT_WIDTH, rect.top()),
                Pos2::new(rect.right() - GRIP, rect.bottom()),
            );
            let over = response.hover_pos().is_some_and(|pos| arrow.contains(pos));
            paint_arrow(ui, p, arrow, clip, direction, over);
            // Enter and Space are a click too, wherever the mouse happens to be.
            if over && response.clicked_by(egui::PointerButton::Primary) {
                requests.sort = Some((col, ui.input(|i| i.modifiers.shift)));
            } else if response.clicked() {
                select_column(rs, tab, col);
            }
            response.context_menu(|ui| {
                if ui.button("Cambiar el orden").clicked() {
                    requests.sort = Some((col, false));
                    ui.close_menu();
                }
                if ui.button("Añadir al orden actual").clicked() {
                    requests.sort = Some((col, true));
                    ui.close_menu();
                }
            });
        } else if response.clicked() {
            select_column(rs, tab, col);
        }
        resize(ui, id, tab, col, rect, clip);
    }
}

fn describe(column: &ColumnMeta, sortable: bool) -> String {
    let mut text = format!("{}\n{}", column.name, column.data_type);
    if column.is_primary_key {
        text.push_str("\nClave primaria");
    }
    if sortable {
        text.push_str("\nFlecha: ordenar en el servidor. Mayús+clic añade otra columna.");
    }
    text
}

fn paint(ui: &egui::Ui, p: &Palette, column: &ColumnMeta, rect: Rect, clip: Rect, sortable: bool) {
    let painter = ui.painter().with_clip_rect(clip);
    let edge = Stroke::new(1.0_f32, p.border_subtle);
    painter.vline(rect.right() - 0.5, rect.y_range(), edge);

    let end = if sortable { SORT_WIDTH + GRIP } else { GRIP };
    let mut free = (rect.width() - 6.0 - end).max(0.0);
    let font = FontId::proportional(13.0);
    let name = theme::elided(ui, &column.name, font, p.text_primary, free);
    let mut x = rect.left() + 6.0;
    let y = rect.center().y;
    let size = name.size();
    painter.galley(Pos2::new(x, y - size.y * 0.5), name, p.text_primary);
    x += size.x + 6.0;
    free -= size.x + 6.0;
    if !column.data_type.is_empty() && free > 16.0 {
        let font = FontId::monospace(11.0);
        let kind = theme::elided(ui, &column.data_type, font, p.text_muted, free);
        let y = y - kind.size().y * 0.5;
        painter.galley(Pos2::new(x, y), kind, p.text_muted);
    }
}

/// Filled when the column has an order; two thin arrows otherwise.
fn paint_arrow(
    ui: &egui::Ui,
    p: &Palette,
    rect: Rect,
    clip: Rect,
    direction: Option<SortDirection>,
    hovered: bool,
) {
    let painter = ui.painter().with_clip_rect(clip);
    let triangle = |tip_y: f32, base_y: f32, color| {
        let x = rect.center().x;
        let points = vec![
            Pos2::new(x, tip_y),
            Pos2::new(x + 4.0, base_y),
            Pos2::new(x - 4.0, base_y),
        ];
        painter.add(Shape::convex_polygon(points, color, Stroke::NONE));
    };
    let y = rect.center().y;
    match direction {
        Some(SortDirection::Ascending) => triangle(y - 3.0, y + 3.0, p.accent_fg),
        Some(SortDirection::Descending) => triangle(y + 3.0, y - 3.0, p.accent_fg),
        None => {
            let color = if hovered {
                p.text_primary
            } else {
                p.text_muted
            };
            triangle(y - 6.0, y - 1.5, color);
            triangle(y + 6.0, y + 1.5, color);
        }
    }
}

fn resize(ui: &mut egui::Ui, id: Id, tab: &mut QueryTab, col: usize, rect: Rect, clip: Rect) {
    let grip = Rect::from_min_max(
        Pos2::new(rect.right() - GRIP, rect.top()),
        rect.right_bottom(),
    );
    if !clip.contains(grip.center()) {
        return;
    }
    let response = ui.interact(grip, id.with(("grip", col)), Sense::drag());
    if response.hovered() || response.dragged() {
        ui.ctx().set_cursor_icon(CursorIcon::ResizeColumn);
    }
    if response.dragged() {
        tab.view.grid.resize(col, response.drag_delta().x);
    }
}
