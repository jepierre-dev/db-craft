use dbcraft_core::ExecutionOutcome;
use egui::{CornerRadius, FontId, Margin, RichText, Stroke, TextEdit};

use crate::app::DbCraftApp;
use crate::runtime::UiCommand;
use crate::state::{BottomTab, QueryTab};
use crate::theme::{self, sql_highlight};
use crate::views::{history, messages, results_grid, structure};

pub fn render_workspace_panel(app: &mut DbCraftApp, ctx: &egui::Context) {
    let p = app.palette();
    let panel_frame = egui::Frame::new()
        .fill(p.bg_canvas)
        .inner_margin(Margin::symmetric(12, 10));

    egui::CentralPanel::default()
        .frame(panel_frame)
        .show(ctx, |ui| {
            // 1. SQL Console Tabs bar
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                let mut close_idx: Option<usize> = None;

                for (idx, tab) in app.tabs.iter().enumerate() {
                    let selected = idx == app.active_tab_idx;
                    let bg = if selected {
                        p.bg_elevated
                    } else {
                        egui::Color32::TRANSPARENT
                    };
                    let stroke = if selected {
                        Stroke::new(1.0_f32, p.accent)
                    } else {
                        Stroke::new(1.0_f32, p.border_subtle)
                    };

                    egui::Frame::new()
                        .fill(bg)
                        .stroke(stroke)
                        .corner_radius(CornerRadius::same(6))
                        .inner_margin(Margin::symmetric(8, 4))
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 6.0;
                                if tab.is_running {
                                    ui.label(RichText::new("●").color(p.accent).size(9.0));
                                }
                                let title_color = if selected {
                                    p.text_primary
                                } else {
                                    p.text_secondary
                                };
                                let title = if selected {
                                    RichText::new(&tab.title).color(title_color).strong()
                                } else {
                                    RichText::new(&tab.title).color(title_color)
                                };
                                if ui.add(egui::Button::new(title).frame(false)).clicked() {
                                    app.active_tab_idx = idx;
                                }
                                if app.tabs.len() > 1
                                    && ui
                                        .add(
                                            egui::Button::new(
                                                RichText::new("×").color(p.text_muted).size(12.5),
                                            )
                                            .frame(false),
                                        )
                                        .on_hover_text("Cerrar pestaña")
                                        .clicked()
                                {
                                    close_idx = Some(idx);
                                }
                            });
                        });
                }

                let new_tab_btn = egui::Button::new(RichText::new("+").color(p.text_secondary))
                    .fill(p.bg_elevated)
                    .stroke(Stroke::new(1.0_f32, p.border))
                    .corner_radius(CornerRadius::same(6));
                if ui
                    .add(new_tab_btn)
                    .on_hover_text("Nueva consola SQL")
                    .clicked()
                {
                    let num = app.next_tab_number;
                    app.next_tab_number += 1;
                    app.tabs.push(QueryTab::new(num, ""));
                    app.active_tab_idx = app.tabs.len() - 1;
                }

                if let Some(idx) = close_idx {
                    let removed = app.tabs.remove(idx);
                    app.worker.send(UiCommand::CloseTab { tab_id: removed.id });
                    if app.active_tab_idx >= app.tabs.len() {
                        app.active_tab_idx = app.tabs.len().saturating_sub(1);
                    }
                }
            });

            ui.add_space(8.0);

            // 2. Syntax-highlighted SQL Editor with Line Number Gutter
            let available_height = ui.available_height();
            let editor_height = (available_height * 0.36).clamp(130.0, 360.0);

            let mut trigger_run = false;
            if let Some(tab) = app.tabs.get_mut(app.active_tab_idx) {
                egui::Frame::new()
                    .fill(p.bg_input)
                    .stroke(Stroke::new(1.0_f32, p.border))
                    .corner_radius(CornerRadius::same(6))
                    .inner_margin(Margin::symmetric(8, 8))
                    .show(ui, |ui| {
                        egui::ScrollArea::vertical()
                            .id_salt("sql_editor_scroll")
                            .max_height(editor_height)
                            .show(ui, |ui| {
                                ui.horizontal_top(|ui| {
                                    let line_count = tab.sql.lines().count().max(1)
                                        + usize::from(tab.sql.ends_with('\n'));
                                    let digits = line_count.to_string().len().max(2);
                                    let mut gutter_text = String::with_capacity(line_count * 4);
                                    for line_no in 1..=line_count {
                                        if line_no > 1 {
                                            gutter_text.push('\n');
                                        }
                                        gutter_text.push_str(&format!(
                                            "{line_no:>width$}",
                                            width = digits
                                        ));
                                    }

                                    let font_id = FontId::monospace(13.0);

                                    // Line numbers gutter
                                    ui.add(
                                        egui::Label::new(
                                            RichText::new(gutter_text)
                                                .font(font_id.clone())
                                                .color(p.text_muted),
                                        )
                                        .selectable(false),
                                    );

                                    ui.separator();

                                    // Syntax-highlighted SQL TextEdit
                                    let mut layouter =
                                        |ui: &egui::Ui, string: &str, wrap_width: f32| {
                                            let job = sql_highlight::highlight_sql(
                                                string,
                                                font_id.clone(),
                                                &p,
                                                wrap_width,
                                            );
                                            ui.fonts(|f| f.layout_job(job))
                                        };

                                    let output = TextEdit::multiline(&mut tab.sql)
                                        .frame(false)
                                        .font(font_id.clone())
                                        .lock_focus(true)
                                        .desired_width(ui.available_width())
                                        .min_size(egui::vec2(
                                            ui.available_width(),
                                            editor_height - 16.0,
                                        ))
                                        .hint_text("SELECT * FROM ...")
                                        .layouter(&mut layouter)
                                        .show(ui);

                                    if let Some(range) = output.cursor_range {
                                        let char_idx = range.primary.ccursor.index;
                                        let (ln, col) = compute_line_col(&tab.sql, char_idx);
                                        tab.cursor_line = ln;
                                        tab.cursor_col = col;
                                    }

                                    if output.response.has_focus()
                                        && ui.input(|i| {
                                            i.modifiers.command && i.key_pressed(egui::Key::Enter)
                                        })
                                    {
                                        trigger_run = true;
                                    }
                                });
                            });
                    });
            }

            if trigger_run {
                app.execute_active_tab(None);
            }

            ui.add_space(10.0);

            // 3. Bottom Panel Tabs: Results / Structure / History / Messages
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;

                bottom_tab_button(ui, &mut app.bottom_tab, BottomTab::Results, "Resultados", &p);
                bottom_tab_button(
                    ui,
                    &mut app.bottom_tab,
                    BottomTab::Structure,
                    "Estructura / DDL",
                    &p,
                );
                bottom_tab_button(
                    ui,
                    &mut app.bottom_tab,
                    BottomTab::History,
                    &format!("Historial ({})", app.history.len()),
                    &p,
                );
                bottom_tab_button(
                    ui,
                    &mut app.bottom_tab,
                    BottomTab::Messages,
                    &format!("Mensajes ({})", app.messages.len()),
                    &p,
                );

                if let Some(tab) = app.tabs.get(app.active_tab_idx) {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if tab.is_running {
                            ui.label(RichText::new("Ejecutando...").color(p.accent).small());
                            ui.spinner();
                        } else if let Some(outcome) = &tab.last_result {
                            match outcome {
                                ExecutionOutcome::Rows(rs) => {
                                    let trunc = if rs.truncated {
                                        " · truncado"
                                    } else {
                                        ""
                                    };
                                    ui.label(
                                        RichText::new(format!(
                                            "{} filas · {} cols · {} ms{trunc}",
                                            rs.rows.len(),
                                            rs.columns.len(),
                                            rs.elapsed_ms
                                        ))
                                        .color(p.text_secondary)
                                        .small(),
                                    );
                                }
                                ExecutionOutcome::Affected {
                                    rows_affected,
                                    elapsed_ms,
                                } => {
                                    ui.label(
                                        RichText::new(format!(
                                            "{rows_affected} filas afectadas · {elapsed_ms} ms"
                                        ))
                                        .color(p.text_secondary)
                                        .small(),
                                    );
                                }
                            }
                        }
                    });
                }
            });

            ui.add_space(4.0);
            ui.separator();
            ui.add_space(6.0);

            // 4. Active Bottom Tab Content
            let quote = app.active_identifier_quote();
            match app.bottom_tab {
                BottomTab::Results => {
                    if let Some(tab) = app.tabs.get_mut(app.active_tab_idx) {
                        if let Some(err) = &tab.last_error {
                            theme::status_banner(ui, err, p.danger, p.danger_bg, p.danger_border);
                        } else if let Some(outcome) = &tab.last_result {
                            match outcome {
                                ExecutionOutcome::Rows(rs) => results_grid::render_result_grid(
                                    ui,
                                    rs,
                                    results_grid::GridEditState {
                                        selected_cell: &mut tab.selected_cell,
                                        source_table: tab.source_table.as_ref(),
                                        changes: &mut tab.changes,
                                        edit_buffer: &mut tab.edit_buffer,
                                        edit_is_null: &mut tab.edit_is_null,
                                        show_diff_modal: &mut tab.show_diff_modal,
                                    },
                                    quote,
                                    &app.worker,
                                    &p,
                                ),
                                ExecutionOutcome::Affected {
                                    rows_affected,
                                    elapsed_ms,
                                } => {
                                    let msg = format!(
                                        "Sentencia ejecutada correctamente. Filas afectadas: {rows_affected} ({elapsed_ms} ms)."
                                    );
                                    theme::status_banner(
                                        ui,
                                        &msg,
                                        p.success,
                                        p.success_bg,
                                        p.success,
                                    );
                                }
                            }
                        } else {
                            ui.add_space(12.0);
                            ui.label(
                                RichText::new(
                                    "Ejecuta una consulta con Ctrl+Enter o '▶ Ejecutar' para ver los resultados aquí.",
                                )
                                .color(p.text_muted),
                            );
                        }
                    }
                }
                BottomTab::Structure => structure::render_structure_panel(app, ui),
                BottomTab::History => history::render_history_panel(app, ui),
                BottomTab::Messages => messages::render_messages_panel(&app.messages, ui, &p),
            }
        });
}

fn bottom_tab_button(
    ui: &mut egui::Ui,
    current: &mut BottomTab,
    target: BottomTab,
    label: &str,
    p: &theme::Palette,
) {
    let active = *current == target;
    let text = if active {
        RichText::new(label).color(p.text_primary).strong()
    } else {
        RichText::new(label).color(p.text_secondary)
    };
    let fill = if active {
        p.bg_elevated
    } else {
        egui::Color32::TRANSPARENT
    };
    let stroke = if active {
        Stroke::new(1.0_f32, p.border)
    } else {
        Stroke::NONE
    };
    if ui
        .add(
            egui::Button::new(text)
                .fill(fill)
                .stroke(stroke)
                .corner_radius(CornerRadius::same(6)),
        )
        .clicked()
    {
        *current = target;
    }
}

fn compute_line_col(text: &str, char_idx: usize) -> (usize, usize) {
    let mut line = 1usize;
    let mut col = 1usize;
    for (i, ch) in text.chars().enumerate() {
        if i >= char_idx {
            break;
        }
        if ch == '\n' {
            line += 1;
            col = 1;
        } else {
            col += 1;
        }
    }
    (line, col)
}
