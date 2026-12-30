use egui::{CornerRadius, Margin, Pos2, Rect, Sense, Stroke, Vec2};

use crate::app::DbCraftApp;
use crate::state::BottomTab;
use crate::theme::{self, icons, Icon, Palette, ThemeMode};

/// JetBrains New UI leftmost 38px Tool Window rail.
pub fn render_tool_stripe(app: &mut DbCraftApp, root: &mut egui::Ui) {
    let p = app.palette();
    let frame = egui::Frame::new()
        .fill(p.bg_panel)
        .inner_margin(Margin::symmetric(4, 8));

    egui::Panel::left("tool_window_stripe")
        .resizable(false)
        .exact_size(38.0)
        .show_separator_line(false)
        .frame(frame)
        .show(root, |ui| {
            // Paint crisp 1px right divider
            let panel_rect = ui.max_rect();
            ui.painter().line_segment(
                [
                    Pos2::new(panel_rect.right(), panel_rect.top() - 8.0),
                    Pos2::new(panel_rect.right(), panel_rect.bottom() + 8.0),
                ],
                Stroke::new(1.0_f32, p.border),
            );

            ui.vertical_centered(|ui| {
                ui.spacing_mut().item_spacing.y = 6.0;

                // Database Explorer toggle
                let explorer = theme::keys(ui.ctx(), "Explorador (Ctrl+B)");
                if stripe_button(
                    ui,
                    &p,
                    Icon::Database,
                    app.explorer_open && !app.agents.open,
                    &explorer,
                )
                .clicked()
                {
                    app.toggle_explorer();
                }

                // Structure panel
                if stripe_button(
                    ui,
                    &p,
                    Icon::Structure,
                    app.bottom_tab == BottomTab::Structure,
                    "Estructura / DDL",
                )
                .clicked()
                {
                    app.bottom_tab = BottomTab::Structure;
                    app.show_consoles();
                }

                // Query History panel
                if stripe_button(
                    ui,
                    &p,
                    Icon::History,
                    app.bottom_tab == BottomTab::History,
                    "Historial SQL",
                )
                .clicked()
                {
                    app.bottom_tab = BottomTab::History;
                    app.show_consoles();
                }

                // What AI agents may do, in place of the explorer
                let active = app.agents.open;
                if stripe_button(ui, &p, Icon::Agent, active, "Agentes de IA").clicked() {
                    app.toggle_agents();
                }
            });

            // Bottom anchored theme toggle
            ui.with_layout(egui::Layout::bottom_up(egui::Align::Center), |ui| {
                let (icon, tip) = match app.theme_mode {
                    ThemeMode::Dark => (Icon::Sun, "Cambiar a tema claro"),
                    ThemeMode::Light => (Icon::Moon, "Cambiar a tema oscuro"),
                };
                let color = p.text_secondary;
                if theme::icon_switch(ui, &p, "tema", (icon, color), tip).clicked() {
                    app.toggle_theme(ui.ctx());
                }

                ui.spacing_mut().item_spacing.y = 6.0;
                let has_news = app.updates.has_news();
                let tip = if has_news {
                    "Actualizaciones: hay una versión nueva"
                } else {
                    "Buscar actualizaciones"
                };
                let button = stripe_button(ui, &p, Icon::Update, false, tip);
                if has_news {
                    let center = button.rect.right_top() + Vec2::new(-6.0, 6.0);
                    ui.painter().circle_filled(center, 3.5, p.accent_fg);
                }
                if button.clicked() {
                    app.open_updates();
                }
            });
        });
}

fn stripe_button(
    ui: &mut egui::Ui,
    p: &Palette,
    icon: Icon,
    active: bool,
    tooltip: &str,
) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(28.0), Sense::click());

    if ui.is_rect_visible(rect) {
        if active {
            ui.painter()
                .rect_filled(rect, CornerRadius::same(6), p.bg_selected);
            // Active left accent indicator bar
            let bar = Rect::from_min_max(
                Pos2::new(rect.left() - 4.0, rect.top() + 5.0),
                Pos2::new(rect.left() - 1.5, rect.bottom() - 5.0),
            );
            ui.painter()
                .rect_filled(bar, CornerRadius::same(2), p.accent);
        } else if response.hovered() {
            ui.painter()
                .rect_filled(rect, CornerRadius::same(6), p.bg_hover);
        }

        let icon_rect = Rect::from_center_size(rect.center(), Vec2::splat(16.0));
        let tint = if active {
            p.accent_fg
        } else if response.hovered() {
            p.text_primary
        } else {
            p.text_secondary
        };
        icons::paint_icon(ui.painter(), icon_rect, icon, tint);
    }

    theme::as_button(ui, p, &response, true, tooltip);
    response.on_hover_text(tooltip)
}
