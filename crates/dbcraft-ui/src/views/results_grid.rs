use dbcraft_core::{DbValue, PendingRows, ResultSet, RowAccess};
use egui::{Id, Margin, Pos2, Rect, RichText, Sense, Vec2, WidgetInfo};

use crate::runtime::CopyFormat;
use crate::state::{selected_range, QueryTab};
use crate::theme::{self, Palette};
use crate::views::cell_inspector::{current_value, editable_text, original_row};
use crate::views::grid_select::{everything, select_range, select_rows, select_with_mouse};
use crate::views::{grid_header, grid_keys, grid_paint, grid_scrollbar};

/// Rows measured to guess a comfortable initial width for each column.
const SAMPLE_ROWS: usize = 40;
pub const HEADER_HEIGHT: f32 = 30.0;
/// Screens of rows left below when the next page is requested, so scrolling never waits.
const SCREENS_AHEAD: usize = 3;

/// What the grid needs from the rest of the program, decided while painting it.
#[derive(Default)]
pub struct GridRequests {
    /// Visible rows that are only on disk.
    pub load: Vec<PendingRows>,
    /// The user is getting to the end of the rows read so far.
    pub more: bool,
    pub copy: Option<CopyFormat>,
    /// Copying was not possible because the value is not in memory.
    pub copy_failed: Option<&'static str>,
    /// Column to sort by, and whether to keep the others.
    pub sort: Option<(usize, bool)>,
}

#[derive(Clone, Copy)]
pub struct GridOptions {
    pub editable: bool,
    /// Nothing else is using the keyboard.
    pub keyboard: bool,
    pub sortable: bool,
    pub height: f32,
}

/// Table of results. Everything is painted by hand and only for the cells on screen, so a
/// frame costs the same with ten rows as with ten million.
pub fn render_result_grid(
    ui: &mut egui::Ui,
    p: &Palette,
    rs: &ResultSet,
    tab: &mut QueryTab,
    options: GridOptions,
) -> GridRequests {
    let mut requests = GridRequests::default();
    if rs.columns.is_empty() {
        note(ui, p, "La consulta no devolvió columnas.");
        return requests;
    }
    if tab.view.grid.result_id != Some(tab.result_id) {
        tab.view.grid.result_id = Some(tab.result_id);
        tab.view.grid.widths = (0..rs.columns.len())
            .map(|col| initial_width(rs, col))
            .collect();
    }

    let size = Vec2::new(ui.available_width(), options.height);
    let (area, _) = ui.allocate_exact_size(size, Sense::hover());
    let digits = rs.rows.len().max(1).ilog10() + 1;
    let gutter = (digits as f32 * 8.0 + 18.0).max(48.0);
    let bar = grid_scrollbar::THICKNESS;
    let cells = Rect::from_min_max(
        area.min + Vec2::new(gutter, HEADER_HEIGHT),
        area.max - Vec2::splat(bar),
    );
    tab.view.grid.viewport = [cells.width().max(0.0), cells.height().max(0.0)];

    let id = Id::unique(("result_grid", tab.id));
    let rows = rs.rows.len();
    let free = ui.memory(|m| m.focused().is_none());
    if options.keyboard && free && rows > 0 {
        grid_keys::handle(ui, rs, tab, options.editable, &mut requests);
    }
    let body = Rect::from_min_max(Pos2::new(area.left(), cells.top()), cells.max);
    let response = ui.interact(body, id.with("cells"), Sense::click_and_drag());
    if rows > 0 {
        select_with_mouse(ui, &response, cells, rs, tab);
    }
    let pushing_down = scroll_with_wheel(ui, area, rows, tab);
    grid_scrollbar::vertical(ui, p, id, cells, rows, &mut tab.view.grid);
    grid_scrollbar::horizontal(ui, p, id, cells, rows, &mut tab.view.grid);

    let selection = tab
        .selected_cell
        .map(|c| selected_range(c, tab.view.anchor));
    let painted = grid_paint::Painted {
        cells,
        gutter,
        selection,
        hover: response.hover_pos(),
    };
    let cut_text = grid_paint::paint_rows(ui, p, rs, tab, &painted, &mut requests.load);
    grid_header::render(
        ui,
        p,
        id,
        rs,
        tab,
        area,
        cells,
        options.sortable,
        &mut requests,
    );

    let response = match cut_text {
        Some(text) if !response.context_menu_opened() => response.on_hover_text_at_pointer(text),
        _ => response,
    };
    response.widget_info(|| describe(rs, tab, ui.is_enabled()));
    response.context_menu(|ui| context_menu(ui, rs, tab, options.editable, &mut requests));

    if rows == 0 {
        let mut inner = ui.new_child(egui::UiBuilder::new().max_rect(cells));
        note(&mut inner, p, "La consulta no devolvió filas.");
    }
    // The inspector shows the selected row even when it is not on screen.
    if let Some(RowAccess::Pending(row)) =
        tab.selected_cell.and_then(|cell| rs.rows.access(cell.row))
    {
        if row.claim() {
            requests.load.push(row);
        }
    }
    let visible = tab.view.grid.visible_rows(rows);
    let near_end = visible.end + visible.len() * SCREENS_AHEAD >= rows;
    // The first page is enough until the user moves, or tries to when everything fits.
    requests.more |= near_end && (tab.view.grid.top() > 0.0 || pushing_down);
    requests
}

/// What to say instead of a value that is not in memory, so it never looks empty.
fn missing(rs: &ResultSet, row: usize) -> &'static str {
    if rs.rows.is_lost(row) {
        "valor no disponible"
    } else {
        "leyendo la fila"
    }
}

fn note(ui: &mut egui::Ui, p: &Palette, text: &str) {
    egui::Frame::new()
        .inner_margin(Margin::same(12))
        .show(ui, |ui| ui.label(RichText::new(text).color(p.text_muted)));
}

/// What a screen reader says about the grid: the selected cell and its value.
fn describe(rs: &ResultSet, tab: &QueryTab, enabled: bool) -> WidgetInfo {
    let mut text = String::from("Tabla de resultados");
    if let Some(cell) = tab.selected_cell {
        let value = current_value(rs, tab, cell).map(|v| v.display_compact());
        let column = rs.columns.get(cell.col).map_or("", |c| c.name.as_str());
        text = format!(
            "{text}. Fila {}, {column}: {}",
            cell.row + 1,
            value.unwrap_or_else(|| missing(rs, cell.row).to_string())
        );
    }
    WidgetInfo::labeled(egui::Role::Unknown, enabled, text)
}

/// Returns true while the user scrolls down.
fn scroll_with_wheel(ui: &egui::Ui, area: Rect, rows: usize, tab: &mut QueryTab) -> bool {
    let grid = &mut tab.view.grid;
    let mut delta = Vec2::ZERO;
    if ui.rect_contains_pointer(area) {
        delta = ui.input_mut(|i| std::mem::take(&mut i.smooth_scroll_delta));
    }
    let (left, top) = (grid.left() - delta.x, grid.top() - f64::from(delta.y));
    grid.scroll_to(left, top, rows);
    delta.y < 0.0
}

fn context_menu(
    ui: &mut egui::Ui,
    rs: &ResultSet,
    tab: &mut QueryTab,
    editable: bool,
    requests: &mut GridRequests,
) {
    for (label, format) in [
        ("Copiar (Ctrl+C)", CopyFormat::Tsv { headers: false }),
        ("Copiar con encabezados", CopyFormat::Tsv { headers: true }),
        ("Copiar como JSON", CopyFormat::Json),
    ] {
        if ui.button(theme::keys(ui.ctx(), label)).clicked() {
            requests.copy = Some(format);
            ui.close();
        }
    }
    let Some(cell) = tab.selected_cell else {
        return;
    };
    ui.separator();
    if ui.button("Seleccionar fila").clicked() {
        select_rows(tab, cell.row, false, rs.columns.len());
        ui.close();
    }
    let all = theme::keys(ui.ctx(), "Seleccionar todo (Ctrl+A)");
    if ui.button(all).clicked() {
        select_range(tab, everything(rs));
        ui.close();
    }
    if editable {
        ui.separator();
        let label = if tab.changes.deleted_rows.contains(&cell.row) {
            "No eliminar la fila"
        } else {
            "Marcar fila para eliminar (Supr)"
        };
        let known = original_row(rs, tab, cell.row).is_some();
        if ui.add_enabled(known, egui::Button::new(label)).clicked() {
            toggle_delete(rs, tab, cell.row);
            ui.close();
        }
    }
}

/// Does nothing to a row that is not in memory: its key would be unknown.
pub fn toggle_delete(rs: &ResultSet, tab: &mut QueryTab, row: usize) {
    if let Some(original) = original_row(rs, tab, row) {
        tab.changes.keep_original(row, original);
        tab.changes.toggle_delete_row(row);
    }
}

/// Clipboard text of a single cell: complete, unlike what fits in the grid.
pub fn copyable(value: &DbValue) -> String {
    editable_text(value).unwrap_or_else(|| value.display_compact())
}

/// Copies one cell exactly, or asks for the text of several.
pub fn copy(ui: &egui::Ui, rs: &ResultSet, tab: &QueryTab, requests: &mut GridRequests) {
    match tab.selected_cell {
        Some(cell) if tab.view.anchor.is_none() => {
            if let Some(value) = current_value(rs, tab, cell) {
                ui.ctx().copy_text(copyable(&value));
            } else {
                requests.copy_failed = Some(missing(rs, cell.row));
            }
        }
        Some(_) => requests.copy = Some(CopyFormat::Tsv { headers: false }),
        None => {}
    }
}

fn initial_width(rs: &ResultSet, col: usize) -> f32 {
    let meta = &rs.columns[col];
    let header =
        meta.name.chars().count() as f32 * 7.6 + meta.data_type.chars().count() as f32 * 6.8 + 44.0;
    let mut text = String::new();
    let longest = (0..rs.rows.len().min(SAMPLE_ROWS))
        .filter_map(|row| rs.rows.view(row))
        .map(|view| {
            view.cell(col).write_line(&mut text, 60);
            text.chars().count()
        })
        .max()
        .unwrap_or(0) as f32;
    header.max(longest * 7.6 + 22.0).clamp(72.0, 320.0)
}

#[cfg(test)]
#[path = "results_grid_tests.rs"]
mod tests;
