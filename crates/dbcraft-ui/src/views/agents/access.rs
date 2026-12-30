use dbcraft_core::{AgentAccess, EngineKind};
use uuid::Uuid;

use super::{connections, wrapped};
use crate::app::DbCraftApp;
use crate::runtime::agents::AgentRequest;
use crate::state::agents::{access_help, AccessFilter, AccessView, POSTGRES_ADVICE};
use crate::theme::icons::draw_inline_icon;
use crate::theme::{self, exact_text, Icon, Palette};
use crate::views::connection_group;

/// With fewer connections, looking at them is faster than searching.
const FILTER_FROM: usize = 8;
/// The header of a group and its first connection, with all that can be said about it.
const ROOM_FOR_ONE: f32 = 230.0;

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
            levels(access, ui, p);
            ui.add_space(6.0);
            // One left behind by a connection that is gone must not hide the others.
            if access.connections.len() > FILTER_FROM || app.agents.filter.is_active() {
                let top = ui.cursor().left_top();
                let filter = &mut app.agents.filter;
                filter_bar(filter, ui, p);
                hidden_by(filter, access, ui, p);
                if filter.has_changed() && filter.is_active() {
                    leave_room(top, ui);
                }
            }
            let (filter, explained) = (&app.agents.filter, app.agents.explained);
            let chosen = connections::list(access, filter, explained, ui, p);
            let chosen = chosen.map(|(id, level)| Action::SetAccess(id, level));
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

/// What each level allows, once for all of them.
fn levels(access: &AccessView, ui: &mut egui::Ui, p: &Palette) {
    let mut connections = access.connections.iter();
    if connections.any(|c| c.engine == EngineKind::Postgres && c.effective() > AgentAccess::Schema)
    {
        wrapped(ui, POSTGRES_ADVICE, p.text_muted);
    }
    let header = connection_group::Header {
        id: ui.make_persistent_id("agents_levels"),
        title: "Qué permite cada nivel",
        detail: None,
        starts_open: false,
    };
    connection_group::show(ui, p, header, |ui| {
        for level in AgentAccess::ALL {
            let text = format!("{}: {}", level.label(), access_help(level));
            wrapped(ui, &text, p.text_secondary);
        }
    });
}

/// In a small window, what goes before the filter gives its place to what the filter finds.
fn leave_room(top: egui::Pos2, ui: &egui::Ui) {
    let below = ui.cursor().top();
    if ui.clip_rect().bottom() - below < ROOM_FOR_ONE {
        let bar = egui::Rect::from_min_max(top, egui::pos2(ui.max_rect().right(), below));
        let at_once = egui::style::ScrollAnimation::none();
        ui.scroll_to_rect_animation(bar, Some(egui::Align::TOP), at_once);
    }
}

/// A permission out of sight is said.
fn hidden_by(filter: &AccessFilter, access: &AccessView, ui: &mut egui::Ui, p: &Palette) {
    let all = access.connections.iter();
    let text = match all.filter(|c| c.is_allowed() && !filter.shows(c)).count() {
        0 => return,
        1 => "El filtro oculta 1 conexión permitida.".to_string(),
        n => format!("El filtro oculta {n} conexiones permitidas."),
    };
    wrapped(ui, &text, p.text_secondary);
    ui.add_space(4.0);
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
            let field = ui.add(
                egui::TextEdit::singleline(&mut filter.text)
                    .layouter(&mut exact_text::line())
                    // Fixed: the button that appears before it would shift an automatic id.
                    .id(egui::Id::unique("agents_filter"))
                    .hint_text(theme::placeholder("Filtrar conexiones...", p))
                    .margin(theme::FIELD_MARGIN)
                    .desired_width(f32::INFINITY),
            );
            field.on_hover_text("Por nombre, grupo, servidor o entorno");
        });
    });
    theme::checkbox(ui, p, &mut filter.only_allowed, "Solo las permitidas");
    ui.add_space(8.0);
}
