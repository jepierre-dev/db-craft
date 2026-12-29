use dbcraft_core::{ConnectionConfig, EngineKind, TxState};
use egui::{CornerRadius, FontId, Margin, RichText, Stroke};

use crate::app::editing::EditorCommand;
use crate::app::DbCraftApp;
use crate::state::RunScope;
use crate::theme::{self, Icon, Palette};
use crate::views::engine_tag;

pub const ROW_LIMITS: [usize; 4] = [100, 1_000, 5_000, 10_000];

enum Action {
    Run(RunScope),
    Cancel,
    Explain,
    Switch(Box<ConnectionConfig>),
    NewConnection,
    QuickSql(&'static str),
    OpenFile,
    SaveFile { choose_path: bool },
    Edit(EditorCommand),
    Find,
    ToggleCompletion,
    DiscardConsoles,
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
                     Todo el script: Ctrl+Mayús+Enter"
                } else {
                    "Elige primero una base de datos"
                };
                let tip = theme::keys(ui.ctx(), tip);
                let run = theme::icon_button(ui, p, Icon::Play, p.success, &tip, can_run);
                if theme::clicked_once(&run) {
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
                let compact = ui.available_width() < 505.0;
                let large = app.active_tab().is_some_and(|t| t.large);
                let others = if compact { 265.0 } else { 325.0 };
                let others = if large { others + 92.0 } else { others };
                let selector_width = (ui.available_width() - others).clamp(90.0, 230.0);
                target_selector(app, ui, p, selector_width, &mut action);

                let tip = "Ver el plan de ejecución de la sentencia del cursor";
                let explain = if compact {
                    theme::icon_button(ui, p, Icon::Lightning, p.warning, tip, can_run)
                } else {
                    let icon = Some((Icon::Lightning, p.warning));
                    theme::ghost_button(ui, p, "EXPLAIN", icon, can_run).on_hover_text(tip)
                };
                if theme::clicked_once(&explain) {
                    action = Some(Action::Explain);
                }

                let automatic = app.completion.automatic;
                console_menu(ui, p, app.discardable_consoles(), automatic, &mut action);
                if large {
                    ui.scope(|ui| theme::compact_tag(ui, "TEXTO GRANDE", p.warning, p.warning_bg))
                        .response
                        .on_hover_text(theme::keys(
                            ui.ctx(),
                            "Para que escribir siga siendo ágil, no se colorea ni se marca la \
                             sentencia actual.\nCtrl+Enter sigue ejecutando la del cursor.",
                        ));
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
        Some(Action::Switch(cfg)) => app.connect_to_saved(*cfg),
        Some(Action::NewConnection) => app.conn_form.open_new(EngineKind::Postgres),
        Some(Action::QuickSql(sql)) => app.run_quick_sql(sql),
        Some(Action::OpenFile) => app.open_sql_file(),
        Some(Action::SaveFile { choose_path }) => app.save_active_tab(choose_path),
        Some(Action::Edit(command)) => {
            app.run_editor_command(command);
            app.focus_editor = true;
        }
        Some(Action::Find) => app.find.show(true, ""),
        Some(Action::ToggleCompletion) => {
            app.toggle_automatic_completion();
            app.focus_editor = true;
        }
        Some(Action::DiscardConsoles) => app.ask_to_discard_consoles(),
        None => {}
    }
}

fn console_menu(
    ui: &mut egui::Ui,
    p: &Palette,
    discardable: usize,
    completes_as_typed: bool,
    action: &mut Option<Action>,
) {
    theme::chevron_menu(ui, p, "SQL", |ui| {
        let mut entry = |ui: &mut egui::Ui, label: &str, chosen: Action| {
            if ui.button(theme::keys(ui.ctx(), label)).clicked() {
                *action = Some(chosen);
                ui.close();
            }
        };
        entry(ui, "Abrir archivo... (Ctrl+O)", Action::OpenFile);
        let save = |choose_path| Action::SaveFile { choose_path };
        entry(ui, "Guardar (Ctrl+S)", save(false));
        entry(ui, "Guardar como... (Ctrl+Mayús+S)", save(true));
        ui.separator();
        let format = Action::Edit(EditorCommand::Format);
        entry(ui, "Formatear (Ctrl+Alt+L)", format);
        entry(ui, "Buscar y reemplazar (Ctrl+R)", Action::Find);
        if discardable > 0 {
            ui.separator();
            let label = format!("Descartar consolas ilegibles ({discardable})...");
            entry(ui, &label, Action::DiscardConsoles);
        }
        ui.separator();
        let mut checked = completes_as_typed;
        let tip = theme::keys(ui.ctx(), "Con Ctrl+Espacio las tienes siempre");
        let choice = theme::checkbox(ui, p, &mut checked, "Sugerir al escribir");
        if theme::clicked_once(&choice.on_hover_text(tip)) {
            *action = Some(Action::ToggleCompletion);
            ui.close();
        }
    });
}

/// Saved connection the active console was last used with, when nothing is connected.
fn remembered_connection(app: &DbCraftApp) -> Option<&ConnectionConfig> {
    if app.active_connection.is_some() || app.connecting.is_some() {
        return None;
    }
    let id = app.active_tab()?.connection_id?;
    app.saved_connections.iter().find(|c| c.id == id)
}

fn target_selector(
    app: &DbCraftApp,
    ui: &mut egui::Ui,
    p: &Palette,
    width: f32,
    action: &mut Option<Action>,
) {
    let selected = match (&app.active_connection, &app.connecting) {
        (_, Some(connecting)) => RichText::new(connecting.text()).color(p.warning),
        (Some(active), None) => {
            let (tag, _, _) = engine_tag(active.config.engine, p);
            RichText::new(format!("[{tag}] {}", active.config.name))
                .color(p.text_primary)
                .strong()
        }
        (None, None) => {
            let text = match remembered_connection(app) {
                Some(cfg) => format!("Sin conectar · {}", cfg.name),
                None => "Elegir base de datos".to_string(),
            };
            RichText::new(text).color(p.warning).strong()
        }
    };

    if let Some(color) = app.active_env_color() {
        theme::status_dot(ui, color, true);
    }
    if let Some(cfg) = remembered_connection(app) {
        let tip = format!("Conectar a «{}», la última usada en esta consola", cfg.name);
        if theme::icon_button(ui, p, Icon::Database, p.accent_fg, &tip, true).clicked() {
            *action = Some(Action::Switch(Box::new(cfg.clone())));
        }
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
                    *action = Some(Action::Switch(Box::new(cfg.clone())));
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
                    // Without it, ROLLBACK takes its place.
                    let commit = theme::NamedButton::new("COMMIT", commit);
                    let commit = ui
                        .add_enabled(!is_running, commit)
                        .on_hover_text("Guardar los cambios de la transacción");
                    if theme::clicked_once(&commit) {
                        *action = Some(Action::QuickSql("COMMIT"));
                    }
                }
                let rollback = theme::danger_button(p, "ROLLBACK", !is_running);
                let rollback = ui
                    .add_enabled(!is_running, rollback)
                    .on_hover_text("Deshacer los cambios de la transacción");
                if theme::clicked_once(&rollback) {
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
