use dbcraft_core::TxState;
use egui::{FontId, Margin, RichText, Stroke};

use crate::app::results::summary_key;
use crate::app::DbCraftApp;
use crate::state::{BottomTab, QueryTab};
use crate::theme;
use crate::views::{count, database_label, transport_warning, LOST_HINT};

pub fn render_status_bar(app: &DbCraftApp, root: &mut egui::Ui) {
    let p = app.palette();
    let frame = egui::Frame::new()
        .fill(p.bg_panel)
        .stroke(Stroke::new(1.0_f32, p.border_subtle))
        .inner_margin(Margin::symmetric(10, 3));

    egui::Panel::bottom("status_bar")
        .exact_size(24.0)
        .show_separator_line(false)
        .frame(frame)
        .show(root, |ui| {
            ui.horizontal_centered(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                let font = FontId::proportional(11.5);
                let text_width = (ui.available_width() - 330.0).max(120.0) * 0.5;

                if let Some(active) = &app.active_connection {
                    let (dot, color, state) = match active.lost {
                        true => (p.warning, p.warning, "Conexión perdida"),
                        false => (p.success, p.text_secondary, active.info.version.as_str()),
                    };
                    theme::status_dot(ui, dot, !active.lost);
                    let text = format!("{} · {state}", active.config.name);
                    let label = theme::elided_label(ui, &text, font.clone(), color, text_width);
                    if active.lost {
                        label.on_hover_text(LOST_HINT);
                    }
                    let database = database_label(active);
                    if !database.is_empty() {
                        theme::elided_label(ui, database, font, p.text_primary, text_width * 0.6)
                            .on_hover_text(&active.info.database);
                    }
                    if active.config.read_only {
                        theme::compact_tag(ui, "SOLO LECTURA", p.warning, p.warning_bg);
                    }
                    if let Some(ssh) = &active.config.ssh {
                        let server = format!("{}@{}:{}", ssh.username, ssh.host, ssh.port);
                        let text = match active.lost {
                            true => format!("Pasaba por un túnel SSH a través de {server}"),
                            false => format!("Conectado por un túnel SSH a través de {server}"),
                        };
                        ui.scope(|ui| {
                            theme::compact_tag(ui, "TÚNEL SSH", p.text_secondary, p.bg_elevated);
                        })
                        .response
                        .on_hover_text(text);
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
                        Some(connecting) => (p.warning, connecting.text()),
                        None => (p.text_muted, "Sin conexión".to_string()),
                    };
                    theme::status_dot(ui, color, false);
                    theme::elided_label(ui, &text, font, color, text_width);
                }

                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if app.diagram.as_ref().is_some_and(|d| d.visible) {
                        let help =
                            "Rueda: mover · Ctrl + rueda: zoom · «?» en un tipo: admite NULL";
                        ui.label(
                            RichText::new(theme::keys(ui.ctx(), help))
                                .color(p.text_muted)
                                .small(),
                        );
                        return;
                    }
                    let Some(tab) = app.active_tab() else {
                        return;
                    };
                    let position = format!("Lín. {}, col. {}", tab.cursor_line, tab.cursor_col);
                    ui.label(RichText::new(position).color(p.text_secondary).small());
                    let summary =
                        selection_summary(tab).filter(|_| app.bottom_tab == BottomTab::Results);
                    if let Some(text) = summary {
                        let width = (ui.available_width() - 90.0).max(80.0);
                        let font = FontId::proportional(11.5);
                        theme::elided_label(ui, &text, font, p.text_primary, width);
                    } else {
                        ui.label(
                            RichText::new(theme::keys(ui.ctx(), "Ctrl+K para buscar"))
                                .color(p.text_muted)
                                .small(),
                        );
                    }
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

/// Count, sum, average and extremes of the selected cells. The numbers are exact.
fn selection_summary(tab: &QueryTab) -> Option<String> {
    let wanted = summary_key(tab)?;
    let cells = count(wanted.range.cells(), "celda");
    let Some((_, result)) = tab
        .view
        .summary
        .ready
        .as_ref()
        .filter(|(key, _)| *key == wanted)
    else {
        return Some(format!("{cells} · calculando..."));
    };
    let summary = match result {
        Ok(summary) => summary,
        Err(err) => return Some(format!("{cells} · sin calcular · {err}")),
    };
    let mut parts = vec![cells];
    if summary.nulls > 0 {
        parts.push(format!("NULL: {}", summary.nulls));
    }
    for (label, value) in [
        ("Suma", &summary.sum),
        ("Promedio", &summary.average),
        ("Mín.", &summary.min),
        ("Máx.", &summary.max),
    ] {
        if let Some(value) = value {
            parts.push(format!("{label}: {}", shorten(value)));
        }
    }
    Some(parts.join(" · "))
}

/// Long texts would push the rest of the numbers out of the bar.
fn shorten(value: &str) -> String {
    const MAX: usize = 40;
    let line = value.replace(['\r', '\n'], " ");
    match line.char_indices().nth(MAX) {
        Some((end, _)) => format!("{}…", &line[..end]),
        None => line,
    }
}
