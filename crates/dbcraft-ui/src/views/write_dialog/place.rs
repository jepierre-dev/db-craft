//! Which connection a question is about: the same for a change and for a permission.

use dbcraft_core::EngineKind;
use egui::text::TextWrapping;
use egui::{vec2, Align, Label, Layout, RichText, Sense, Ui};

use super::text::{font, layout, wrapped};
use crate::state::write_shown::{ShownConnection, ShownText};
use crate::theme::Palette;

const LABEL_WIDTH: f32 = 78.0;
/// With less than this left in a row, a group goes to the next one.
const MIN_GROUP: f32 = 120.0;

pub fn target(ui: &mut Ui, p: &Palette, engine: EngineKind, shown: &ShownConnection) {
    fact(ui, p, "Conexión", |ui| {
        wrapped(ui, p, &shown.name);
        ui.label(RichText::new(format!("· {engine}")).color(p.text_secondary));
        if let Some(group) = &shown.group {
            in_group(ui, p, group);
        }
    });
    for (name, value) in &shown.place {
        fact(ui, p, name, |ui| wrapped(ui, p, value));
    }
    fact(ui, p, "Entorno", |ui| {
        if let Some(color) = Palette::env_tag_color(Some(&shown.environment.text)) {
            // As tall as the name, or it would be above its middle.
            let size = vec2(8.0, ui.fonts_mut(|f| f.row_height(&font())));
            let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
            ui.painter().circle_filled(rect.center(), 3.4, color);
        }
        wrapped(ui, p, &shown.environment);
    });
}

pub(super) fn fact(ui: &mut Ui, p: &Palette, name: &str, value: impl FnOnce(&mut Ui)) {
    ui.horizontal_top(|ui| {
        ui.spacing_mut().interact_size.y = 0.0;
        let size = vec2(LABEL_WIDTH, 0.0);
        ui.allocate_ui_with_layout(size, Layout::left_to_right(Align::Min), |ui| {
            ui.set_min_width(LABEL_WIDTH);
            ui.label(RichText::new(name).color(p.text_secondary));
        });
        ui.vertical(|ui| ui.horizontal_wrapped(value));
    });
}

/// In a row of wrapped things. It takes one line at most, so that however long it is the buttons
/// stay in their place, and it is whole under the pointer.
pub(super) fn in_group(ui: &mut Ui, p: &Palette, group: &ShownText) {
    ui.label(RichText::new("· grupo").color(p.text_secondary));
    if ui.available_size_before_wrap().x < MIN_GROUP {
        ui.end_row();
    }
    let width = ui.available_size_before_wrap().x;
    let galley = layout(ui, p, group, TextWrapping::truncate_at_width(width));
    // A label that is cut shows all of it.
    ui.add(Label::new(galley).selectable(false));
}
