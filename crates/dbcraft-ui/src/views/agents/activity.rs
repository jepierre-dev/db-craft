use chrono::Local;
use dbcraft_storage::{AgentActivityEntry, AgentOutcome};
use egui::{Color32, CornerRadius, FontId, Pos2, RichText, ScrollArea, Sense, Vec2};

use super::wrapped;
use crate::app::DbCraftApp;
use crate::state::agents::{call_label, client_label, AgentsState};
use crate::theme::{self, Palette};
use crate::views::history::local_time;

const ROW_HEIGHT: f32 = 60.0;
const FOOTER_HEIGHT: f32 = 58.0;

pub fn render(app: &mut DbCraftApp, ui: &mut egui::Ui, p: &Palette) {
    let (mut clear, mut opened) = (false, None);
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
            opened = list(&app.agents, entries, height, ui, p).cloned();
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let button = theme::secondary_button(p, "Borrar registro");
                    clear = theme::clicked_once(&ui.add(button));
                    ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                        let text =
                            "Se guardan las últimas 2.000 llamadas y los últimos 500 cambios que \
                                    aprobaste, nunca los datos leídos.";
                        let text = RichText::new(text).color(p.text_muted).small();
                        ui.add(egui::Label::new(text).wrap());
                    });
                });
            });
        }
    }
    if opened.is_some() {
        app.agents.detail = opened;
    }
    if clear {
        app.request_clear_agent_activity();
    }
}

/// Names and SQL come from outside: always plain text, in one line and cut to fit.
/// Returns the call the user wants to see whole.
fn list<'e>(
    agents: &AgentsState,
    entries: &'e [AgentActivityEntry],
    height: f32,
    ui: &mut egui::Ui,
    p: &Palette,
) -> Option<&'e AgentActivityEntry> {
    let now = Local::now();
    let mut opened = None;
    ScrollArea::vertical()
        .id_salt("agents_activity_scroll")
        .max_height(height)
        .auto_shrink([false, false])
        .show_rows(ui, ROW_HEIGHT, entries.len(), |ui, range| {
            for entry in &entries[range] {
                let size = Vec2::new(ui.available_width(), ROW_HEIGHT);
                let (rect, response) = ui.allocate_exact_size(size, Sense::click());
                if response.hovered() {
                    ui.painter()
                        .rect_filled(rect, CornerRadius::same(4), p.bg_hover);
                }
                let dot = Pos2::new(rect.left() + 8.0, rect.top() + 12.0);
                let color = outcome_color(entry.outcome, p);
                ui.painter().circle_filled(dot, 3.4, color);

                let time = local_time(entry.started_at, now);
                let detail = detail(agents, entry);
                let sql = entry.sql.as_deref().unwrap_or_default();
                let sql = sql.split_whitespace().collect::<Vec<_>>().join(" ");
                let title = title(entry);
                theme::as_button(ui, p, &response, true, &format!("{title}, {detail}"));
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
                if response.on_hover_text("Ver la llamada completa").clicked() {
                    opened = Some(entry);
                }
            }
        });
    opened
}

pub(super) fn title(entry: &AgentActivityEntry) -> String {
    format!("{} · {}", call_label(entry), entry.outcome.label())
}

pub(super) fn detail(agents: &AgentsState, entry: &AgentActivityEntry) -> String {
    // First, what must not be cut: which one of two connections with the same name it was.
    let mut parts: Vec<String> = agents.connection_of(entry).into_iter().collect();
    parts.push(client_label(entry.client.as_deref()));
    parts.join(" · ")
}

pub(super) fn outcome_color(outcome: AgentOutcome, p: &Palette) -> Color32 {
    match outcome {
        AgentOutcome::Completed | AgentOutcome::Written => p.success,
        AgentOutcome::Truncated | AgentOutcome::TimedOut | AgentOutcome::Unknown => p.warning,
        AgentOutcome::Denied | AgentOutcome::Blocked | AgentOutcome::Failed => p.danger,
        AgentOutcome::Started
        | AgentOutcome::Cancelled
        | AgentOutcome::Rejected
        | AgentOutcome::Expired
        | AgentOutcome::Void => p.text_muted,
    }
}
