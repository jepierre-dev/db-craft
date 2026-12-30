use dbcraft_core::{DbValue, ResultSet};
use egui::{FontId, Key, Margin, Modifiers, RichText, TextEdit};

use crate::state::{CellPos, QueryTab};
use crate::theme::{self, exact_text, Icon, Palette};
use crate::views::results_grid::copyable;

pub fn editor_id() -> egui::Id {
    egui::Id::unique("cell_inspector_editor")
}

/// Space to leave under the grid for the inspector.
pub fn reserved_height(visible: bool, editable: bool) -> f32 {
    match (visible, editable) {
        (false, _) => 0.0,
        (true, true) => 142.0,
        (true, false) => 122.0,
    }
}

/// Full value of the selected cell, editable when the result comes straight from a table.
pub fn render_cell_inspector(
    ui: &mut egui::Ui,
    p: &Palette,
    rs: &ResultSet,
    tab: &mut QueryTab,
    editable: bool,
) {
    let Some(cell) = tab.selected_cell else {
        return;
    };
    let Some(column) = rs.columns.get(cell.col) else {
        return;
    };
    let Some(value) = current_value(rs, tab, cell) else {
        egui::Frame::new()
            .inner_margin(Margin::symmetric(12, 8))
            .show(ui, |ui| {
                let (text, color) = if rs.rows.is_lost(cell.row) {
                    let text = "Valor no disponible: falló la lectura del archivo temporal. \
                                Vuelve a ejecutar la consulta para recuperarlo.";
                    (text, p.warning)
                } else {
                    ("Leyendo la fila...", p.text_muted)
                };
                ui.label(RichText::new(text).color(color));
            });
        return;
    };
    // The editor follows the selection, once the value is available.
    if tab.view.inspected != Some(cell) {
        tab.view.inspected = Some(cell);
        tab.edit_is_null = value.is_null();
        tab.edit_buffer = editable_text(&value).unwrap_or_default();
    }
    let has_text_form = editable_text(&value).is_some();
    let editor_id = editor_id();
    let mut save = editable
        && ui.memory(|m| m.has_focus(editor_id))
        && ui.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::Enter));

    theme::hairline(ui, p.border);
    egui::Frame::new()
        .fill(p.bg_panel)
        .inner_margin(Margin::symmetric(12, 8))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                let title = format!("Fila {} · {}", cell.row + 1, column.name);
                theme::elided_label(
                    ui,
                    &title,
                    FontId::proportional(12.0),
                    p.text_primary,
                    260.0,
                );
                if !column.data_type.is_empty() {
                    theme::compact_tag(ui, &column.data_type, p.text_secondary, p.bg_elevated);
                }
                if editable {
                    theme::checkbox(ui, p, &mut tab.edit_is_null, "NULL");
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if theme::icon_button(
                        ui,
                        p,
                        Icon::Close,
                        p.text_secondary,
                        "Cerrar (Esc)",
                        true,
                    )
                    .clicked()
                    {
                        tab.selected_cell = None;
                        tab.view.anchor = None;
                    }
                    if ui.add(theme::secondary_button(p, "Copiar")).clicked() {
                        ui.ctx().copy_text(copyable(&value));
                    }
                    if editable
                        && ui
                            .add(theme::primary_button(p, "Guardar en borrador"))
                            .on_hover_text(theme::keys(
                                ui.ctx(),
                                "Ctrl+Enter. No se escribe en la base de datos hasta que \
                                 revises y apliques los cambios.",
                            ))
                            .clicked()
                    {
                        save = true;
                    }
                });
            });
            ui.add_space(6.0);

            egui::ScrollArea::vertical()
                .id_salt(("cell_inspector_scroll", cell.row, cell.col))
                .auto_shrink([false, false])
                .max_height(68.0)
                .show(ui, |ui| {
                    let font = FontId::monospace(13.5);
                    if editable && !tab.edit_is_null && has_text_form {
                        ui.add(
                            TextEdit::multiline(&mut tab.edit_buffer)
                                .layouter(&mut exact_text::lines_in(font.clone()))
                                .id(editor_id)
                                .font(font)
                                .margin(theme::TEXT_MARGIN)
                                .desired_width(ui.available_width()),
                        );
                    } else if (editable && tab.edit_is_null) || value.is_null() {
                        let text = if editable && !value.is_null() {
                            "Se guardará como NULL"
                        } else {
                            "NULL"
                        };
                        ui.label(RichText::new(text).color(p.null_fg).italics());
                    } else {
                        let text = value.display_compact();
                        ui.add(
                            TextEdit::multiline(&mut text.as_str())
                                .layouter(&mut exact_text::lines_in(font.clone()))
                                .font(font)
                                .frame(theme::bare_text())
                                .desired_width(ui.available_width()),
                        );
                    }
                });
        });

    if save && (tab.edit_is_null || has_text_form) {
        let Some(row) = original_row(rs, tab, cell.row) else {
            return;
        };
        let original = row[cell.col].clone();
        let edited = parse_edited_value(&original, &tab.edit_buffer, tab.edit_is_null);
        if edited == original {
            tab.changes.unstage_update(cell.row, cell.col);
        } else {
            tab.changes.keep_original(cell.row, row);
            tab.changes.stage_update(cell.row, cell.col, edited);
        }
    }
}

/// Row as it was read. The draft keeps those it changes, so they can still be edited after
/// going to disk. `None` if it is not in memory: without it nothing can be changed safely.
pub fn original_row(rs: &ResultSet, tab: &QueryTab, row: usize) -> Option<Vec<DbValue>> {
    let kept = tab.changes.original(row).cloned();
    kept.or_else(|| Some(rs.rows.view(row)?.to_values()))
}

/// Value of a cell as the user sees it: the draft if there is one, otherwise the original.
/// `None` while its row comes from disk, or if it could not be read.
pub fn current_value(rs: &ResultSet, tab: &QueryTab, cell: CellPos) -> Option<DbValue> {
    if let Some(staged) = tab.changes.updates.get(&(cell.row, cell.col)) {
        return Some(staged.clone());
    }
    Some(rs.rows.view(cell.row)?.cell(cell.col).to_value())
}

/// Text the user can edit without losing data. `None` when the value only has a summary, such
/// as a large binary: saving that summary back would destroy the original.
pub fn editable_text(value: &DbValue) -> Option<String> {
    const MAX_BYTES: usize = 4096;
    match value {
        DbValue::Null => Some(String::new()),
        DbValue::Bytes(bytes) if bytes.len() <= MAX_BYTES => {
            let hex: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
            Some(format!("0x{hex}"))
        }
        DbValue::Bytes(_) | DbValue::Array(_) => None,
        other => Some(other.display_compact()),
    }
}

/// Keeps the original type when the text still fits it; otherwise the engine will decide.
fn parse_edited_value(original: &DbValue, raw: &str, is_null: bool) -> DbValue {
    if is_null {
        return DbValue::Null;
    }
    let text = || DbValue::Text(raw.to_string());
    let trimmed = raw.trim();
    match original {
        DbValue::Bool(_) => match trimmed.to_ascii_lowercase().as_str() {
            "true" | "t" | "1" => DbValue::Bool(true),
            "false" | "f" | "0" => DbValue::Bool(false),
            _ => text(),
        },
        DbValue::Int(_) => trimmed.parse().map_or_else(|_| text(), DbValue::Int),
        DbValue::Float(_) => trimmed.parse().map_or_else(|_| text(), DbValue::Float),
        DbValue::Decimal(_) => DbValue::Decimal(trimmed.to_string()),
        DbValue::Json(_) => DbValue::Json(raw.to_string()),
        DbValue::Uuid(_) => DbValue::Uuid(trimmed.to_string()),
        DbValue::DateTime(_) => DbValue::DateTime(trimmed.to_string()),
        DbValue::Bytes(_) => parse_hex(trimmed).map_or_else(text, DbValue::Bytes),
        _ => text(),
    }
}

fn parse_hex(text: &str) -> Option<Vec<u8>> {
    let digits = text.strip_prefix("0x")?;
    if digits.len() % 2 != 0 || !digits.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    (0..digits.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&digits[i..i + 2], 16).ok())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn edited_values_keep_their_type_when_possible() {
        let parse = |original: DbValue, raw| parse_edited_value(&original, raw, false);
        assert_eq!(parse(DbValue::Int(1), " 42 "), DbValue::Int(42));
        assert_eq!(parse(DbValue::Int(1), "x"), DbValue::Text("x".into()));
        assert_eq!(parse(DbValue::Bool(true), "f"), DbValue::Bool(false));
        assert_eq!(
            parse_edited_value(&DbValue::Int(1), "42", true),
            DbValue::Null
        );
    }

    #[test]
    fn binary_values_survive_an_edit() {
        let long = DbValue::Bytes((0..40).collect());
        let shown = editable_text(&long).unwrap();
        assert_eq!(parse_edited_value(&long, &shown, false), long);
        assert_eq!(editable_text(&DbValue::Bytes(vec![0; 5000])), None);
    }
}
