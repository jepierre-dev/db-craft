use dbcraft_core::EngineKind;
use egui::{Color32, CornerRadius, FontId, Margin, Pos2, Rect, RichText, Sense, Stroke, Vec2};

use crate::app::DbCraftApp;
use crate::theme::{self, icons, Icon, Palette};
use crate::views::{database_label, engine_tag};

/// Integrated 38px frameless JetBrains New UI Titlebar + Main Header Bar.
/// Supports window drag, double-click maximize/restore, and custom vector window controls.
pub fn render_top_bar(app: &mut DbCraftApp, root: &mut egui::Ui) {
    let ctx = &root.ctx().clone();
    let p = app.palette();
    let frame = egui::Frame::new().fill(p.bg_panel).inner_margin(Margin {
        left: 10,
        right: 0,
        top: 0,
        bottom: 0,
    });

    egui::Panel::top("top_toolbar")
        .exact_size(38.0)
        .show_separator_line(false)
        .frame(frame)
        .show(root, |ui| {
            let full_rect = ui.max_rect();

            // Background drag / double-click maximize interaction on empty titlebar space
            let drag_resp = ui.interact(
                full_rect,
                egui::Id::unique("custom_titlebar_drag"),
                Sense::click_and_drag(),
            );
            if drag_resp.drag_started_by(egui::PointerButton::Primary) {
                ctx.send_viewport_cmd(egui::ViewportCommand::StartDrag);
            }
            if drag_resp.double_clicked() {
                let is_max = ctx.input(|i| i.viewport().maximized.unwrap_or(false));
                ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(!is_max));
            }

            // Crisp 1px bottom hairline divider
            ui.painter().line_segment(
                [
                    Pos2::new(full_rect.left() - 10.0, full_rect.bottom()),
                    Pos2::new(full_rect.right(), full_rect.bottom()),
                ],
                Stroke::new(1.0_f32, p.border),
            );

            ui.horizontal_centered(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;

                if brand(ui, &p).clicked() {
                    app.open_about();
                }

                ui.separator();

                // Active Connection Pill (with environment color strip) + Ghost Disconnect
                let mut disconnect = false;
                let mut cancel = false;
                if let Some(active) = &app.active_connection {
                    let cfg = &active.config;
                    // Whatever the name or path, search and window buttons keep their place.
                    let max_text = ((ui.available_width() - 490.0) * 0.5).clamp(50.0, 220.0);
                    let env_color = Palette::env_tag_color(cfg.color_tag.as_deref());
                    let pill_resp = egui::Frame::new()
                        .fill(p.bg_elevated)
                        .stroke(Stroke::new(1.0_f32, env_color.unwrap_or(p.border)))
                        .corner_radius(CornerRadius::same(6))
                        .inner_margin(Margin::symmetric(8, 3))
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 6.0;
                                let (dot_r, _) =
                                    ui.allocate_exact_size(Vec2::splat(8.0), Sense::hover());
                                let center = dot_r.center();
                                if active.lost {
                                    let stroke = Stroke::new(1.3_f32, p.warning);
                                    ui.painter().circle_stroke(center, 3.0, stroke);
                                } else {
                                    let color = env_color.unwrap_or(p.success);
                                    ui.painter().circle_filled(center, 3.2, color);
                                }

                                let (tag, fg, bg) = engine_tag(cfg.engine, &p);
                                theme::compact_tag(ui, tag, fg, bg);

                                theme::elided_label(
                                    ui,
                                    &cfg.name,
                                    FontId::proportional(12.5),
                                    p.text_primary,
                                    max_text,
                                );
                                let database = database_label(active);
                                if !database.is_empty() {
                                    ui.label(RichText::new("/").color(p.text_muted).small());
                                    theme::elided_label(
                                        ui,
                                        database,
                                        FontId::monospace(11.5),
                                        p.text_secondary,
                                        max_text,
                                    )
                                    .on_hover_text(&active.info.database);
                                }
                            });
                        })
                        .response;

                    if let Some(ec) = env_color {
                        let r = pill_resp.rect;
                        ui.painter().line_segment(
                            [
                                Pos2::new(r.left() + 6.0, r.bottom()),
                                Pos2::new(r.right() - 6.0, r.bottom()),
                            ],
                            Stroke::new(2.0_f32, ec),
                        );
                    }

                    disconnect = theme::icon_button(
                        ui,
                        &p,
                        Icon::Disconnect,
                        p.text_secondary,
                        "Desconectar",
                        true,
                    )
                    .clicked();
                } else if let Some(connecting) = &app.connecting {
                    ui.spinner();
                    let text = connecting.text();
                    let font = FontId::proportional(12.0);
                    theme::elided_label(ui, &text, font, p.text_secondary, 260.0);
                    let tip = "Cancelar la conexión";
                    cancel = theme::icon_button(ui, &p, Icon::Close, p.text_secondary, tip, true)
                        .clicked();
                } else {
                    ui.label(RichText::new("Sin conexión").color(p.text_muted).small());
                }
                if disconnect {
                    app.request_disconnect();
                }
                if cancel {
                    app.cancel_connecting();
                }

                // Right: Window Controls (─, □, ×) + '+' + Search Everywhere Pill
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 0.0;

                    // Close button (Windows-style red #C42B1C on hover)
                    if window_control_btn(ui, &p, WindowControl::Close, "Cerrar").clicked() {
                        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                    }

                    // Maximize / Restore button
                    let is_max = ctx.input(|i| i.viewport().maximized.unwrap_or(false));
                    let max_tip = if is_max { "Restaurar" } else { "Maximizar" };
                    if window_control_btn(
                        ui,
                        &p,
                        if is_max {
                            WindowControl::Restore
                        } else {
                            WindowControl::Maximize
                        },
                        max_tip,
                    )
                    .clicked()
                    {
                        ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(!is_max));
                    }

                    // Minimize button
                    if window_control_btn(ui, &p, WindowControl::Minimize, "Minimizar").clicked() {
                        ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(true));
                    }

                    ui.add_space(8.0);
                    ui.separator();
                    ui.add_space(6.0);

                    // New connection ghost '+' button
                    if theme::icon_button(
                        ui,
                        &p,
                        Icon::Plus,
                        p.text_primary,
                        "Nueva conexión",
                        true,
                    )
                    .clicked()
                    {
                        app.conn_form.open_new(EngineKind::Postgres);
                    }

                    ui.add_space(6.0);

                    // Sleek Search Everywhere pill (210px)
                    let pill_size = Vec2::new(210.0, 26.0);
                    let (pill_rect, pill_resp) = ui.allocate_exact_size(pill_size, Sense::click());
                    if ui.is_rect_visible(pill_rect) {
                        let fill = if pill_resp.hovered() {
                            p.bg_hover
                        } else if app.theme_mode.is_dark() {
                            Color32::from_rgb(38, 40, 46)
                        } else {
                            p.bg_input
                        };
                        ui.painter()
                            .rect_filled(pill_rect, CornerRadius::same(6), fill);
                        ui.painter().rect_stroke(
                            pill_rect,
                            CornerRadius::same(6),
                            Stroke::new(
                                1.0_f32,
                                if pill_resp.hovered() {
                                    p.accent
                                } else {
                                    p.border
                                },
                            ),
                            egui::StrokeKind::Inside,
                        );

                        let ic_rect = Rect::from_center_size(
                            Pos2::new(pill_rect.left() + 14.0, pill_rect.center().y),
                            Vec2::splat(13.0),
                        );
                        icons::paint_icon(ui.painter(), ic_rect, Icon::Search, p.text_muted);

                        ui.painter().text(
                            Pos2::new(pill_rect.left() + 26.0, pill_rect.center().y),
                            egui::Align2::LEFT_CENTER,
                            "Buscar en todo...",
                            egui::FontId::proportional(12.0),
                            p.text_secondary,
                        );

                        let kc_rect = Rect::from_min_max(
                            Pos2::new(pill_rect.right() - 48.0, pill_rect.top() + 4.0),
                            Pos2::new(pill_rect.right() - 6.0, pill_rect.bottom() - 4.0),
                        );
                        ui.painter()
                            .rect_filled(kc_rect, CornerRadius::same(4), p.bg_elevated);
                        ui.painter().text(
                            kc_rect.center(),
                            egui::Align2::CENTER_CENTER,
                            theme::keys(ui.ctx(), "Ctrl+K"),
                            egui::FontId::monospace(10.0),
                            p.text_secondary,
                        );
                    }
                    theme::as_button(ui, &p, &pill_resp, true, "Buscar en todo");
                    if pill_resp
                        .on_hover_text(theme::keys(
                            ui.ctx(),
                            "Buscar tablas, conexiones y acciones (Ctrl+K)",
                        ))
                        .clicked()
                    {
                        app.open_command_palette();
                    }
                });
            });
        });
}

/// Emblem and name, which lead to «Acerca de DB Craft». The window can still be dragged from here.
fn brand(ui: &mut egui::Ui, p: &Palette) -> egui::Response {
    const TIP: &str = "Acerca de DB Craft";
    let background = ui.painter().add(egui::Shape::Noop);
    let content = ui.horizontal(|ui| {
        theme::paint_brand_logo(ui, 24.0);
        let name = RichText::new("DB Craft").color(p.text_primary);
        ui.label(name.size(13.5).strong());
    });
    let rect = content.response.rect.expand2(Vec2::new(4.0, 2.0));
    let response = ui.interact(rect, egui::Id::unique("brand"), Sense::click());
    if response.hovered() {
        let fill = egui::Shape::rect_filled(rect, CornerRadius::same(6), p.bg_hover);
        ui.painter().set(background, fill);
    }
    theme::as_button(ui, p, &response, true, TIP);
    response.on_hover_text(TIP)
}

enum WindowControl {
    Minimize,
    Maximize,
    Restore,
    Close,
}

fn window_control_btn(
    ui: &mut egui::Ui,
    p: &Palette,
    kind: WindowControl,
    tooltip: &str,
) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(42.0, 38.0), Sense::click());
    if ui.is_rect_visible(rect) {
        let hovered = resp.hovered();
        let bg = if hovered {
            match kind {
                WindowControl::Close => Color32::from_rgb(196, 43, 28), // #C42B1C
                _ => p.bg_hover,
            }
        } else {
            Color32::TRANSPARENT
        };
        if bg != Color32::TRANSPARENT {
            ui.painter().rect_filled(rect, CornerRadius::ZERO, bg);
        }

        let fg = if hovered && matches!(kind, WindowControl::Close) {
            Color32::WHITE
        } else if hovered {
            p.text_primary
        } else {
            p.text_secondary
        };

        let c = rect.center();
        let stroke = Stroke::new(1.25_f32, fg);
        match kind {
            WindowControl::Minimize => {
                ui.painter().line_segment(
                    [Pos2::new(c.x - 5.5, c.y), Pos2::new(c.x + 5.5, c.y)],
                    stroke,
                );
            }
            WindowControl::Maximize => {
                let r = Rect::from_center_size(c, Vec2::splat(9.5));
                ui.painter().rect_stroke(
                    r,
                    CornerRadius::same(1),
                    stroke,
                    egui::StrokeKind::Inside,
                );
            }
            WindowControl::Restore => {
                let back =
                    Rect::from_center_size(Pos2::new(c.x + 1.5, c.y - 1.5), Vec2::splat(8.0));
                let front =
                    Rect::from_center_size(Pos2::new(c.x - 1.5, c.y + 1.5), Vec2::splat(8.0));
                ui.painter().rect_stroke(
                    back,
                    CornerRadius::same(1),
                    stroke,
                    egui::StrokeKind::Inside,
                );
                ui.painter()
                    .rect_filled(front, CornerRadius::same(1), p.bg_panel);
                ui.painter().rect_stroke(
                    front,
                    CornerRadius::same(1),
                    stroke,
                    egui::StrokeKind::Inside,
                );
            }
            WindowControl::Close => {
                let d = 4.8;
                ui.painter().line_segment(
                    [Pos2::new(c.x - d, c.y - d), Pos2::new(c.x + d, c.y + d)],
                    stroke,
                );
                ui.painter().line_segment(
                    [Pos2::new(c.x + d, c.y - d), Pos2::new(c.x - d, c.y + d)],
                    stroke,
                );
            }
        }
    }
    theme::as_button(ui, p, &resp, true, tooltip);
    resp.on_hover_text(tooltip)
}
