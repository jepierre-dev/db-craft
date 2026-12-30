//! The connections in their groups, each one with the permission of the agents.
//!
//! What a connection takes is measured, not fixed, and `level_picker` knows nothing about
//! connections: that leaves room for a permission for each database under them.
use dbcraft_core::{AgentAccess, EngineKind, WriteRefusal};
use egui::{pos2, FontId, Id, Rect, RichText, Ui};
use uuid::Uuid;

use super::wrapped;
use crate::state::agents::{
    access_help, group_access, write_refusal_help, AccessFilter, AccessView, AgentConnection,
};
use crate::state::connection_groups::in_groups;
use crate::theme::{self, Palette};
use crate::views::{connection_group, engine_tag};

/// Lists the ones that the filter shows. Returns the level that was chosen for one of them.
pub fn list(
    access: &AccessView,
    filter: &AccessFilter,
    explained: Option<Uuid>,
    ui: &mut Ui,
    p: &Palette,
) -> Option<(Uuid, AgentAccess)> {
    let mut chosen = None;
    let mut is_any = false;
    for (name, connections) in in_groups(&access.connections, |c| c.group.as_deref()) {
        let mut listed = connections.iter().filter(|c| filter.shows(c)).peekable();
        if listed.peek().is_none() {
            continue;
        }
        is_any = true;
        // Of the whole group: the filter must not hide a permission.
        let (detail, highest) = group_access(&connections);
        let color = match highest {
            AgentAccess::None => p.text_muted,
            AgentAccess::Write => p.warning,
            _ => p.text_primary,
        };
        let header = connection_group::Header {
            // What each search finds is in sight, and then the user finds all as it was.
            id: ui.make_persistent_id(("agents_group", name, filter.search())),
            title: name,
            detail: Some((&detail, color)),
            starts_open: true,
        };
        connection_group::show(ui, p, header, |ui| {
            for connection in listed {
                let is_explained = explained == Some(connection.id);
                let level = if_in_sight(connection, is_explained, ui, |ui| {
                    row(connection, is_explained, ui, p)
                });
                chosen = level.map(|level| (connection.id, level)).or(chosen);
            }
        });
        ui.add_space(4.0);
    }
    if !is_any && !access.connections.is_empty() {
        let text = "Ninguna conexión coincide con el filtro.";
        wrapped(ui, text, p.text_secondary);
    }
    chosen
}

/// Drawing hundreds of connections in every frame would be slow. The ones far from sight only
/// leave their room, once it is known.
fn if_in_sight<R>(
    connection: &AgentConnection,
    is_explained: bool,
    ui: &mut Ui,
    draw: impl FnOnce(&mut Ui) -> Option<R>,
) -> Option<R> {
    let measured = Id::unique(("agents_row_height", connection.id));
    // The row with the keyboard is always there, or it would lose it when it is scrolled away.
    let with_keyboard = Id::unique("agents_row_with_keyboard");
    let looks = Id::unique((
        ui.available_width().to_bits(),
        ui.pixels_per_point().to_bits(),
        is_explained,
        connection.effective().as_str(),
        connection.needs_confirmation(),
        connection.is_in_memory,
    ));
    let height = ui.data(|d| d.get_temp::<(Id, f32)>(measured));
    let height = height.filter(|(of, _)| *of == looks).map(|(_, h)| h);
    let top = ui.cursor().top();
    if let Some(height) = height {
        let clip = ui.clip_rect();
        // As much again on each side, so that Tab always finds the next one.
        let margin = clip.height();
        let is_far = top > clip.bottom() + margin || top + height < clip.top() - margin;
        let focused = ui.memory(|m| m.focused()).is_some();
        let keeps = focused && ui.data(|d| d.get_temp(with_keyboard)) == Some(connection.id);
        if is_far && !keeps {
            ui.allocate_space(egui::vec2(ui.available_width(), height));
            return None;
        }
    }
    let drawn = ui.scope(draw);
    let rect = drawn.response.rect;
    ui.data_mut(|d| d.insert_temp(measured, (looks, rect.height())));
    let focused = ui.memory(|m| m.focused());
    let focused = focused.and_then(|id| ui.ctx().read_response(id));
    if focused.is_some_and(|r| r.layer_id == ui.layer_id() && rect.contains(r.rect.center())) {
        ui.data_mut(|d| d.insert_temp(with_keyboard, connection.id));
    }
    drawn.inner
}

fn row(
    connection: &AgentConnection,
    is_explained: bool,
    ui: &mut Ui,
    p: &Palette,
) -> Option<AgentAccess> {
    theme::hairline(ui, p.border_subtle);
    ui.add_space(4.0);
    let top = ui.cursor().top();
    ui.spacing_mut().item_spacing.y = 3.0;
    facts(connection, ui, p);

    let mut chosen = None;
    if connection.is_in_memory {
        let text = "No disponible: solo existe dentro de DB Craft.";
        wrapped(ui, text, p.text_secondary);
    } else {
        ui.push_id(connection.id, |ui| {
            let name = connection.full_name();
            let (applies, refusal) = (connection.effective(), connection.refuses_writes);
            let is_pending = connection.needs_confirmation();
            chosen = level_picker(&name, applies, is_pending, refusal, top, ui, p);
            if let (true, Some(refusal)) = (is_explained, refusal) {
                wrapped(ui, write_refusal_help(refusal), p.warning);
            }
            if is_pending {
                wrapped(ui, access_help(applies), p.text_secondary);
                wrapped(ui, "Producción: falta confirmar la lectura.", p.warning);
                let button = theme::secondary_button(p, "Confirmar la lectura...");
                if theme::clicked_once(&ui.add(button)) {
                    chosen = Some(AgentAccess::Read);
                }
            } else if connection.reads_production() {
                wrapped(ui, "Lectura de producción confirmada.", p.warning);
            }
        });
    }
    ui.add_space(5.0);
    chosen
}

/// Which connection it is: two lines, whatever the width.
fn facts(connection: &AgentConnection, ui: &mut Ui, p: &Palette) {
    // Lines of text, not of buttons.
    let button_height = std::mem::replace(&mut ui.spacing_mut().interact_size.y, 16.0);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        let (tag, fg, bg) = engine_tag(connection.engine, p);
        theme::compact_tag(ui, tag, fg, bg);
        let font = FontId::proportional(13.0);
        let width = ui.available_width();
        let name = theme::elided_label(ui, &connection.name, font, p.text_primary, width);
        said(&name, &connection.name);
    });
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 5.0;
        let (tag, color) = match connection.is_production {
            true => (Some("prod"), p.danger),
            false => (connection.color_tag.as_deref(), p.text_secondary),
        };
        let dot = Palette::env_tag_color(tag);
        theme::status_dot(ui, dot.unwrap_or(p.text_muted), dot.is_some());
        let small = |text: &str, color| RichText::new(text).color(color).size(11.5);
        let environment = connection.environment();
        // A tag of another program can be of any length.
        let width = ui.available_width() * 0.5;
        let font = FontId::proportional(11.5);
        let shown = theme::elided_label(ui, environment, font.clone(), color, width);
        said(&shown, environment);
        if connection.target.read_only {
            ui.label(small("·", p.text_muted));
            ui.label(small("Solo lectura", p.text_primary));
        }
        ui.label(small("·", p.text_muted));
        let width = ui.available_width();
        let place = theme::elided_label(ui, &connection.place, font, p.text_muted, width);
        said(&place, &connection.place);
        if connection.engine == EngineKind::Sqlite {
            place.on_hover_text(&connection.target.database);
        }
    });
    ui.spacing_mut().interact_size.y = button_height;
}

/// For whoever listens to it: the text is painted, and it could be cut.
fn said(response: &egui::Response, text: &str) {
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, text));
}

/// The four levels, with the one that applies marked. `top` is where what they belong to begins.
fn level_picker(
    name: &str,
    applies: AgentAccess,
    is_pending: bool,
    refusal: Option<WriteRefusal>,
    top: f32,
    ui: &mut Ui,
    p: &Palette,
) -> Option<AgentAccess> {
    let mut chosen = None;
    ui.horizontal_wrapped(|ui| {
        // The four fit in one line at the usual width of the panel.
        ui.spacing_mut().item_spacing.x = 3.0;
        ui.spacing_mut().button_padding.x = 6.0;
        for level in AgentAccess::ALL {
            // What really applies, not what was asked for and nobody has confirmed.
            let selected = applies == level;
            // It can be pressed all the same: the answer is why not.
            let refusal = refusal.filter(|_| level == AgentAccess::Write);
            let mut label = RichText::new(level.label());
            // Whose level it is too: a screen reader only hears this.
            let mut name = format!("{name}: {}", level.label());
            if refusal.is_some() {
                label = label.color(p.text_muted);
                name.push_str(", no disponible");
            }
            let response = ui.selectable_label(selected, label);
            response.widget_info(|| {
                let kind = egui::Role::RadioButton;
                egui::WidgetInfo::selected(kind, true, selected, &name)
            });
            if response.gained_focus() {
                // With its name in sight too.
                let from = pos2(response.rect.left(), top);
                let seen = Rect::from_min_max(from, response.rect.max);
                ui.scroll_to_rect(seen.expand(6.0), None);
            }
            let help = refusal.map_or(access_help(level), write_refusal_help);
            let response = response.on_hover_text(help);
            // Choosing what already applies withdraws the pending request.
            if theme::clicked_once(&response) && (!selected || is_pending) {
                chosen = Some(level);
            }
        }
    });
    chosen
}
