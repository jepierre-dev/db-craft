use dbcraft_core::AgentAccess;
use egui::{FontId, RichText};
use uuid::Uuid;

use super::wrapped;
use crate::app::DbCraftApp;
use crate::runtime::agents::AgentRequest;
use crate::state::agents::{access_help, AccessView, AgentConnection};
use crate::theme::{self, Palette};
use crate::views::engine_tag;

enum Action {
    SetEnabled(bool),
    SetAccess(Uuid, AgentAccess),
}

pub fn render(app: &mut DbCraftApp, ui: &mut egui::Ui, p: &Palette) {
    let action = match &app.agents.access {
        None => {
            ui.spinner();
            None
        }
        Some(Err(err)) => {
            // Not a switch that is off: that might not be true.
            let text = format!("No se pudo leer el permiso de los agentes: {err}");
            theme::status_banner(ui, &text, p.danger, p.danger_bg, p.danger_border);
            None
        }
        Some(Ok(access)) => {
            let switch = general_switch(access, ui, p);
            ui.add_space(10.0);
            let mut chosen = None;
            for connection in &access.connections {
                theme::hairline(ui, p.border_subtle);
                ui.add_space(6.0);
                chosen = connection_row(connection, ui, p).or(chosen);
                ui.add_space(8.0);
            }
            switch.or(chosen)
        }
    };
    match action {
        Some(Action::SetEnabled(enabled)) => app.ask_agents(AgentRequest::SetEnabled(enabled)),
        Some(Action::SetAccess(id, level)) => app.request_agent_access(id, level),
        None => {}
    }
}

fn general_switch(access: &AccessView, ui: &mut egui::Ui, p: &Palette) -> Option<Action> {
    // It shows what is stored, not what was just clicked.
    let mut enabled = access.enabled;
    let label = "Permitir el acceso de agentes de IA";
    let clicked = theme::checkbox(ui, p, &mut enabled, label).clicked();
    wrapped(ui, &access.summary(), p.text_secondary);
    if !access.enabled && access.allowed() > 0 {
        wrapped(ui, "Los permisos de abajo se conservan.", p.text_muted);
    }
    clicked.then_some(Action::SetEnabled(!access.enabled))
}

fn connection_row(connection: &AgentConnection, ui: &mut egui::Ui, p: &Palette) -> Option<Action> {
    let mut chosen = None;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        let (tag, fg, bg) = engine_tag(connection.engine, p);
        theme::compact_tag(ui, tag, fg, bg);
        let room = if connection.is_production { 48.0 } else { 0.0 };
        let font = FontId::proportional(13.0);
        let width = ui.available_width() - room;
        theme::elided_label(ui, &connection.name, font, p.text_primary, width);
        if connection.is_production {
            theme::compact_tag(ui, "PROD", p.danger, p.danger_bg);
        } else if let Some(color) = Palette::env_tag_color(connection.color_tag.as_deref()) {
            theme::status_dot(ui, color, true);
        }
    });

    ui.push_id(connection.id, |ui| {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            for level in AgentAccess::ALL {
                let selected = connection.grant.level == level;
                let response = ui.selectable_label(selected, level.label());
                // The name says which connection it is: a screen reader only hears this.
                let name = format!("{}: {}", connection.name, level.label());
                response.widget_info(|| {
                    let kind = egui::WidgetType::RadioButton;
                    egui::WidgetInfo::selected(kind, true, selected, &name)
                });
                let response = response.on_hover_text(access_help(level));
                if response.clicked() && !selected {
                    chosen = Some(level);
                }
            }
        });
        if connection.needs_confirmation() {
            wrapped(ui, "Producción: falta confirmar la lectura.", p.warning);
            wrapped(ui, access_help(connection.effective()), p.text_secondary);
            let button = theme::secondary_button(p, "Confirmar la lectura...");
            if ui.add(button).clicked() {
                chosen = Some(AgentAccess::Read);
            }
            return;
        }
        wrapped(ui, access_help(connection.effective()), p.text_secondary);
        if connection.reads_production() {
            wrapped(ui, "Lectura de producción confirmada.", p.warning);
        }
        if connection.needs_careful_user() {
            ui.add(
                egui::Label::new(
                    RichText::new(
                        "Usa un usuario de base de datos con los permisos justos. DB Craft impide \
                         escribir en esta base, pero no lo que hagan por dentro sus funciones.",
                    )
                    .color(p.text_muted)
                    .small(),
                )
                .wrap(),
            );
        }
    });
    chosen.map(|level| Action::SetAccess(connection.id, level))
}
