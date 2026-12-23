use dbcraft_core::ExecutionOutcome;
use egui::{Margin, RichText, Stroke};

use crate::app::DbCraftApp;
use crate::theme;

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

                // Left: Connection + Engine/Version + DB + READ-ONLY
                if let Some((cfg, info)) = &app.active_connection {
                    ui.label(RichText::new("●").color(p.success).size(9.5));
                    ui.label(
                        RichText::new(format!(
                            "{} · {} ({})",
                            cfg.name,
                            cfg.engine.display_name(),
                            info.version
                        ))
                        .color(p.text_secondary)
                        .small(),
                    );
                    if !info.database.is_empty() {
                        ui.label(RichText::new("·").color(p.text_muted).small());
                        ui.label(
                            RichText::new(&info.database)
                                .color(p.text_primary)
                                .monospace()
                                .size(11.0),
                        );
                    }
                    if cfg.read_only {
                        theme::compact_tag(ui, "READ-ONLY", p.warning, p.warning_bg);
                    }
                } else if app.connecting {
                    ui.label(RichText::new("● Conectando...").color(p.warning).small());
                } else {
                    ui.label(RichText::new("○ Sin conexión").color(p.text_muted).small());
                }

                // Right: Ctrl+K · Ctrl+Enter · UTF-8 · Ln/Col · Execution Status
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;

                    ui.label(
                        RichText::new("Ctrl+K")
                            .color(p.text_muted)
                            .monospace()
                            .size(10.5),
                    );
                    ui.label(RichText::new("·").color(p.border).small());
                    ui.label(
                        RichText::new("Ctrl+Enter")
                            .color(p.text_muted)
                            .monospace()
                            .size(10.5),
                    );
                    ui.label(RichText::new("·").color(p.border).small());
                    ui.label(
                        RichText::new("UTF-8")
                            .color(p.text_muted)
                            .monospace()
                            .size(10.5),
                    );

                    if let Some(tab) = app.tabs.get(app.active_tab_idx) {
                        ui.label(RichText::new("·").color(p.border).small());
                        ui.label(
                            RichText::new(format!(
                                "Ln {}, Col {}",
                                tab.cursor_line, tab.cursor_col
                            ))
                            .color(p.text_secondary)
                            .monospace()
                            .size(10.5),
                        );

                        if tab.is_running {
                            ui.label(RichText::new("·").color(p.border).small());
                            ui.label(RichText::new("Ejecutando...").color(p.accent).small());
                            ui.spinner();
                        } else if tab.last_error.is_some() {
                            ui.label(RichText::new("·").color(p.border).small());
                            ui.label(RichText::new("Error").color(p.danger).small());
                        } else if let Some(outcome) = &tab.last_result {
                            ui.label(RichText::new("·").color(p.border).small());
                            let summary = match outcome {
                                ExecutionOutcome::Rows(rs) => {
                                    let trunc = if rs.truncated { " (trunc.)" } else { "" };
                                    format!("{} filas{trunc} · {} ms", rs.rows.len(), rs.elapsed_ms)
                                }
                                ExecutionOutcome::Affected {
                                    rows_affected,
                                    elapsed_ms,
                                } => format!("{rows_affected} afectadas · {elapsed_ms} ms"),
                            };
                            ui.label(RichText::new(summary).color(p.text_secondary).small());
                        }
                    }
                });
            });
        });
}
