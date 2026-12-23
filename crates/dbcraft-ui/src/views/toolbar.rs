use dbcraft_core::TxState;
use egui::{CornerRadius, Margin, RichText, Stroke};

use crate::app::DbCraftApp;
use crate::runtime::UiCommand;
use crate::theme::{self, ThemeMode};

pub fn render_top_bar(app: &mut DbCraftApp, ctx: &egui::Context) {
    let p = app.palette();
    let frame = egui::Frame::new()
        .fill(p.bg_panel)
        .stroke(Stroke::new(1.0_f32, p.border_subtle))
        .inner_margin(Margin::symmetric(12, 8));

    egui::TopBottomPanel::top("top_toolbar")
        .frame(frame)
        .show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;

                // Brand mark
                ui.label(RichText::new("◆").color(p.accent).size(15.0));
                ui.label(
                    RichText::new("DB Craft")
                        .color(p.text_primary)
                        .size(15.0)
                        .strong(),
                );

                ui.add_space(4.0);
                ui.separator();
                ui.add_space(2.0);

                let is_running = app
                    .tabs
                    .get(app.active_tab_idx)
                    .map(|t| t.is_running)
                    .unwrap_or(false);
                let run_enabled = app.active_connection.is_some() && !is_running;

                // Primary action: Execute
                if ui
                    .add_enabled(run_enabled, theme::primary_button(&p, "▶ Ejecutar"))
                    .on_hover_text("Ejecutar consulta actual (Ctrl+Enter)")
                    .clicked()
                {
                    app.execute_active_tab(None);
                }

                // Secondary action: EXPLAIN
                if ui
                    .add_enabled(run_enabled, theme::secondary_button(&p, "EXPLAIN"))
                    .on_hover_text("Mostrar plan de ejecución de la consulta actual")
                    .clicked()
                {
                    app.explain_active_tab();
                }

                // Destructive action: Cancel (highlighted softly when running)
                if ui
                    .add_enabled(
                        is_running,
                        theme::danger_button(&p, "■ Cancelar", is_running),
                    )
                    .on_hover_text("Cancelar consulta en ejecución")
                    .clicked()
                {
                    if let Some(tab) = app.tabs.get(app.active_tab_idx) {
                        app.worker.send(UiCommand::CancelQuery { tab_id: tab.id });
                    }
                }

                ui.add_space(2.0);
                ui.separator();
                ui.add_space(2.0);

                // New connection button
                if ui
                    .add(theme::secondary_button(&p, "+ Nueva conexión"))
                    .clicked()
                {
                    app.conn_form.open = true;
                    app.conn_form.test_status = None;
                }

                // Row limit selector
                ui.add_space(4.0);
                ui.label(RichText::new("Límite").color(p.text_secondary).small());
                egui::ComboBox::from_id_salt("max_rows_combo")
                    .selected_text(format!("{}", app.max_rows))
                    .width(74.0)
                    .show_ui(ui, |ui| {
                        for limit in [100, 1_000, 5_000, 10_000] {
                            ui.selectable_value(&mut app.max_rows, limit, format!("{limit}"));
                        }
                    });

                // Right side: Theme toggle + Connection / TX pills
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let (theme_icon, theme_tip) = match app.theme_mode {
                        ThemeMode::Dark => ("☀", "Cambiar a tema claro"),
                        ThemeMode::Light => ("🌙", "Cambiar a tema oscuro"),
                    };
                    let toggle_btn = egui::Button::new(RichText::new(theme_icon).size(13.5))
                        .fill(p.bg_elevated)
                        .stroke(Stroke::new(1.0_f32, p.border))
                        .corner_radius(CornerRadius::same(6));
                    if ui.add(toggle_btn).on_hover_text(theme_tip).clicked() {
                        app.toggle_theme(ctx);
                    }

                    if let Some((cfg, _info)) = &app.active_connection {
                        if ui.add(theme::secondary_button(&p, "Desconectar")).clicked() {
                            app.worker.send(UiCommand::Disconnect);
                        }

                        if let Some(tab) = app.tabs.get(app.active_tab_idx) {
                            let (tx_label, tx_fg, tx_bg) = match tab.tx_state {
                                TxState::Idle => ("Auto-commit", p.success, p.success_bg),
                                TxState::InTransaction => ("En TX", p.warning, p.warning_bg),
                                TxState::FailedTransaction => ("TX fallida", p.danger, p.danger_bg),
                            };
                            theme::pill_badge(ui, tx_label, tx_fg, tx_bg, None);
                        }

                        theme::pill_badge(
                            ui,
                            format!("● {}", cfg.name),
                            p.text_primary,
                            p.bg_elevated,
                            Some(p.border),
                        );
                    } else if app.connecting {
                        ui.label(
                            RichText::new("Conectando...")
                                .color(p.text_secondary)
                                .small(),
                        );
                        ui.spinner();
                    } else {
                        theme::pill_badge(
                            ui,
                            "○ Sin conexión",
                            p.text_muted,
                            p.bg_elevated,
                            Some(p.border_subtle),
                        );
                    }
                });
            });
        });
}
