use dbcraft_core::{ConnectionConfig, EngineKind, TxState};
use egui::{CornerRadius, FontId, Margin, RichText, Stroke};

use crate::app::DbCraftApp;
use crate::state::RunScope;
use crate::theme::{self, Icon, Palette};
use crate::views::engine_tag;

pub const ROW_LIMITS: [usize; 4] = [100, 1_000, 5_000, 10_000];

enum Action {
    Run(RunScope),
    Cancel,
    Explain,
    Switch(ConnectionConfig),
    NewConnection,
    QuickSql(&'static str),
}

/// Controls of the active console: run, target database, row limit and transaction.
pub fn render_console_toolbar(app: &mut DbCraftApp, ui: &mut egui::Ui, p: &Palette) {
    let (is_running, tx_state) = app
        .active_tab()
        .map_or((false, TxState::Idle), |t| (t.is_running(), t.tx_state));
    let connected = app.active_connection.is_some();
    let can_run = connected && !is_running;
    let mut action = None;

    egui::Frame::new()
        .fill(p.bg_canvas)
        .inner_margin(Margin::symmetric(10, 3))
        .show(ui, |ui| {
            ui.set_height(28.0);
            ui.horizontal_centered(|ui| {
                ui.spacing_mut().item_spacing.x = 5.0;

                let tip = if connected {
                    "Ejecutar la selección o la sentencia del cursor (Ctrl+Enter)\n\
                     Todo el script: Ctrl+Shift+Enter"
                } else {
                    "Elige primero una base de datos"
                };
                if theme::icon_button(ui, p, Icon::Play, p.success, tip, can_run).clicked() {
                    action = Some(Action::Run(RunScope::Current));
                }
                if theme::icon_button(
                    ui,
                    p,
                    Icon::Stop,
                    p.danger,
                    "Cancelar la consulta en ejecución",
                    is_running,
                )
                .clicked()
                {
                    action = Some(Action::Cancel);
                }

                // The rest of the row needs a fixed width, so the selector takes what is left.
                let compact = ui.available_width() < 430.0;
                let others = if compact { 190.0 } else { 250.0 };
                let selector_width = (ui.available_width() - others).clamp(90.0, 230.0);
                target_selector(app, ui, p, selector_width, &mut action);

                let tip = "Ver el plan de ejecución de la sentencia del cursor";
                let explain = if compact {
                    theme::icon_button(ui, p, Icon::Lightning, p.warning, tip, can_run)
                } else {
                    let icon = Some((Icon::Lightning, p.warning));
                    theme::ghost_button(ui, p, "EXPLAIN", icon, can_run).on_hover_text(tip)
                };
                if explain.clicked() {
                    action = Some(Action::Explain);
                }

                ui.separator();
                let previous_limit = app.max_rows;
                egui::ComboBox::from_id_salt("max_rows_combo")
                    .selected_text(format!("{} filas", app.max_rows))
                    .width(86.0)
                    .show_ui(ui, |ui| {
                        for limit in ROW_LIMITS {
                            let label = format!("{limit} filas");
                            ui.selectable_value(&mut app.max_rows, limit, label);
                        }
                    })
                    .response
                    .on_hover_text(
                        "Filas que se leen cada vez. Al desplazarte hacia el final se leen más.",
                    );
                if app.max_rows != previous_limit {
                    app.remember("max_rows", &app.max_rows.to_string());
                }

                if tx_state == TxState::Idle && connected && ui.available_width() > 110.0 {
                    ui.separator();
                    ui.scope(|ui| {
                        theme::pill_badge(ui, "Autocommit", p.text_secondary, p.bg_elevated, None);
                    })
                    .response
                    .on_hover_text(
                        "Cada sentencia se guarda al ejecutarse. Usa BEGIN para agrupar varias.",
                    );
                }
            });
        });

    if connected && tx_state != TxState::Idle {
        let failed = tx_state == TxState::FailedTransaction;
        transaction_strip(ui, p, failed, is_running, &mut action);
    }

    match action {
        Some(Action::Run(scope)) => app.run_active_tab(scope),
        Some(Action::Cancel) => app.cancel_active_query(),
        Some(Action::Explain) => app.explain_active_tab(),
        Some(Action::Switch(cfg)) => app.connect_to_saved(cfg),
        Some(Action::NewConnection) => app.conn_form.open_new(EngineKind::Postgres),
        Some(Action::QuickSql(sql)) => app.run_quick_sql(sql),
        None => {}
    }
}

fn target_selector(
    app: &DbCraftApp,
    ui: &mut egui::Ui,
    p: &Palette,
    width: f32,
    action: &mut Option<Action>,
) {
    let selected = match (&app.active_connection, &app.connecting) {
        (_, Some(name)) => RichText::new(format!("Conectando a {name}...")).color(p.warning),
        (Some(active), None) => {
            let (tag, _, _) = engine_tag(active.config.engine, p);
            RichText::new(format!("[{tag}] {}", active.config.name))
                .color(p.text_primary)
                .strong()
        }
        (None, None) => RichText::new("Elegir base de datos")
            .color(p.warning)
            .strong(),
    };

    if let Some(color) = app.active_env_color() {
        theme::status_dot(ui, color, true);
    }
    egui::ComboBox::from_id_salt("console_target_db_combo")
        .selected_text(selected)
        .width(width)
        .truncate()
        .show_ui(ui, |ui| {
            for cfg in &app.saved_connections {
                let is_current = app.is_active(cfg.id);
                let (tag, _, _) = engine_tag(cfg.engine, p);
                let group = cfg
                    .group
                    .as_deref()
                    .filter(|g| !g.trim().is_empty())
                    .map(|g| format!(" · {g}"))
                    .unwrap_or_default();
                let text = format!("[{tag}] {}{group}", cfg.name);
                if ui.selectable_label(is_current, text).clicked() && !is_current {
                    *action = Some(Action::Switch(cfg.clone()));
                }
            }
            ui.separator();
            if ui
                .button(RichText::new("Nueva conexión...").color(p.accent_fg))
                .clicked()
            {
                *action = Some(Action::NewConnection);
            }
        });
}

/// Strip shown while a transaction is open. It has its own row so that COMMIT and ROLLBACK stay
/// in reach however narrow the window is.
fn transaction_strip(
    ui: &mut egui::Ui,
    p: &Palette,
    failed: bool,
    is_running: bool,
    action: &mut Option<Action>,
) {
    let (text, fg, bg) = if failed {
        (
            "Transacción fallida: haz ROLLBACK para continuar",
            p.danger,
            p.danger_bg,
        )
    } else {
        (
            "Transacción abierta: nada se guarda hasta el COMMIT",
            p.warning,
            p.warning_bg,
        )
    };
    egui::Frame::new()
        .fill(bg)
        .inner_margin(Margin::symmetric(10, 3))
        .show(ui, |ui| {
            ui.set_height(theme::ICON_BUTTON_SIZE);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if !failed {
                    let commit =
                        egui::Button::new(RichText::new("COMMIT").color(p.success).strong())
                            .fill(p.success_bg)
                            .stroke(Stroke::new(1.0_f32, p.success))
                            .corner_radius(CornerRadius::same(6));
                    if ui
                        .add_enabled(!is_running, commit)
                        .on_hover_text("Guardar los cambios de la transacción")
                        .clicked()
                    {
                        *action = Some(Action::QuickSql("COMMIT"));
                    }
                }
                let rollback = theme::danger_button(p, "ROLLBACK", !is_running);
                if ui
                    .add_enabled(!is_running, rollback)
                    .on_hover_text("Deshacer los cambios de la transacción")
                    .clicked()
                {
                    *action = Some(Action::QuickSql("ROLLBACK"));
                }
                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    let width = ui.available_width();
                    theme::elided_label(ui, text, FontId::proportional(12.5), fg, width)
                        .on_hover_text(text);
                });
            });
        });
}
