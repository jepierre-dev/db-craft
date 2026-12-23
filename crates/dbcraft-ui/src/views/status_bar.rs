use dbcraft_core::TxState;
use egui::{FontId, Margin, RichText, Stroke};

use crate::app::DbCraftApp;
use crate::theme;
use crate::views::{database_label, transport_warning};

pub fn render_status_bar(app: &DbCraftApp, ctx: &egui::Context) {
    let p = app.palette();
    let frame = egui::Frame::new()
        .fill(p.bg_panel)
        .stroke(Stroke::new(1.0_f32, p.border_subtle))
        .inner_margin(Margin::symmetric(10, 3));

    egui::TopBottomPanel::bottom("status_bar")
        .exact_height(24.0)
        .frame(frame)
        .show(ctx, |ui| {
            ui.horizontal_centered(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                let font = FontId::proportional(11.5);
                let text_width = (ui.available_width() - 330.0).max(120.0) * 0.5;

                if let Some(active) = &app.active_connection {
                    theme::status_dot(ui, p.success, true);
                    let text = format!("{} · {}", active.config.name, active.info.version);
                    theme::elided_label(ui, &text, font.clone(), p.text_secondary, text_width);
                    let database = database_label(active);
                    if !database.is_empty() {
                        theme::elided_label(ui, database, font, p.text_primary, text_width * 0.6)
                            .on_hover_text(&active.info.database);
                    }
                    if active.config.read_only {
                        theme::compact_tag(ui, "SOLO LECTURA", p.warning, p.warning_bg);
                    }
                    let supports_tls = app
                        .registry
                        .capabilities(active.config.engine)
                        .is_some_and(|c| c.supports_tls);
                    if let Some((tag, text)) = transport_warning(&active.config, supports_tls) {
                        ui.scope(|ui| theme::compact_tag(ui, tag, p.warning, p.warning_bg))
                            .response
                            .on_hover_text(text);
                    }
                } else {
                    let (color, text) = match &app.connecting {
                        Some(name) => (p.warning, format!("Conectando a {name}...")),
                        None => (p.text_muted, "Sin conexión".to_string()),
                    };
                    theme::status_dot(ui, color, false);
                    theme::elided_label(ui, &text, font, color, text_width);
                }

                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if app.diagram.as_ref().is_some_and(|d| d.visible) {
                        let help =
                            "Rueda: mover · Ctrl + rueda: zoom · «?» en un tipo: admite NULL";
                        ui.label(RichText::new(help).color(p.text_muted).small());
                        return;
                    }
                    let Some(tab) = app.active_tab() else {
                        return;
                    };
                    let position = format!("Lín. {}, col. {}", tab.cursor_line, tab.cursor_col);
                    ui.label(RichText::new(position).color(p.text_secondary).small());
                    ui.label(
                        RichText::new("Ctrl+K para buscar")
                            .color(p.text_muted)
                            .small(),
                    );
                    if let Some(run) = &tab.run {
                        let seconds = run.started.elapsed().as_secs_f32();
                        let text = format!("Ejecutando {seconds:.1} s");
                        ui.label(RichText::new(text).color(p.accent_fg).small());
                    } else {
                        let (text, color) = match tab.tx_state {
                            TxState::Idle => return,
                            TxState::InTransaction => ("En transacción", p.warning),
                            TxState::FailedTransaction => ("Transacción fallida", p.danger),
                        };
                        ui.label(RichText::new(text).color(color).small());
                    }
                });
            });
        });
}
