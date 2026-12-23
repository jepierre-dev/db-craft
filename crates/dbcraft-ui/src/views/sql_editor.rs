use std::ops::Range;

use egui::text::CCursor;
use egui::{FontId, Galley, Key, Margin, Modifiers, Pos2, Rect, Sense, Stroke, TextEdit, Vec2};

use crate::app::DbCraftApp;
use crate::state::RunScope;
use crate::theme::{self, sql_highlight, Palette};

enum Action {
    Run(RunScope),
    Explain,
}

/// SQL editor with line numbers and a mark over the statement `Ctrl+Enter` would run.
pub fn render_sql_editor(app: &mut DbCraftApp, ui: &mut egui::Ui, p: &Palette, height: f32) {
    let can_run =
        app.active_connection.is_some() && app.active_tab().is_some_and(|t| !t.is_running());
    let mut action = None;
    let focus_editor = std::mem::take(&mut app.focus_editor);

    let Some(tab) = app.tabs.get_mut(app.active_tab_idx) else {
        return;
    };
    let editor_id = egui::Id::new(("sql_editor", tab.id));

    // Taken before the editor sees them, or Enter would also type a new line.
    if ui.memory(|m| m.has_focus(editor_id)) {
        ui.input_mut(|i| {
            if i.consume_key(Modifiers::COMMAND | Modifiers::SHIFT, Key::Enter) {
                action = Some(Action::Run(RunScope::All));
            } else if i.consume_key(Modifiers::COMMAND, Key::Enter) {
                action = Some(Action::Run(RunScope::Current));
            }
        });
    }

    egui::Frame::new()
        .fill(p.bg_canvas)
        .inner_margin(Margin::symmetric(10, 8))
        .show(ui, |ui| {
            let inner_height = (height - 16.0).max(80.0);
            egui::ScrollArea::vertical()
                .id_salt(("sql_editor_scroll", tab.id))
                .auto_shrink([false, false])
                .max_height(inner_height)
                .show(ui, |ui| {
                    ui.horizontal_top(|ui| {
                        let font_id = FontId::monospace(14.0);
                        let lines = tab.sql.split('\n').count();
                        let digits = lines.to_string().len().max(2) as f32;
                        let gutter_size = Vec2::new(digits * 8.6 + 16.0, inner_height - 4.0);
                        let (gutter, _) = ui.allocate_exact_size(gutter_size, Sense::hover());

                        let mut layouter = |ui: &egui::Ui, text: &str, wrap_width: f32| {
                            let job =
                                sql_highlight::highlight_sql(text, font_id.clone(), p, wrap_width);
                            ui.fonts(|f| f.layout_job(job))
                        };
                        let width = ui.available_width();
                        let output = TextEdit::multiline(&mut tab.sql)
                            .id(editor_id)
                            .frame(false)
                            .font(font_id.clone())
                            .lock_focus(true)
                            .desired_width(width)
                            .min_size(Vec2::new(width, inner_height - 4.0))
                            .hint_text(theme::placeholder("SELECT * FROM ...", p))
                            .layouter(&mut layouter)
                            .show(ui);

                        if focus_editor {
                            output.response.request_focus();
                        }
                        if let Some(range) = output.cursor_range {
                            let [from, to] = range.sorted_cursors();
                            tab.selection = byte_offset(&tab.sql, from.ccursor.index)
                                ..byte_offset(&tab.sql, to.ccursor.index);
                            tab.cursor = byte_offset(&tab.sql, range.primary.ccursor.index);
                        }
                        (tab.cursor_line, tab.cursor_col) = line_and_column(&tab.sql, tab.cursor);

                        paint_gutter(
                            ui,
                            p,
                            gutter,
                            &output.galley,
                            output.galley_pos,
                            tab.cursor_line,
                            tab.current_statement()
                                .filter(|r| r.len() < tab.sql.trim().len())
                                .map(|r| char_range(&tab.sql, r)),
                        );

                        output.response.context_menu(|ui| {
                            ui.add_enabled_ui(can_run, |ui| {
                                if ui.button("Ejecutar sentencia (Ctrl+Enter)").clicked() {
                                    action = Some(Action::Run(RunScope::Current));
                                    ui.close_menu();
                                }
                                if ui.button("Ejecutar todo (Ctrl+Shift+Enter)").clicked() {
                                    action = Some(Action::Run(RunScope::All));
                                    ui.close_menu();
                                }
                                if ui.button("Ver plan (EXPLAIN)").clicked() {
                                    action = Some(Action::Explain);
                                    ui.close_menu();
                                }
                            });
                            ui.separator();
                            if ui.button("Copiar todo el SQL").clicked() {
                                ui.ctx().copy_text(tab.sql.clone());
                                ui.close_menu();
                            }
                        });
                    });
                });
        });

    match action {
        Some(Action::Run(scope)) => app.run_active_tab(scope),
        Some(Action::Explain) => app.explain_active_tab(),
        None => {}
    }
}

/// Numbers follow the laid out rows, so they stay aligned when a long line wraps.
fn paint_gutter(
    ui: &egui::Ui,
    p: &Palette,
    gutter: Rect,
    galley: &Galley,
    galley_pos: Pos2,
    cursor_line: usize,
    statement: Option<Range<usize>>,
) {
    let painter = ui.painter();
    let right = gutter.right() - 10.0;
    let mut line = 1;
    let mut starts_line = true;
    for row in &galley.rows {
        if starts_line {
            let color = if line == cursor_line {
                p.text_primary
            } else {
                p.text_muted
            };
            painter.text(
                Pos2::new(right, galley_pos.y + row.rect.top()),
                egui::Align2::RIGHT_TOP,
                line.to_string(),
                FontId::monospace(14.0),
                color,
            );
            line += 1;
        }
        starts_line = row.ends_with_newline;
    }

    let x = gutter.right() - 3.0;
    let y_range = match statement {
        Some(range) => {
            let first = galley.pos_from_ccursor(CCursor::new(range.start));
            let last = galley.pos_from_ccursor(CCursor::new(range.end));
            Some((first.top(), last.bottom()))
        }
        None => None,
    };
    painter.vline(
        x,
        gutter.top()..=gutter.bottom().max(galley_pos.y + galley.rect.bottom()),
        Stroke::new(1.0_f32, p.border),
    );
    if let Some((top, bottom)) = y_range {
        painter.vline(
            x,
            (galley_pos.y + top)..=(galley_pos.y + bottom),
            Stroke::new(3.0_f32, p.accent),
        );
    }
}

fn byte_offset(text: &str, char_idx: usize) -> usize {
    text.char_indices()
        .nth(char_idx)
        .map_or(text.len(), |(byte, _)| byte)
}

fn char_range(text: &str, bytes: Range<usize>) -> Range<usize> {
    let chars_until = |end: usize| text[..end].chars().count();
    chars_until(bytes.start)..chars_until(bytes.end)
}

/// 1-based line and column of a byte offset.
fn line_and_column(text: &str, offset: usize) -> (usize, usize) {
    let before = text.get(..offset).unwrap_or(text);
    let line_start = before.rfind('\n').map_or(0, |i| i + 1);
    (
        before.matches('\n').count() + 1,
        before[line_start..].chars().count() + 1,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn positions_count_characters_not_bytes() {
        let sql = "SELECT 'ñ';\nSELECT 2";
        assert_eq!(byte_offset(sql, 9), 10);
        assert_eq!(line_and_column(sql, 10), (1, 10));
        assert_eq!(line_and_column(sql, sql.len()), (2, 9));
        assert_eq!(char_range(sql, 13..21), 12..20);
    }
}
