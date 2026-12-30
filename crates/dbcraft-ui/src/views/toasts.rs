use std::time::{Duration, Instant};

use egui::{Align2, Area, CornerRadius, Id, Label, Margin, Order, RichText, Stroke};

use crate::app::DbCraftApp;
use crate::state::Level;
use crate::theme::{self, Icon, Palette};

pub fn level_color(level: Level, p: &Palette) -> egui::Color32 {
    match level {
        Level::Info => p.accent_fg,
        Level::Success => p.success,
        Level::Warning => p.warning,
        Level::Error => p.danger,
    }
}

/// Short notifications for things that happen outside the panel the user is looking at. They go
/// over what already takes `below` in that corner.
pub fn render_toasts(app: &mut DbCraftApp, ctx: &egui::Context, below: f32) {
    if app.agent_writes.dialog.is_some() {
        // They would hide part of what the user has to read before approving. They wait.
        app.messages.hold_toasts(Instant::now());
        app.stop_reading_notice();
        return;
    }
    let p = app.palette();
    let shadow = theme::modal_shadow(app.theme_mode);
    // It would cover the buttons of a dialog in a small window. It waits, and is not being read.
    let has_notice = app.updates.notice && !app.dialog_open();
    if !has_notice {
        app.stop_reading_notice();
    }
    let toasts = app.messages.active_toasts(Instant::now()).to_vec();
    let missed = app.messages.missed_toasts();
    if !toasts.is_empty() {
        ctx.request_repaint_after(Duration::from_millis(250));
    } else if !has_notice {
        return;
    }

    let mut dismissed = None;
    let mut agrees = None;
    Area::new(Id::unique("toasts"))
        .order(Order::Foreground)
        .anchor(Align2::RIGHT_BOTTOM, [-14.0, -38.0 - below])
        .show(ctx, |ui| {
            ui.spacing_mut().item_spacing.y = 8.0;
            if missed > 0 {
                let text = match missed {
                    1 => "Hay 1 aviso más en «Mensajes».".to_string(),
                    n => format!("Hay {n} avisos más en «Mensajes»."),
                };
                egui::Frame::new()
                    .fill(p.bg_elevated)
                    .stroke(Stroke::new(1.0_f32, p.border))
                    .corner_radius(CornerRadius::same(8))
                    .inner_margin(Margin::symmetric(12, 8))
                    .shadow(shadow)
                    .show(ui, |ui| {
                        ui.set_width(360.0);
                        ui.label(RichText::new(text).color(p.text_secondary));
                    });
            }
            for toast in toasts {
                let color = level_color(toast.level, &p);
                card(&p, color).shadow(shadow).show(ui, |ui| {
                    ui.horizontal_top(|ui| {
                        ui.set_width(360.0);
                        theme::status_dot(ui, color, true);
                        ui.vertical(|ui| {
                            ui.set_width(306.0);
                            let text = RichText::new(&toast.text).color(p.text_primary);
                            ui.add(Label::new(text).wrap().selectable(true));
                        });
                        if theme::icon_button(
                            ui,
                            &p,
                            Icon::Close,
                            p.text_secondary,
                            "Descartar aviso",
                            true,
                        )
                        .clicked()
                        {
                            dismissed = Some(toast.id);
                        }
                    });
                });
            }
            if has_notice {
                // As in a dialog, for its buttons to stand out.
                let frame = card(&p, p.border).fill(p.bg_panel).shadow(shadow);
                agrees = frame.show(ui, |ui| update_notice(ui, &p)).inner;
            }
        });
    if has_notice {
        app.count_notice_as_read(Instant::now());
    }
    if let Some(agrees) = agrees {
        app.answer_update_notice(agrees);
    }
    if let Some(id) = dismissed {
        app.messages.dismiss(id);
    }
}

fn card(p: &Palette, border: egui::Color32) -> egui::Frame {
    egui::Frame::new()
        .fill(p.bg_elevated)
        .stroke(Stroke::new(1.0_f32, border))
        .corner_radius(CornerRadius::same(8))
        .inner_margin(Margin::symmetric(12, 8))
}

/// Before looking for new versions for the first time. Unlike the rest, it waits for an answer.
fn update_notice(ui: &mut egui::Ui, p: &Palette) -> Option<bool> {
    ui.set_width(360.0);
    let text = "DB Craft buscará versiones nuevas en GitHub una vez al día. GitHub verá tu \
                dirección IP, como cualquier web, y nada más sobre ti ni tus conexiones. Puedes \
                cambiarlo en «Actualizaciones».";
    ui.add(Label::new(RichText::new(text).color(p.text_primary)).wrap());
    ui.add_space(6.0);
    theme::button_row(ui, |ui| {
        let agrees = ui.add(theme::secondary_button(p, "De acuerdo"));
        let refuses = ui.add(theme::secondary_button(p, "No buscar"));
        let refuses = theme::clicked_once(&refuses).then_some(false);
        refuses.or(theme::clicked_once(&agrees).then_some(true))
    })
}
