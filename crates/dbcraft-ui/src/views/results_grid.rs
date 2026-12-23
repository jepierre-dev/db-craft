use dbcraft_core::{format_row_json, format_row_tsv, DbValue, ResultSet};
use egui::{Event, Key, Margin, Modifiers, RichText, Sense, Stroke, UiBuilder, Vec2};
use egui_extras::{Column, TableBuilder, TableRow};

use crate::state::{CellPos, QueryTab};
use crate::theme::{self, Palette};
use crate::views::cell_inspector::editable_text;

/// Rows measured to guess a comfortable initial width for each column.
const SAMPLE_ROWS: usize = 40;
const HEADER_HEIGHT: f32 = 30.0;

/// Virtualized table of results. Clicking or moving with the arrows selects a cell, which the
/// inspector below shows in full.
pub fn render_result_grid(
    ui: &mut egui::Ui,
    p: &Palette,
    rs: &ResultSet,
    tab: &mut QueryTab,
    editable: bool,
    keyboard: bool,
    height: f32,
) {
    if rs.columns.is_empty() {
        egui::Frame::new()
            .inner_margin(Margin::same(12))
            .show(ui, |ui| {
                ui.label(RichText::new("La consulta no devolvió columnas.").color(p.text_muted));
            });
        return;
    }

    let previous = tab.selected_cell;
    let mut selected = previous.filter(|c| c.row < rs.rows.len() && c.col < rs.columns.len());
    let mut moved = false;
    if keyboard && ui.memory(|m| m.focused().is_none()) {
        if let Some(cell) = selected {
            match handle_keys(ui, rs, tab, cell, editable) {
                KeyOutcome::Moved(to) => {
                    selected = Some(to);
                    moved = true;
                }
                KeyOutcome::Closed => selected = None,
                KeyOutcome::None => {}
            }
        }
    }
    let mut toggle_delete = None;

    // A fixed area: the table must not push the cell inspector out of the window.
    let size = Vec2::new(ui.available_width(), height);
    let (area, _) = ui.allocate_exact_size(size, Sense::hover());
    let mut grid_ui = ui.new_child(UiBuilder::new().max_rect(area));
    let ui = &mut grid_ui;
    let body_height = (height - HEADER_HEIGHT - 14.0).max(40.0);

    egui::ScrollArea::horizontal()
        .id_salt(("result_grid_hscroll", tab.id))
        .auto_shrink([false, false])
        .max_height(height)
        .show(ui, |ui| {
            let mut builder = TableBuilder::new(ui)
                .id_salt(("result_grid", tab.id, tab.result_id))
                .striped(true)
                .resizable(true)
                .sense(Sense::click())
                .min_scrolled_height(0.0)
                .max_scroll_height(body_height)
                .cell_layout(egui::Layout::left_to_right(egui::Align::Center))
                .column(Column::initial(48.0).at_least(36.0));
            for col in 0..rs.columns.len() {
                builder = builder.column(
                    Column::initial(initial_width(rs, col))
                        .at_least(56.0)
                        .clip(true),
                );
            }
            if let (true, Some(cell)) = (moved, selected) {
                builder = builder.scroll_to_row(cell.row, None);
            }

            builder
                .header(HEADER_HEIGHT, |mut header| {
                    render_header(&mut header, rs, p)
                })
                .body(|body| {
                    body.rows(26.0, rs.rows.len(), |mut row| {
                        let row_idx = row.index();
                        let values = &rs.rows[row_idx];
                        let is_deleted = tab.changes.deleted_rows.contains(&row_idx);

                        row.col(|ui| render_row_number(ui, p, row_idx, is_deleted));
                        for (col_idx, original) in values.iter().enumerate() {
                            let pos = CellPos {
                                row: row_idx,
                                col: col_idx,
                            };
                            let staged = tab.changes.updates.get(&(row_idx, col_idx));
                            let look = CellLook {
                                selected: selected == Some(pos),
                                modified: staged.is_some(),
                                deleted: is_deleted,
                            };
                            let value = staged.unwrap_or(original);
                            let (rect, resp) = row.col(|ui| {
                                render_cell(ui, p, value, look);
                                if look.selected && moved {
                                    ui.scroll_to_rect(ui.max_rect(), None);
                                }
                            });
                            if resp.clicked() {
                                selected = Some(pos);
                                resp.ctx.memory_mut(|m| {
                                    if let Some(id) = m.focused() {
                                        m.surrender_focus(id);
                                    }
                                });
                            }
                            let resp = if is_long(value, rect.width()) {
                                resp.on_hover_text(preview(value))
                            } else {
                                resp
                            };
                            resp.context_menu(|ui| {
                                if ui.button("Copiar valor (Ctrl+C)").clicked() {
                                    ui.ctx().copy_text(copyable(value));
                                    ui.close_menu();
                                }
                                if ui.button("Copiar fila (TSV)").clicked() {
                                    ui.ctx().copy_text(format_row_tsv(values));
                                    ui.close_menu();
                                }
                                if ui.button("Copiar fila (JSON)").clicked() {
                                    ui.ctx().copy_text(format_row_json(&rs.columns, values));
                                    ui.close_menu();
                                }
                                if editable {
                                    ui.separator();
                                    let label = if is_deleted {
                                        "No eliminar la fila"
                                    } else {
                                        "Marcar fila para eliminar (Supr)"
                                    };
                                    if ui.button(label).clicked() {
                                        toggle_delete = Some(row_idx);
                                        ui.close_menu();
                                    }
                                }
                            });
                        }
                    });
                });
        });

    if rs.rows.is_empty() {
        egui::Frame::new()
            .inner_margin(Margin::same(12))
            .show(ui, |ui| {
                ui.label(RichText::new("La consulta no devolvió filas.").color(p.text_muted));
            });
    }
    if let Some(row) = toggle_delete {
        tab.changes.toggle_delete_row(row);
    }
    if selected != previous {
        tab.selected_cell = selected;
        if let Some(cell) = selected {
            let value = current_value(rs, tab, cell);
            tab.edit_is_null = value.is_null();
            tab.edit_buffer = editable_text(&value).unwrap_or_default();
        }
    }
}

/// Value of a cell as the user sees it: the draft if there is one, otherwise the original.
pub fn current_value(rs: &ResultSet, tab: &QueryTab, cell: CellPos) -> DbValue {
    tab.changes
        .updates
        .get(&(cell.row, cell.col))
        .or_else(|| rs.rows.get(cell.row).and_then(|r| r.get(cell.col)))
        .cloned()
        .unwrap_or(DbValue::Null)
}

enum KeyOutcome {
    None,
    Moved(CellPos),
    Closed,
}

fn handle_keys(
    ui: &egui::Ui,
    rs: &ResultSet,
    tab: &mut QueryTab,
    cell: CellPos,
    editable: bool,
) -> KeyOutcome {
    if ui.input(|i| i.events.iter().any(|e| matches!(e, Event::Copy))) {
        ui.ctx().copy_text(copyable(&current_value(rs, tab, cell)));
    }
    ui.input_mut(|i| {
        let mut pressed = |key| i.consume_key(Modifiers::NONE, key);
        if pressed(Key::Escape) {
            return KeyOutcome::Closed;
        }
        if editable && pressed(Key::Delete) {
            tab.changes.toggle_delete_row(cell.row);
            return KeyOutcome::None;
        }
        let page = 15;
        let (last_row, last_col) = (rs.rows.len() - 1, rs.columns.len() - 1);
        let mut to = cell;
        if pressed(Key::ArrowUp) {
            to.row = cell.row.saturating_sub(1);
        } else if pressed(Key::ArrowDown) {
            to.row = (cell.row + 1).min(last_row);
        } else if pressed(Key::ArrowLeft) {
            to.col = cell.col.saturating_sub(1);
        } else if pressed(Key::ArrowRight) {
            to.col = (cell.col + 1).min(last_col);
        } else if pressed(Key::PageUp) {
            to.row = cell.row.saturating_sub(page);
        } else if pressed(Key::PageDown) {
            to.row = (cell.row + page).min(last_row);
        } else if pressed(Key::Home) {
            to.col = 0;
        } else if pressed(Key::End) {
            to.col = last_col;
        }
        if to == cell {
            KeyOutcome::None
        } else {
            KeyOutcome::Moved(to)
        }
    })
}

fn render_header(header: &mut TableRow<'_, '_>, rs: &ResultSet, p: &Palette) {
    let paint_background = |ui: &egui::Ui| {
        let r = ui.max_rect();
        ui.painter().rect_filled(r, 0.0, p.bg_panel);
        ui.painter()
            .hline(r.x_range(), r.bottom(), Stroke::new(1.0_f32, p.border));
    };
    header.col(|ui| paint_background(ui));
    for col in &rs.columns {
        let (_, resp) = header.col(|ui| {
            paint_background(ui);
            ui.add_space(6.0);
            ui.add(
                egui::Label::new(
                    RichText::new(&col.name)
                        .color(p.text_primary)
                        .size(13.0)
                        .strong(),
                )
                .truncate(),
            );
            if !col.data_type.is_empty() {
                ui.add(
                    egui::Label::new(
                        RichText::new(&col.data_type)
                            .color(p.text_muted)
                            .monospace()
                            .size(11.0),
                    )
                    .truncate(),
                );
            }
        });
        let key = if col.is_primary_key {
            "\nClave primaria"
        } else {
            ""
        };
        resp.on_hover_text(format!("{}\n{}{key}", col.name, col.data_type));
    }
}

fn render_row_number(ui: &mut egui::Ui, p: &Palette, row_idx: usize, is_deleted: bool) {
    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
        ui.add_space(6.0);
        if is_deleted {
            theme::compact_tag(ui, "DEL", p.danger, p.danger_bg);
        } else {
            ui.label(
                RichText::new((row_idx + 1).to_string())
                    .color(p.text_muted)
                    .monospace()
                    .size(12.0),
            );
        }
    });
}

#[derive(Clone, Copy)]
struct CellLook {
    selected: bool,
    modified: bool,
    deleted: bool,
}

fn render_cell(ui: &mut egui::Ui, p: &Palette, value: &DbValue, look: CellLook) {
    let rect = ui.max_rect();
    if look.selected {
        ui.painter().rect_filled(rect, 0.0, p.bg_selected);
        ui.painter().rect_stroke(
            rect,
            0.0,
            Stroke::new(1.5_f32, p.accent),
            egui::StrokeKind::Inside,
        );
    } else if look.modified {
        ui.painter().rect_filled(rect, 0.0, p.warning_bg);
    }

    let is_number = matches!(
        value,
        DbValue::Int(_) | DbValue::Float(_) | DbValue::Decimal(_)
    );
    let color = if look.deleted {
        p.danger
    } else if look.selected {
        p.text_primary
    } else if look.modified {
        p.warning
    } else if value.is_null() {
        p.null_fg
    } else {
        p.text_primary
    };
    let mut text = if value.is_null() {
        RichText::new("NULL").italics().size(12.0)
    } else if is_number {
        RichText::new(value.display_compact())
            .monospace()
            .size(13.0)
    } else {
        RichText::new(preview(value).replace(['\r', '\n'], " ")).size(13.0)
    }
    .color(color);
    if look.deleted {
        text = text.strikethrough();
    }

    let layout = if is_number {
        egui::Layout::right_to_left(egui::Align::Center)
    } else {
        egui::Layout::left_to_right(egui::Align::Center)
    };
    ui.with_layout(layout, |ui| {
        ui.add_space(6.0);
        ui.add(egui::Label::new(text).truncate());
    });
}

/// Text worth laying out in a cell or a tooltip; the inspector shows the rest.
fn preview(value: &DbValue) -> String {
    const MAX_CHARS: usize = 400;
    let text = value.display_compact();
    match text.char_indices().nth(MAX_CHARS) {
        Some((end, _)) => format!("{}...", &text[..end]),
        None => text,
    }
}

/// Clipboard text: complete, unlike what fits in the cell.
pub fn copyable(value: &DbValue) -> String {
    editable_text(value).unwrap_or_else(|| value.display_compact())
}

fn is_long(value: &DbValue, cell_width: f32) -> bool {
    value.display_compact().chars().count() as f32 * 7.0 > cell_width - 12.0
}

fn initial_width(rs: &ResultSet, col: usize) -> f32 {
    let meta = &rs.columns[col];
    let header =
        meta.name.chars().count() as f32 * 7.6 + meta.data_type.chars().count() as f32 * 6.8 + 26.0;
    let longest = rs
        .rows
        .iter()
        .take(SAMPLE_ROWS)
        .filter_map(|r| r.get(col))
        .map(|v| v.display_compact().chars().take(60).count())
        .max()
        .unwrap_or(0) as f32;
    header.max(longest * 7.6 + 22.0).clamp(72.0, 320.0)
}
