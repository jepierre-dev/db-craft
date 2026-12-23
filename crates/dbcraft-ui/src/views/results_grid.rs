use dbcraft_core::{
    export_csv, export_json, export_sql_inserts, format_row_json, format_row_tsv, DbValue,
    ExportFormat, GridChangeSet, ObjectPath, ResultSet,
};
use egui::{CornerRadius, FontId, Margin, RichText, Sense, Stroke, TextEdit};
use egui_extras::{Column, TableBuilder};

use crate::runtime::{BackendWorker, UiCommand};
use crate::state::SelectedCell;
use crate::theme::{self, Palette};

pub struct GridEditState<'a> {
    pub selected_cell: &'a mut Option<SelectedCell>,
    pub source_table: Option<&'a ObjectPath>,
    pub changes: &'a mut GridChangeSet,
    pub edit_buffer: &'a mut String,
    pub edit_is_null: &'a mut bool,
    pub show_diff_modal: &'a mut bool,
}

/// Renders a virtualized table using `egui_extras::TableBuilder::rows()` along with
/// export/clipboard actions, inline cell editing + row delete staging, and a bottom cell inspector.
pub fn render_result_grid(
    ui: &mut egui::Ui,
    rs: &ResultSet,
    edit: GridEditState<'_>,
    quote: char,
    worker: &BackendWorker,
    p: &Palette,
) {
    if rs.columns.is_empty() {
        ui.label(RichText::new("Sin columnas devueltas.").color(p.text_muted));
        return;
    }

    let editable = edit.source_table.is_some();
    let pending_count = edit.changes.updates.len()
        + edit.changes.deleted_rows.len()
        + edit.changes.inserted_rows.len();

    // Export, Clipboard & Inline Edit action bar
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        if ui.add(theme::secondary_button(p, "Exportar CSV")).clicked() {
            trigger_file_export(rs, ExportFormat::Csv, quote, worker);
        }
        if ui
            .add(theme::secondary_button(p, "Exportar JSON"))
            .clicked()
        {
            trigger_file_export(rs, ExportFormat::Json, quote, worker);
        }
        if ui
            .add(theme::secondary_button(p, "Exportar SQL"))
            .on_hover_text("Exportar como sentencias SQL INSERT")
            .clicked()
        {
            trigger_file_export(rs, ExportFormat::SqlInsert, quote, worker);
        }
        ui.separator();
        if ui.add(theme::secondary_button(p, "Copiar CSV")).clicked() {
            ui.ctx().copy_text(export_csv(rs));
        }
        if ui.add(theme::secondary_button(p, "Copiar JSON")).clicked() {
            ui.ctx().copy_text(export_json(rs));
        }

        if editable {
            ui.separator();
            if pending_count > 0 {
                if ui
                    .add(theme::primary_button(
                        p,
                        &format!("Ver diff SQL ({pending_count})"),
                    ))
                    .clicked()
                {
                    *edit.show_diff_modal = true;
                }
                if ui
                    .add(theme::danger_button(p, "Descartar", true))
                    .on_hover_text("Descartar cambios en borrador")
                    .clicked()
                {
                    edit.changes.clear();
                }
            } else {
                theme::compact_tag(ui, "Edición activa", p.text_secondary, p.bg_elevated);
            }
        }
    });
    ui.add_space(6.0);

    // Reserve space for the cell inspector/editor if a cell is currently selected
    let inspector_reserve = if edit.selected_cell.is_some() {
        if editable {
            156.0
        } else {
            132.0
        }
    } else {
        0.0
    };
    let grid_height = (ui.available_height() - inspector_reserve).max(110.0);

    let mut newly_selected: Option<(SelectedCell, String, bool)> = None;
    let mut toggle_delete_row: Option<usize> = None;

    egui::Frame::new()
        .fill(p.bg_panel)
        .stroke(Stroke::new(1.0_f32, p.border))
        .corner_radius(CornerRadius::same(6))
        .inner_margin(Margin::same(2))
        .show(ui, |ui| {
            ui.set_max_height(grid_height);
            egui::ScrollArea::horizontal()
                .id_salt("result_grid_hscroll")
                .show(ui, |ui| {
                    let mut builder = TableBuilder::new(ui)
                        .striped(true)
                        .resizable(true)
                        .max_scroll_height(grid_height - 4.0)
                        .cell_layout(egui::Layout::left_to_right(egui::Align::Center))
                        .column(Column::initial(54.0).at_least(40.0));

                    for _ in &rs.columns {
                        builder = builder.column(Column::initial(160.0).at_least(80.0));
                    }

                    builder
                        .header(36.0, |mut header| {
                            header.col(|ui| {
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        ui.label(
                                            RichText::new("#")
                                                .color(p.text_muted)
                                                .monospace()
                                                .small()
                                                .strong(),
                                        );
                                    },
                                );
                            });
                            for col in &rs.columns {
                                header.col(|ui| {
                                    ui.vertical(|ui| {
                                        ui.spacing_mut().item_spacing.y = 1.0;
                                        ui.label(
                                            RichText::new(&col.name).color(p.text_primary).strong(),
                                        );
                                        if !col.data_type.is_empty() {
                                            ui.label(
                                                RichText::new(&col.data_type)
                                                    .color(p.text_muted)
                                                    .monospace()
                                                    .size(10.0),
                                            );
                                        }
                                    })
                                    .response
                                    .on_hover_text(format!("{} ({})", col.name, col.data_type));
                                });
                            }
                        })
                        .body(|body| {
                            body.rows(24.0, rs.rows.len(), |mut row| {
                                let row_idx = row.index();
                                let values = &rs.rows[row_idx];
                                let is_deleted = edit.changes.deleted_rows.contains(&row_idx);

                                row.col(|ui| {
                                    ui.with_layout(
                                        egui::Layout::right_to_left(egui::Align::Center),
                                        |ui| {
                                            if is_deleted {
                                                theme::compact_tag(
                                                    ui,
                                                    "DEL",
                                                    p.danger,
                                                    p.danger_bg,
                                                );
                                            } else {
                                                ui.label(
                                                    RichText::new((row_idx + 1).to_string())
                                                        .color(p.text_muted)
                                                        .monospace()
                                                        .small(),
                                                );
                                            }
                                        },
                                    );
                                });

                                for (col_idx, orig_val) in values.iter().enumerate() {
                                    let staged = edit.changes.updates.get(&(row_idx, col_idx));
                                    let val = staged.unwrap_or(orig_val);
                                    let is_modified = staged.is_some();

                                    let is_selected = edit
                                        .selected_cell
                                        .as_ref()
                                        .map(|s| s.row_idx == row_idx && s.col_idx == col_idx)
                                        .unwrap_or(false);
                                    let col_meta = rs.columns.get(col_idx);

                                    row.col(|ui| {
                                        let full_text = val.display_compact();
                                        let is_numeric = matches!(
                                            val,
                                            DbValue::Int(_)
                                                | DbValue::Float(_)
                                                | DbValue::Decimal(_)
                                        );

                                        let text_color = if is_deleted {
                                            p.danger
                                        } else if is_modified {
                                            p.warning
                                        } else if is_selected {
                                            p.accent
                                        } else {
                                            p.text_primary
                                        };

                                        let resp = if val.is_null() {
                                            let inner = egui::Frame::new()
                                                .fill(if is_modified {
                                                    p.warning_bg
                                                } else if is_selected {
                                                    p.bg_selected
                                                } else {
                                                    p.null_bg
                                                })
                                                .corner_radius(CornerRadius::same(4))
                                                .inner_margin(Margin::symmetric(5, 1))
                                                .show(ui, |ui| {
                                                    let mut rt = RichText::new("NULL")
                                                        .color(if is_modified {
                                                            p.warning
                                                        } else {
                                                            p.null_fg
                                                        })
                                                        .monospace()
                                                        .size(10.5)
                                                        .strong();
                                                    if is_deleted {
                                                        rt = rt.strikethrough();
                                                    }
                                                    ui.add(
                                                        egui::Label::new(rt).sense(Sense::click()),
                                                    )
                                                });
                                            inner.inner
                                        } else if is_numeric {
                                            ui.with_layout(
                                                egui::Layout::right_to_left(egui::Align::Center),
                                                |ui| {
                                                    let mut rt = RichText::new(&full_text)
                                                        .monospace()
                                                        .color(text_color);
                                                    if is_deleted {
                                                        rt = rt.strikethrough();
                                                    }
                                                    ui.add(
                                                        egui::Label::new(rt)
                                                            .truncate()
                                                            .sense(Sense::click()),
                                                    )
                                                },
                                            )
                                            .inner
                                        } else {
                                            let single_line = full_text.replace(['\r', '\n'], " ");
                                            let mut rt =
                                                RichText::new(single_line).color(text_color);
                                            if is_deleted {
                                                rt = rt.strikethrough();
                                            }
                                            ui.add(
                                                egui::Label::new(rt)
                                                    .truncate()
                                                    .sense(Sense::click()),
                                            )
                                        };

                                        if resp.clicked() {
                                            let buf = if val.is_null() {
                                                String::new()
                                            } else {
                                                full_text.clone()
                                            };
                                            newly_selected = Some((
                                                SelectedCell {
                                                    row_idx,
                                                    col_idx,
                                                    col_name: col_meta
                                                        .map(|c| c.name.clone())
                                                        .unwrap_or_default(),
                                                    col_type: col_meta
                                                        .map(|c| c.data_type.clone())
                                                        .unwrap_or_default(),
                                                    value: full_text.clone(),
                                                    is_null: val.is_null(),
                                                },
                                                buf,
                                                val.is_null(),
                                            ));
                                        }

                                        if full_text.len() > 36 {
                                            resp.clone().on_hover_text(&full_text);
                                        }

                                        resp.context_menu(|ui| {
                                            if ui.button("Copiar valor").clicked() {
                                                ui.ctx().copy_text(full_text.clone());
                                                ui.close_menu();
                                            }
                                            if ui.button("Copiar fila (TSV)").clicked() {
                                                ui.ctx().copy_text(format_row_tsv(values));
                                                ui.close_menu();
                                            }
                                            if ui.button("Copiar fila (JSON)").clicked() {
                                                ui.ctx().copy_text(format_row_json(
                                                    &rs.columns,
                                                    values,
                                                ));
                                                ui.close_menu();
                                            }
                                            if editable {
                                                ui.separator();
                                                let del_label = if is_deleted {
                                                    "Desmarcar eliminación de fila"
                                                } else {
                                                    "Marcar fila para eliminar"
                                                };
                                                if ui.button(del_label).clicked() {
                                                    toggle_delete_row = Some(row_idx);
                                                    ui.close_menu();
                                                }
                                            }
                                        });
                                    });
                                }
                            });
                        });
                });
        });

    if let Some((cell, buf, is_null)) = newly_selected {
        *edit.selected_cell = Some(cell);
        *edit.edit_buffer = buf;
        *edit.edit_is_null = is_null;
    }

    if let Some(row_idx) = toggle_delete_row {
        edit.changes.toggle_delete_row(row_idx);
    }

    // Bottom Cell Inspector / Inline Editor Panel
    let mut close_inspector = false;
    let mut stage_edit_payload: Option<(usize, usize, DbValue, String, bool)> = None;

    if let Some(cell) = edit.selected_cell.as_ref() {
        ui.add_space(6.0);
        egui::Frame::new()
            .fill(p.bg_elevated)
            .stroke(Stroke::new(1.0_f32, p.border))
            .corner_radius(CornerRadius::same(6))
            .inner_margin(Margin::symmetric(10, 8))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(format!("Fila #{} · {}", cell.row_idx + 1, cell.col_name))
                            .color(p.text_primary)
                            .small()
                            .strong(),
                    );
                    if !cell.col_type.is_empty() {
                        theme::compact_tag(ui, &cell.col_type, p.text_secondary, p.bg_panel);
                    }
                    if editable {
                        ui.checkbox(edit.edit_is_null, "NULL");
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui
                            .add(
                                egui::Button::new(
                                    RichText::new("×").color(p.text_muted).size(13.0),
                                )
                                .frame(false),
                            )
                            .on_hover_text("Cerrar inspector")
                            .clicked()
                        {
                            close_inspector = true;
                        }
                        if ui.add(theme::secondary_button(p, "Copiar")).clicked() {
                            ui.ctx().copy_text(cell.value.clone());
                        }
                        if editable
                            && ui
                                .add(theme::primary_button(p, "Guardar en borrador"))
                                .clicked()
                        {
                            let orig = rs
                                .rows
                                .get(cell.row_idx)
                                .and_then(|r| r.get(cell.col_idx))
                                .unwrap_or(&DbValue::Null);
                            let parsed =
                                parse_edited_value(orig, edit.edit_buffer, *edit.edit_is_null);
                            let display = parsed.display_compact();
                            let is_null = parsed.is_null();
                            stage_edit_payload =
                                Some((cell.row_idx, cell.col_idx, parsed, display, is_null));
                        }
                    });
                });

                ui.add_space(4.0);

                egui::ScrollArea::vertical()
                    .id_salt("cell_inspector_scroll")
                    .max_height(78.0)
                    .show(ui, |ui| {
                        if editable {
                            if *edit.edit_is_null {
                                theme::compact_tag(
                                    ui,
                                    "NULL (se guardará como NULL)",
                                    p.warning,
                                    p.warning_bg,
                                );
                            } else {
                                ui.add(
                                    TextEdit::multiline(edit.edit_buffer)
                                        .font(FontId::monospace(12.0))
                                        .frame(true)
                                        .desired_width(ui.available_width()),
                                );
                            }
                        } else if cell.is_null {
                            theme::compact_tag(ui, "NULL", p.null_fg, p.null_bg);
                        } else {
                            let mut preview = cell.value.as_str();
                            ui.add(
                                TextEdit::multiline(&mut preview)
                                    .font(FontId::monospace(12.0))
                                    .frame(false)
                                    .desired_width(ui.available_width()),
                            );
                        }
                    });
            });
    }

    if let Some((row_idx, col_idx, new_val, display, is_null)) = stage_edit_payload {
        edit.changes.stage_update(row_idx, col_idx, new_val);
        if let Some(cell) = edit.selected_cell.as_mut() {
            cell.value = display;
            cell.is_null = is_null;
        }
    }

    if close_inspector {
        *edit.selected_cell = None;
    }
}

fn parse_edited_value(original: &DbValue, raw: &str, is_null: bool) -> DbValue {
    if is_null {
        return DbValue::Null;
    }
    match original {
        DbValue::Bool(_) => match raw.trim().to_ascii_lowercase().as_str() {
            "true" | "t" | "1" => DbValue::Bool(true),
            "false" | "f" | "0" => DbValue::Bool(false),
            _ => DbValue::Text(raw.to_string()),
        },
        DbValue::Int(_) => raw
            .trim()
            .parse::<i64>()
            .map(DbValue::Int)
            .unwrap_or_else(|_| DbValue::Text(raw.to_string())),
        DbValue::Float(_) => raw
            .trim()
            .parse::<f64>()
            .map(DbValue::Float)
            .unwrap_or_else(|_| DbValue::Text(raw.to_string())),
        DbValue::Decimal(_) => DbValue::Decimal(raw.trim().to_string()),
        DbValue::Json(_) => DbValue::Json(raw.to_string()),
        DbValue::Uuid(_) => DbValue::Uuid(raw.trim().to_string()),
        DbValue::DateTime(_) => DbValue::DateTime(raw.trim().to_string()),
        _ => DbValue::Text(raw.to_string()),
    }
}

fn trigger_file_export(rs: &ResultSet, format: ExportFormat, quote: char, worker: &BackendWorker) {
    let ext = format.extension();
    let default_name = format!("dbcraft_export.{ext}");
    let Some(path) = rfd::FileDialog::new()
        .set_file_name(&default_name)
        .add_filter(ext.to_uppercase(), &[ext])
        .save_file()
    else {
        return;
    };

    let content = match format {
        ExportFormat::Csv => export_csv(rs),
        ExportFormat::Json => export_json(rs),
        ExportFormat::SqlInsert => export_sql_inserts(rs, "exported_table", quote),
    };

    worker.send(UiCommand::SaveTextFile { path, content });
}
