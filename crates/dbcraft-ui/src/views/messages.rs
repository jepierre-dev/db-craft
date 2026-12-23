use egui::{Label, RichText};

use crate::app::DbCraftApp;
use crate::theme;
use crate::views::toasts::level_color;

pub fn render_messages_panel(app: &mut DbCraftApp, ui: &mut egui::Ui) {
    let p = app.palette();
    if app.messages.entries().is_empty() {
        ui.label(
            RichText::new("Aquí aparece lo que va ocurriendo en la sesión.").color(p.text_muted),
        );
        return;
    }

    let mut clear = false;
    ui.horizontal(|ui| {
        if ui.add(theme::secondary_button(&p, "Copiar todo")).clicked() {
            let lines: Vec<String> = app
                .messages
                .entries()
                .iter()
                .map(|m| format!("{} {}", m.at.format("%H:%M:%S"), m.text))
                .collect();
            ui.ctx().copy_text(lines.join("\n"));
        }
        clear = ui.add(theme::secondary_button(&p, "Limpiar")).clicked();
    });
    ui.add_space(6.0);

    egui::ScrollArea::vertical()
        .id_salt("messages_scroll")
        .auto_shrink([false, false])
        .stick_to_bottom(true)
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 4.0;
            for message in app.messages.entries() {
                ui.horizontal_top(|ui| {
                    let time = message.at.format("%H:%M:%S").to_string();
                    ui.label(RichText::new(time).color(p.text_muted).monospace());
                    theme::status_dot(ui, level_color(message.level, &p), true);
                    let text = RichText::new(&message.text)
                        .color(p.text_primary)
                        .monospace();
                    ui.add(Label::new(text).wrap().selectable(true));
                });
            }
        });
    if clear {
        app.messages.clear();
    }
}
