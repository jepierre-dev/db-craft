use chrono::Local;
use dbcraft_storage::{AgentActivityEntry, AgentOutcome};
use egui::{Color32, CornerRadius, FontId, Pos2, RichText, ScrollArea, Sense, Vec2};

use super::wrapped;
use crate::app::DbCraftApp;
use crate::state::agents::tool_label;
use crate::theme::{self, Palette};
use crate::views::count;
use crate::views::history::local_time;

const ROW_HEIGHT: f32 = 60.0;
const FOOTER_HEIGHT: f32 = 44.0;

pub fn render(app: &mut DbCraftApp, ui: &mut egui::Ui, p: &Palette) {
    let mut clear = false;
    match &app.agents.activity {
        None => match &app.agents.access {
            Some(Err(err)) => {
                theme::status_banner(ui, err, p.danger, p.danger_bg, p.danger_border);
            }
            _ => {
                ui.spinner();
            }
        },
        Some(Err(err)) => {
            let text = format!("No se pudo leer la actividad: {err}");
            theme::status_banner(ui, &text, p.danger, p.danger_bg, p.danger_border);
        }
        Some(Ok(entries)) if entries.is_empty() => {
            let text = "Ningún agente ha usado DB Craft todavía.";
            wrapped(ui, text, p.text_secondary);
        }
        Some(Ok(entries)) => {
            let height = (ui.available_height() - FOOTER_HEIGHT).max(ROW_HEIGHT);
            list(entries, height, ui, p);
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let button = theme::secondary_button(p, "Borrar registro");
                    clear = ui.add(button).clicked();
                    ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                        let text = "Se guardan las últimas 2.000 llamadas, nunca los datos leídos.";
                        let text = RichText::new(text).color(p.text_muted).small();
                        ui.add(egui::Label::new(text).wrap());
                    });
                });
            });
        }
    }
    if clear {
        app.request_clear_agent_activity();
    }
}

/// Names and SQL come from outside: always plain text, in one line and cut to fit.
fn list(entries: &[AgentActivityEntry], height: f32, ui: &mut egui::Ui, p: &Palette) {
    let now = Local::now();
    ScrollArea::vertical()
        .id_salt("agents_activity_scroll")
        .max_height(height)
        .auto_shrink([false, false])
        .show_rows(ui, ROW_HEIGHT, entries.len(), |ui, range| {
            for entry in &entries[range] {
                let size = Vec2::new(ui.available_width(), ROW_HEIGHT);
                let (rect, response) = ui.allocate_exact_size(size, Sense::hover());
                if response.hovered() {
                    ui.painter()
                        .rect_filled(rect, CornerRadius::same(4), p.bg_hover);
                }
                let dot = Pos2::new(rect.left() + 8.0, rect.top() + 12.0);
                let color = outcome_color(entry.outcome, p);
                ui.painter().circle_filled(dot, 3.4, color);

                let time = local_time(entry.started_at, now);
                let detail = detail(entry);
                let sql = entry.sql.as_deref().unwrap_or_default();
                let sql = sql.split_whitespace().collect::<Vec<_>>().join(" ");
                let title = format!("{} · {}", tool_label(&entry.tool), entry.outcome.label());
                let lines = [
                    (title, FontId::proportional(12.5), p.text_primary, 4.0),
                    (
                        format!("{time} · {detail}"),
                        FontId::proportional(11.5),
                        p.text_secondary,
                        22.0,
                    ),
                    (sql, FontId::monospace(11.5), p.text_secondary, 39.0),
                ];
                for (text, font, color, top) in lines {
                    let galley = theme::elided(ui, &text, font, color, rect.width() - 28.0);
                    let at = Pos2::new(rect.left() + 18.0, rect.top() + top);
                    ui.painter().galley(at, galley, color);
                }
                response.on_hover_ui(|ui| more(entry, ui, p));
            }
        });
}

fn detail(entry: &AgentActivityEntry) -> String {
    let mut parts = vec![who(entry)];
    parts.extend(entry.connection_name.clone());
    parts.join(" · ")
}

/// Nobody checks the name an agent gives itself.
fn who(entry: &AgentActivityEntry) -> String {
    match &entry.client {
        Some(client) => format!("Dice ser {client}"),
        None => "No se identificó".to_string(),
    }
}

fn more(entry: &AgentActivityEntry, ui: &mut egui::Ui, p: &Palette) {
    ui.set_max_width(520.0);
    ui.label(detail(entry));
    let mut numbers = Vec::new();
    numbers.extend(entry.row_count.map(|rows| count(rows as usize, "fila")));
    numbers.extend(entry.elapsed_ms.map(|ms| format!("{ms} ms")));
    if !numbers.is_empty() {
        let text = RichText::new(numbers.join(" · "));
        ui.label(text.color(p.text_secondary));
    }
    if let Some(sql) = &entry.sql {
        let preview: String = sql.chars().take(600).collect();
        ui.label(RichText::new(preview).monospace().size(12.0));
    }
}

fn outcome_color(outcome: AgentOutcome, p: &Palette) -> Color32 {
    match outcome {
        AgentOutcome::Completed => p.success,
        AgentOutcome::Truncated | AgentOutcome::TimedOut => p.warning,
        AgentOutcome::Denied | AgentOutcome::Failed => p.danger,
        AgentOutcome::Started | AgentOutcome::Cancelled => p.text_muted,
    }
}
