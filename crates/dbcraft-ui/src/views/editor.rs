use dbcraft_core::{EngineKind, ExecutionOutcome, TxState};
use egui::{
    Color32, CornerRadius, CursorIcon, FontId, Margin, Pos2, Rect, RichText, Sense, Stroke,
    TextEdit, Vec2,
};

use crate::app::DbCraftApp;
use crate::runtime::UiCommand;
use crate::state::BottomTab;
use crate::theme::{self, icons, sql_highlight, Icon, Palette};
use crate::views::{history, messages, results_grid, structure};

enum WelcomeAction {
    NewPostgres,
    NewSqlite,
    ConnectDemo,
}

pub fn render_workspace_panel(app: &mut DbCraftApp, ctx: &egui::Context) {
    let p = app.palette();
    let env_color = app.active_env_color();
    let panel_frame = egui::Frame::new()
        .fill(p.bg_canvas)
        .inner_margin(Margin::same(0));

    let mut welcome_action: Option<WelcomeAction> = None;

    egui::CentralPanel::default()
        .frame(panel_frame)
        .show(ctx, |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;

            // 1. Flat JetBrains Underline SQL Console Tabs Strip (bg_panel)
            egui::Frame::new()
                .fill(p.bg_panel)
                .inner_margin(Margin::symmetric(8, 0))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 2.0;
                        let mut close_idx: Option<usize> = None;
                        let closable = app.tabs.len() > 1;

                        for (idx, tab) in app.tabs.iter().enumerate() {
                            let selected = idx == app.active_tab_idx;
                            let start_x = ui.cursor().left();
                            let (clicked, closed) = theme::underline_tab(
                                ui,
                                &tab.title,
                                selected,
                                tab.is_running,
                                closable,
                                &p,
                            );
                            // Paint 2px environment color bar along top of active console tab
                            if selected {
                                if let Some(ec) = env_color {
                                    let end_x = ui.cursor().left();
                                    let top_y = ui.max_rect().top() + 1.0;
                                    ui.painter().line_segment(
                                        [Pos2::new(start_x + 4.0, top_y), Pos2::new(end_x - 6.0, top_y)],
                                        Stroke::new(2.0_f32, ec),
                                    );
                                }
                            }
                            if clicked {
                                app.active_tab_idx = idx;
                            }
                            if closed {
                                close_idx = Some(idx);
                            }
                        }

                        ui.add_space(4.0);
                        if theme::icon_button(
                            ui,
                            &p,
                            Icon::Plus,
                            p.text_secondary,
                            "Nueva consola SQL (Ctrl+T)",
                            true,
                        )
                        .clicked()
                        {
                            app.open_new_tab();
                        }

                        if let Some(idx) = close_idx {
                            let removed = app.tabs.remove(idx);
                            app.worker.send(UiCommand::CloseTab { tab_id: removed.id });
                            if app.active_tab_idx >= app.tabs.len() {
                                app.active_tab_idx = app.tabs.len().saturating_sub(1);
                            }
                        }
                    });
                });
            hairline_h(ui, p.border);

            // 2. Console Mini-Toolbar (32px, directly above SQL Editor)
            let (is_running, tx_state) = app
                .tabs
                .get(app.active_tab_idx)
                .map(|t| (t.is_running, t.tx_state))
                .unwrap_or((false, TxState::Idle));
            let run_enabled = app.active_connection.is_some() && !is_running;
            let mut tx_quick_sql: Option<&'static str> = None;
            let mut switch_target: Option<dbcraft_core::ConnectionConfig> = None;
            let mut open_new_conn_modal = false;

            egui::Frame::new()
                .fill(p.bg_canvas)
                .inner_margin(Margin::symmetric(10, 3))
                .show(ui, |ui| {
                    ui.set_height(28.0);
                    ui.horizontal_centered(|ui| {
                        ui.spacing_mut().item_spacing.x = 5.0;

                        if theme::icon_button(
                            ui,
                            &p,
                            Icon::Play,
                            p.success,
                            if app.active_connection.is_some() {
                                "Ejecutar consulta (Ctrl+Enter)"
                            } else {
                                "Selecciona una BD en el selector antes de ejecutar"
                            },
                            !is_running,
                        )
                        .clicked()
                        {
                            app.execute_active_tab(None);
                        }

                        if theme::icon_button(
                            ui,
                            &p,
                            Icon::Stop,
                            p.danger,
                            "Cancelar consulta en ejecución",
                            is_running,
                        )
                        .clicked()
                        {
                            if let Some(tab) = app.tabs.get(app.active_tab_idx) {
                                app.worker.send(UiCommand::CancelQuery { tab_id: tab.id });
                            }
                        }

                        // Prominent Target / Data Source selector (1-click switch)
                        let target_label = if let Some((cfg, info)) = &app.active_connection {
                            let tag = match cfg.engine {
                                EngineKind::Postgres => "PG",
                                EngineKind::Sqlite => "SQLite",
                            };
                            let db_suffix = if info.database.is_empty() {
                                String::new()
                            } else {
                                format!(" ({})", info.database)
                            };
                            RichText::new(format!("● [{tag}] {}{db_suffix}", cfg.name))
                                .color(env_color.unwrap_or(p.text_primary))
                                .strong()
                        } else if app.connecting {
                            RichText::new("● Conectando...").color(p.warning)
                        } else {
                            RichText::new("○ Sin conexión — Seleccionar BD")
                                .color(p.warning)
                                .strong()
                        };

                        egui::ComboBox::from_id_salt("console_target_db_combo")
                            .selected_text(target_label)
                            .width(235.0)
                            .show_ui(ui, |ui| {
                                for cfg in &app.saved_connections {
                                    let is_cur = app
                                        .active_connection
                                        .as_ref()
                                        .map(|(c, _)| c.id == cfg.id)
                                        .unwrap_or(false);
                                    let tag = match cfg.engine {
                                        EngineKind::Postgres => "PG",
                                        EngineKind::Sqlite => "SQLite",
                                    };
                                    let grp = cfg
                                        .group
                                        .as_deref()
                                        .filter(|g| !g.trim().is_empty())
                                        .map(|g| format!(" · {g}"))
                                        .unwrap_or_default();
                                    let entry_text = format!("[{tag}] {}{grp}", cfg.name);
                                    if ui.selectable_label(is_cur, entry_text).clicked() && !is_cur
                                    {
                                        switch_target = Some(cfg.clone());
                                    }
                                }
                                ui.separator();
                                if ui
                                    .button(
                                        RichText::new("+ Nueva conexión...").color(p.accent_hover),
                                    )
                                    .clicked()
                                {
                                    open_new_conn_modal = true;
                                }
                            });

                        if theme::ghost_button(
                            ui,
                            &p,
                            "EXPLAIN",
                            Some((Icon::Lightning, p.warning)),
                            run_enabled,
                        )
                        .on_hover_text("Mostrar plan de ejecución de la consulta actual")
                        .clicked()
                        {
                            app.explain_active_tab();
                        }

                        ui.add_space(2.0);
                        ui.separator();
                        ui.add_space(2.0);

                        egui::ComboBox::from_id_salt("max_rows_combo")
                            .selected_text(format!("{} filas", app.max_rows))
                            .width(86.0)
                            .show_ui(ui, |ui| {
                                for limit in [100, 1_000, 5_000, 10_000] {
                                    ui.selectable_value(
                                        &mut app.max_rows,
                                        limit,
                                        format!("{limit} filas"),
                                    );
                                }
                            });

                        // Quick 1-click COMMIT / ROLLBACK when inside a transaction
                        if app.active_connection.is_some() && tx_state != TxState::Idle {
                            ui.add_space(4.0);
                            ui.separator();
                            ui.add_space(4.0);

                            if tx_state == TxState::InTransaction
                                && ui
                                    .add_enabled(
                                        !is_running,
                                        egui::Button::new(
                                            RichText::new("COMMIT").color(p.success).small().strong(),
                                        )
                                        .fill(p.success_bg)
                                        .stroke(Stroke::new(1.0_f32, p.success))
                                        .corner_radius(CornerRadius::same(5)),
                                    )
                                    .on_hover_text("Confirmar transacción activa (COMMIT;)")
                                    .clicked()
                            {
                                tx_quick_sql = Some("COMMIT;");
                            }

                            if ui
                                .add_enabled(
                                    !is_running,
                                    theme::danger_button(&p, "ROLLBACK", !is_running),
                                )
                                .on_hover_text("Revertir transacción activa (ROLLBACK;)")
                                .clicked()
                            {
                                tx_quick_sql = Some("ROLLBACK;");
                            }
                        }

                        // Right: Transaction state pill
                        if app.active_connection.is_some() {
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    let (tx_label, tx_fg, tx_bg) = match tx_state {
                                        TxState::Idle => ("Tx: Auto", p.success, p.success_bg),
                                        TxState::InTransaction => {
                                            ("En TX", p.warning, p.warning_bg)
                                        }
                                        TxState::FailedTransaction => {
                                            ("TX fallida", p.danger, p.danger_bg)
                                        }
                                    };
                                    theme::pill_badge(ui, tx_label, tx_fg, tx_bg, None);
                                },
                            );
                        }
                    });
                });
            hairline_h(ui, p.border_subtle);

            if let Some(cfg) = switch_target {
                app.connect_to_saved(cfg);
            }
            if open_new_conn_modal {
                app.conn_form.open_new(EngineKind::Postgres);
            }
            if let Some(sql) = tx_quick_sql {
                app.execute_active_tab(Some(sql.to_string()));
            }

            // Dynamic height using draggable `editor_ratio`
            let total_work_height = ui.available_height().max(240.0);
            let editor_height = (total_work_height * app.editor_ratio)
                .clamp(100.0, (total_work_height - 140.0).max(100.0));

            // 3. Full-Bleed Darcula SQL Editor with Active-Line Gutter & Context Menu
            let mut trigger_run = false;
            let mut trigger_explain = false;
            if let Some(tab) = app.tabs.get_mut(app.active_tab_idx) {
                egui::Frame::new()
                    .fill(p.bg_canvas)
                    .inner_margin(Margin::symmetric(10, 8))
                    .show(ui, |ui| {
                        egui::ScrollArea::vertical()
                            .id_salt("sql_editor_scroll")
                            .max_height((editor_height - 16.0).max(80.0))
                            .show(ui, |ui| {
                                ui.horizontal_top(|ui| {
                                    let line_count = tab.sql.lines().count().max(1)
                                        + usize::from(tab.sql.ends_with('\n'));
                                    let digits = line_count.to_string().len().max(2);
                                    let font_id = FontId::monospace(14.0);

                                    // Gutter with highlighted active line number
                                    let mut gutter_job = egui::text::LayoutJob::default();
                                    for line_no in 1..=line_count {
                                        if line_no > 1 {
                                            gutter_job.append(
                                                "\n",
                                                0.0,
                                                egui::TextFormat {
                                                    font_id: font_id.clone(),
                                                    color: p.text_muted,
                                                    ..Default::default()
                                                },
                                            );
                                        }
                                        let is_cur = line_no == tab.cursor_line;
                                        gutter_job.append(
                                            &format!("{line_no:>width$}", width = digits),
                                            0.0,
                                            egui::TextFormat {
                                                font_id: font_id.clone(),
                                                color: if is_cur {
                                                    p.text_primary
                                                } else {
                                                    p.text_muted
                                                },
                                                background: if is_cur {
                                                    p.bg_elevated
                                                } else {
                                                    Color32::TRANSPARENT
                                                },
                                                ..Default::default()
                                            },
                                        );
                                    }

                                    ui.add(egui::Label::new(gutter_job).selectable(false));

                                    ui.separator();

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
                                        .min_size(Vec2::new(
                                            ui.available_width(),
                                            (editor_height - 20.0).max(80.0),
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

                                    // Context menu inside SQL Editor
                                    output.response.context_menu(|ui| {
                                        if ui
                                            .add_enabled(
                                                run_enabled,
                                                egui::Button::new(
                                                    "Ejecutar sentencia (Ctrl+Enter)",
                                                ),
                                            )
                                            .clicked()
                                        {
                                            trigger_run = true;
                                            ui.close_menu();
                                        }
                                        if ui
                                            .add_enabled(
                                                run_enabled,
                                                egui::Button::new("Ejecutar EXPLAIN"),
                                            )
                                            .clicked()
                                        {
                                            trigger_explain = true;
                                            ui.close_menu();
                                        }
                                        ui.separator();
                                        if ui.button("Copiar SQL").clicked() {
                                            ui.ctx().copy_text(tab.sql.clone());
                                            ui.close_menu();
                                        }
                                        if ui.button("Limpiar consola").clicked() {
                                            tab.sql.clear();
                                            ui.close_menu();
                                        }
                                    });
                                });
                            });
                    });
            }

            if trigger_run {
                app.execute_active_tab(None);
            } else if trigger_explain {
                app.explain_active_tab();
            }

            // 4. Draggable 6px Horizontal Splitter
            let (split_rect, split_resp) =
                ui.allocate_exact_size(Vec2::new(ui.available_width(), 6.0), Sense::drag());
            let split_active = split_resp.hovered() || split_resp.dragged();
            if split_active {
                ui.ctx().set_cursor_icon(CursorIcon::ResizeVertical);
            }
            if split_resp.dragged() {
                let delta = split_resp.drag_delta().y;
                app.editor_ratio = (app.editor_ratio + delta / total_work_height).clamp(0.15, 0.78);
            }
            let y_mid = split_rect.center().y;
            let split_stroke = if split_active {
                Stroke::new(2.0_f32, p.accent)
            } else {
                Stroke::new(1.0_f32, p.border)
            };
            ui.painter().line_segment(
                [
                    Pos2::new(split_rect.left(), y_mid),
                    Pos2::new(split_rect.right(), y_mid),
                ],
                split_stroke,
            );

            // 5. Bottom Services Tabs Strip (bg_panel + flat JetBrains underline)
            egui::Frame::new()
                .fill(p.bg_panel)
                .inner_margin(Margin::symmetric(8, 0))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 2.0;

                        if theme::underline_tab(
                            ui,
                            "Resultados",
                            app.bottom_tab == BottomTab::Results,
                            false,
                            false,
                            &p,
                        )
                        .0
                        {
                            app.bottom_tab = BottomTab::Results;
                        }
                        if theme::underline_tab(
                            ui,
                            "Estructura / DDL",
                            app.bottom_tab == BottomTab::Structure,
                            false,
                            false,
                            &p,
                        )
                        .0
                        {
                            app.bottom_tab = BottomTab::Structure;
                        }
                        if theme::underline_tab(
                            ui,
                            &format!("Historial ({})", app.history.len()),
                            app.bottom_tab == BottomTab::History,
                            false,
                            false,
                            &p,
                        )
                        .0
                        {
                            app.bottom_tab = BottomTab::History;
                        }
                        if theme::underline_tab(
                            ui,
                            &format!("Mensajes ({})", app.messages.len()),
                            app.bottom_tab == BottomTab::Messages,
                            false,
                            false,
                            &p,
                        )
                        .0
                        {
                            app.bottom_tab = BottomTab::Messages;
                        }

                        if let Some(tab) = app.tabs.get(app.active_tab_idx) {
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    if tab.is_running {
                                        ui.label(
                                            RichText::new("Ejecutando...").color(p.accent).small(),
                                        );
                                        ui.spinner();
                                    } else if let Some(outcome) = &tab.last_result {
                                        match outcome {
                                            ExecutionOutcome::Rows(rs) => {
                                                let trunc =
                                                    if rs.truncated { " · truncado" } else { "" };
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
                                },
                            );
                        }
                    });
                });
            hairline_h(ui, p.border);

            // 6. Active Bottom Tab Content
            let quote = app.active_identifier_quote();
            let has_demo = app
                .saved_connections
                .iter()
                .any(|c| c.engine == EngineKind::Sqlite);

            match app.bottom_tab {
                BottomTab::Results => {
                    if let Some(tab) = app.tabs.get_mut(app.active_tab_idx) {
                        if let Some(err) = &tab.last_error {
                            egui::Frame::new().inner_margin(Margin::same(10)).show(ui, |ui| {
                                theme::status_banner(
                                    ui,
                                    err,
                                    p.danger,
                                    p.danger_bg,
                                    p.danger_border,
                                );
                            });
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
                                    egui::Frame::new().inner_margin(Margin::same(10)).show(
                                        ui,
                                        |ui| {
                                            theme::status_banner(
                                                ui,
                                                &msg,
                                                p.success,
                                                p.success_bg,
                                                p.success,
                                            );
                                        },
                                    );
                                }
                            }
                        } else {
                            render_welcome_empty_state(ui, &p, has_demo, &mut welcome_action);
                        }
                    }
                }
                BottomTab::Structure => {
                    egui::Frame::new().inner_margin(Margin::same(10)).show(ui, |ui| {
                        structure::render_structure_panel(app, ui);
                    });
                }
                BottomTab::History => {
                    egui::Frame::new().inner_margin(Margin::same(10)).show(ui, |ui| {
                        history::render_history_panel(app, ui);
                    });
                }
                BottomTab::Messages => {
                    egui::Frame::new().inner_margin(Margin::same(10)).show(ui, |ui| {
                        messages::render_messages_panel(&app.messages, ui, &p);
                    });
                }
            }
        });

    if let Some(act) = welcome_action {
        match act {
            WelcomeAction::NewPostgres => app.conn_form.open_new(EngineKind::Postgres),
            WelcomeAction::NewSqlite => app.conn_form.open_new(EngineKind::Sqlite),
            WelcomeAction::ConnectDemo => {
                if let Some(demo) = app
                    .saved_connections
                    .iter()
                    .find(|c| c.engine == EngineKind::Sqlite)
                    .cloned()
                {
                    app.connect_to_saved(demo);
                }
            }
        }
    }
}

fn render_welcome_empty_state(
    ui: &mut egui::Ui,
    p: &Palette,
    has_demo: bool,
    action: &mut Option<WelcomeAction>,
) {
    egui::ScrollArea::vertical()
        .id_salt("welcome_empty_scroll")
        .show(ui, |ui| {
            ui.add_space(22.0);
            ui.vertical_centered(|ui| {
                // Emblem + Title
                theme::paint_brand_logo(ui, 48.0);

                ui.add_space(8.0);
                ui.label(
                    RichText::new("Bienvenido a DB Craft")
                        .color(p.text_primary)
                        .size(16.0)
                        .strong(),
                );
                ui.add_space(3.0);
                ui.label(
                    RichText::new(
                        "Conecta una base de datos o ejecuta una consulta SQL con Ctrl+Enter",
                    )
                    .color(p.text_secondary)
                    .small(),
                );

                ui.add_space(16.0);

                // 3 Quick-Action Cards
                ui.allocate_ui(
                    Vec2::new(620.0_f32.min(ui.available_width() - 24.0), 84.0),
                    |ui| {
                        ui.columns(3, |cols| {
                            if welcome_action_card(
                                &mut cols[0],
                                p,
                                Icon::Database,
                                p.pg_fg,
                                "PostgreSQL",
                                "Conectar a servidor PG",
                            ) {
                                *action = Some(WelcomeAction::NewPostgres);
                            }
                            if welcome_action_card(
                                &mut cols[1],
                                p,
                                Icon::Schema,
                                p.sqlite_fg,
                                "Abrir / crear SQLite",
                                "Archivo local o :memory:",
                            ) {
                                *action = Some(WelcomeAction::NewSqlite);
                            }
                            if welcome_action_card(
                                &mut cols[2],
                                p,
                                Icon::Play,
                                p.success,
                                if has_demo {
                                    "Conectar a Demo"
                                } else {
                                    "SQLite rápido"
                                },
                                "Probar consultas al instante",
                            ) {
                                *action = Some(if has_demo {
                                    WelcomeAction::ConnectDemo
                                } else {
                                    WelcomeAction::NewSqlite
                                });
                            }
                        });
                    },
                );

                ui.add_space(18.0);

                // Sleek IDE shortcuts bar
                egui::Frame::new()
                    .fill(p.bg_panel)
                    .stroke(Stroke::new(1.0_f32, p.border_subtle))
                    .corner_radius(CornerRadius::same(8))
                    .inner_margin(Margin::symmetric(14, 7))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 12.0;
                            shortcut_hint(ui, p, "Ctrl+Enter", "Ejecutar");
                            shortcut_hint(ui, p, "Ctrl+K", "Buscar");
                            shortcut_hint(ui, p, "Ctrl+T", "Nueva consola");
                            shortcut_hint(ui, p, "Ctrl+B", "Explorador");
                            shortcut_hint(ui, p, "F5", "Refrescar");
                        });
                    });
            });
        });
}

fn welcome_action_card(
    ui: &mut egui::Ui,
    p: &Palette,
    icon: Icon,
    icon_color: Color32,
    title: &str,
    subtitle: &str,
) -> bool {
    let desired = Vec2::new(ui.available_width(), 74.0);
    let (rect, resp) = ui.allocate_exact_size(desired, Sense::click());
    if ui.is_rect_visible(rect) {
        let fill = if resp.hovered() {
            p.bg_elevated
        } else {
            p.bg_panel
        };
        let border = if resp.hovered() { p.accent } else { p.border };
        ui.painter().rect_filled(rect, CornerRadius::same(8), fill);
        ui.painter().rect_stroke(
            rect,
            CornerRadius::same(8),
            Stroke::new(1.0_f32, border),
            egui::StrokeKind::Inside,
        );

        let ic_rect = Rect::from_center_size(
            Pos2::new(rect.left() + 22.0, rect.top() + 24.0),
            Vec2::splat(16.0),
        );
        icons::paint_icon(ui.painter(), ic_rect, icon, icon_color);

        ui.painter().text(
            Pos2::new(rect.left() + 38.0, rect.top() + 24.0),
            egui::Align2::LEFT_CENTER,
            title,
            FontId::proportional(12.5),
            p.text_primary,
        );
        ui.painter().text(
            Pos2::new(rect.left() + 14.0, rect.top() + 50.0),
            egui::Align2::LEFT_CENTER,
            subtitle,
            FontId::proportional(11.0),
            p.text_muted,
        );
    }
    resp.clicked()
}

fn shortcut_hint(ui: &mut egui::Ui, p: &Palette, key: &str, label: &str) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 5.0;
        theme::compact_tag(ui, key, p.text_secondary, p.bg_elevated);
        ui.label(RichText::new(label).color(p.text_muted).small());
    });
}

fn hairline_h(ui: &mut egui::Ui, color: Color32) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 1.0), Sense::hover());
    ui.painter().line_segment(
        [
            Pos2::new(rect.left(), rect.center().y),
            Pos2::new(rect.right(), rect.center().y),
        ],
        Stroke::new(1.0_f32, color),
    );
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
