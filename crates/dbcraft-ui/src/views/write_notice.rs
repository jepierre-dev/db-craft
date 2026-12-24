use std::time::Duration;

use egui::UserAttentionType;
use egui::{Align2, Area, CornerRadius, Id, Margin, Order, RichText, Stroke, ViewportCommand};

use crate::app::DbCraftApp;
use crate::state::write_shown::shown_line;
use crate::theme;
use crate::views::write_dialog::{countdown, single_line};

const WIDTH: f32 = 360.0;

/// Says that an agent wants to change something, without taking the keyboard from anybody: the
/// question only opens when the user asks for it. Returns the height that it takes.
pub fn render_write_notice(app: &mut DbCraftApp, ctx: &egui::Context) -> f32 {
    app.agent_writes.forget_expired();
    if app.agent_writes.take_call_for_attention() && !ctx.input(|i| i.focused) {
        let command = ViewportCommand::RequestUserAttention(UserAttentionType::Informational);
        ctx.send_viewport_cmd(command);
    }
    let p = app.palette();
    let Some(proposal) = app.agent_writes.next() else {
        return 0.0;
    };
    if app.agent_writes.dialog.is_some() {
        return 0.0;
    }
    ctx.request_repaint_after(Duration::from_millis(500));

    let others = app.agent_writes.waiting() - 1;
    let mut review = false;
    // Under any dialog, which hides it and keeps its button out of reach.
    let area = Area::new(Id::new("write_notice"))
        .order(Order::Middle)
        .anchor(Align2::RIGHT_BOTTOM, [-14.0, -38.0])
        .show(ctx, |ui| {
            egui::Frame::new()
                .fill(p.bg_elevated)
                .stroke(Stroke::new(1.0_f32, p.warning))
                .corner_radius(CornerRadius::same(8))
                .inner_margin(Margin::symmetric(12, 10))
                .shadow(theme::modal_shadow(app.theme_mode))
                .show(ui, |ui| {
                    ui.set_width(WIDTH);
                    let title = "Un agente quiere cambiar datos";
                    ui.label(RichText::new(title).color(p.text_primary).strong());
                    let name = &proposal.target().name;
                    single_line(ui, &p, WIDTH, |can_draw| shown_line(name, can_draw));
                    ui.horizontal(|ui| {
                        let mut text = format!("Caduca en {}", countdown(proposal.time_left()));
                        match others {
                            0 => {}
                            1 => text.push_str(" · espera otro más"),
                            n => text.push_str(&format!(" · esperan otros {n}")),
                        }
                        ui.label(RichText::new(text).color(p.text_secondary).small());
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            let button = ui.add(theme::primary_button(&p, "Revisar"));
                            review = theme::clicked_once(&button);
                        });
                    });
                });
        });
    if review {
        app.agent_writes.review();
    }
    area.response.rect.height() + 8.0
}
