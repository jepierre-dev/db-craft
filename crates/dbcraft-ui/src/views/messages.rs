use egui::{CornerRadius, Margin, RichText, Stroke};

use crate::theme::Palette;

pub fn render_messages_panel(messages: &[String], ui: &mut egui::Ui, p: &Palette) {
    egui::Frame::new()
        .fill(p.bg_input)
        .stroke(Stroke::new(1.0_f32, p.border))
        .corner_radius(CornerRadius::same(6))
        .inner_margin(Margin::same(10))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            egui::ScrollArea::vertical()
                .id_salt("messages_scroll")
                .stick_to_bottom(true)
                .show(ui, |ui| {
                    if messages.is_empty() {
                        ui.label(RichText::new("Sin mensajes.").color(p.text_muted).small());
                        return;
                    }
                    for msg in messages {
                        let color = if msg.contains("Error") || msg.contains("error") {
                            p.danger
                        } else if msg.contains("Aviso") {
                            p.warning
                        } else if msg.contains("Conectado") || msg.contains("OK") {
                            p.success
                        } else {
                            p.text_secondary
                        };
                        ui.label(RichText::new(msg).color(color).monospace().small());
                    }
                });
        });
}
