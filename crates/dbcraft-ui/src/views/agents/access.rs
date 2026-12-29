use dbcraft_core::AgentAccess;
use egui::{FontId, RichText};
use uuid::Uuid;

use super::wrapped;
use crate::app::DbCraftApp;
use crate::runtime::agents::AgentRequest;
use crate::state::agents::{
    access_help, write_refusal_help, AccessFilter, AccessView, AgentConnection,
};
use crate::theme::icons::draw_inline_icon;
use crate::theme::{self, exact_text, Icon, Palette};
use crate::views::engine_tag;

/// With fewer connections, looking at them is faster than searching.
const FILTER_FROM: usize = 8;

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
            if access.connections.len() > FILTER_FROM {
                filter_bar(&mut app.agents.filter, ui, p);
            }
            let (filter, explained) = (&app.agents.filter, app.agents.explained);
            let listed: Vec<_> = access
                .connections
                .iter()
                .filter(|c| filter.shows(c))
                .collect();
            if listed.is_empty() && !access.connections.is_empty() {
                wrapped(
                    ui,
                    "Ninguna conexión coincide con el filtro.",
                    p.text_secondary,
                );
            }
            let mut chosen = None;
            for connection in listed {
                theme::hairline(ui, p.border_subtle);
                ui.add_space(6.0);
                chosen = connection_row(connection, explained, ui, p).or(chosen);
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
    let clicked = theme::clicked_once(&theme::checkbox(ui, p, &mut enabled, label));
    wrapped(ui, &access.summary(), p.text_secondary);
    if !access.enabled && access.allowed() > 0 {
        wrapped(ui, "Los permisos de abajo se conservan.", p.text_muted);
    }
    clicked.then_some(Action::SetEnabled(!access.enabled))
}

fn filter_bar(filter: &mut AccessFilter, ui: &mut egui::Ui, p: &Palette) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        ui.set_height(theme::ICON_BUTTON_SIZE);
        draw_inline_icon(ui, 13.0, Icon::Search, p.text_muted);
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let (tip, color) = ("Quitar el filtro", p.text_secondary);
            if !filter.text.is_empty()
                && theme::icon_button(ui, p, Icon::Close, color, tip, true).clicked()
            {
                filter.text.clear();
            }
            ui.add(
                egui::TextEdit::singleline(&mut filter.text)
                    .layouter(&mut exact_text::line())
                    // Fixed: the button that appears before it would shift an automatic id.
                    .id(egui::Id::unique("agents_filter"))
                    .hint_text(theme::placeholder("Filtrar conexiones...", p))
                    .margin(theme::FIELD_MARGIN)
                    .desired_width(f32::INFINITY),
            );
        });
    });
    theme::checkbox(ui, p, &mut filter.only_allowed, "Solo las permitidas");
    ui.add_space(8.0);
}

fn connection_row(
    connection: &AgentConnection,
    explained: Option<Uuid>,
    ui: &mut egui::Ui,
    p: &Palette,
) -> Option<Action> {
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

    if connection.is_in_memory {
        let text = "No disponible: solo existe dentro de DB Craft.";
        wrapped(ui, text, p.text_secondary);
        return None;
    }

    ui.push_id(connection.id, |ui| {
        ui.horizontal_wrapped(|ui| {
            // The four fit in one line at the usual width of the panel.
            ui.spacing_mut().item_spacing.x = 3.0;
            ui.spacing_mut().button_padding.x = 6.0;
            for level in AgentAccess::ALL {
                // What really applies, not what was asked for and nobody has confirmed.
                let selected = connection.effective() == level;
                // It can be pressed all the same: the answer is why not.
                let refusal = connection.refuses_writes;
                let refusal = refusal.filter(|_| level == AgentAccess::Write);
                let mut label = RichText::new(level.label());
                // The name says which connection it is: a screen reader only hears this.
                let mut name = format!("{}: {}", connection.name, level.label());
                if refusal.is_some() {
                    label = label.color(p.text_muted);
                    name.push_str(", no disponible");
                }
                let response = ui.selectable_label(selected, label);
                response.widget_info(|| {
                    let kind = egui::Role::RadioButton;
                    egui::WidgetInfo::selected(kind, true, selected, &name)
                });
                let help = refusal.map_or(access_help(level), write_refusal_help);
                let response = response.on_hover_text(help);
                // Choosing what already applies withdraws the pending request.
                if theme::clicked_once(&response) && (!selected || connection.needs_confirmation())
                {
                    chosen = Some(level);
                }
            }
        });
        let refusal = connection.refuses_writes;
        if let (true, Some(refusal)) = (explained == Some(connection.id), refusal) {
            wrapped(ui, write_refusal_help(refusal), p.warning);
        }
        if connection.needs_confirmation() {
            wrapped(ui, access_help(connection.effective()), p.text_secondary);
            wrapped(ui, "Producción: falta confirmar la lectura.", p.warning);
            let button = theme::secondary_button(p, "Confirmar la lectura...");
            if theme::clicked_once(&ui.add(button)) {
                chosen = Some(AgentAccess::Read);
            }
            return;
        }
        wrapped(ui, access_help(connection.effective()), p.text_secondary);
        if connection.reads_production() {
            wrapped(ui, "Lectura de producción confirmada.", p.warning);
        }
        if let Some(advice) = connection.advice() {
            let text = RichText::new(advice).color(p.text_muted).small();
            ui.add(egui::Label::new(text).wrap());
        }
    });
    chosen.map(|level| Action::SetAccess(connection.id, level))
}
