mod brand;
pub mod fonts;
pub mod icons;
mod named;
pub mod palette;
pub mod sql_highlight;
mod widgets;

pub use brand::paint_brand_logo;
pub use icons::Icon;
pub use named::{with_name, NamedButton};
pub use palette::{Palette, ThemeMode};
pub use widgets::*;

use egui::epaint::Shadow;
use egui::{Color32, CornerRadius, FontFamily, FontId, Margin, Stroke, TextStyle, Vec2};

/// Soft elevated shadow for floating modals & popups.
pub fn modal_shadow(mode: ThemeMode) -> Shadow {
    Shadow {
        offset: [0, 8],
        blur: 24,
        spread: 2,
        color: Color32::from_black_alpha(if mode.is_dark() { 125 } else { 45 }),
    }
}

/// Standard floating modal frame (10px radius, 1px border, 18px inner margin, soft shadow).
pub fn modal_frame(p: &Palette, mode: ThemeMode) -> egui::Frame {
    egui::Frame::new()
        .fill(p.bg_panel)
        .stroke(Stroke::new(1.0_f32, p.border))
        .corner_radius(CornerRadius::same(10))
        .inner_margin(Margin::same(18))
        .shadow(modal_shadow(mode))
}

/// Applies DB Craft's JetBrains New UI design tokens (colors, corners, spacing, typography)
/// to the given `egui::Context`, locking the theme preference so OS theme never mixes in.
pub fn apply_theme(ctx: &egui::Context, mode: ThemeMode) {
    let p = Palette::for_mode(mode);

    let (egui_theme, pref, mut visuals) = match mode {
        ThemeMode::Dark => (
            egui::Theme::Dark,
            egui::ThemePreference::Dark,
            egui::Visuals::dark(),
        ),
        ThemeMode::Light => (
            egui::Theme::Light,
            egui::ThemePreference::Light,
            egui::Visuals::light(),
        ),
    };

    ctx.set_theme(pref);

    visuals.dark_mode = mode.is_dark();
    visuals.override_text_color = Some(p.text_primary);
    visuals.panel_fill = p.bg_panel;
    visuals.window_fill = p.bg_panel;
    visuals.extreme_bg_color = p.bg_input;
    visuals.faint_bg_color = p.row_stripe;
    visuals.code_bg_color = p.bg_elevated;

    visuals.window_corner_radius = CornerRadius::same(10);
    visuals.menu_corner_radius = CornerRadius::same(6);
    visuals.window_stroke = Stroke::new(1.0_f32, p.border);
    visuals.window_shadow = modal_shadow(mode);
    visuals.popup_shadow = modal_shadow(mode);

    visuals.selection.bg_fill = p.bg_selected;
    visuals.selection.stroke = Stroke::new(1.0_f32, p.accent);
    visuals.hyperlink_color = p.accent_fg;
    visuals.warn_fg_color = p.warning;
    visuals.error_fg_color = p.danger;

    let r_sm = CornerRadius::same(6);
    let active_fg = if mode.is_dark() {
        Color32::WHITE
    } else {
        p.text_primary
    };

    visuals.widgets.noninteractive.bg_fill = p.bg_panel;
    visuals.widgets.noninteractive.weak_bg_fill = p.bg_panel;
    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, p.border_subtle);
    visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0_f32, p.text_secondary);
    visuals.widgets.noninteractive.corner_radius = r_sm;

    visuals.widgets.inactive.bg_fill = p.bg_elevated;
    visuals.widgets.inactive.weak_bg_fill = p.bg_elevated;
    visuals.widgets.inactive.bg_stroke = Stroke::new(1.0_f32, p.border);
    visuals.widgets.inactive.fg_stroke = Stroke::new(1.0_f32, p.text_primary);
    visuals.widgets.inactive.corner_radius = r_sm;

    visuals.widgets.hovered.bg_fill = p.bg_hover;
    visuals.widgets.hovered.weak_bg_fill = p.bg_hover;
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.0_f32, p.accent_hover);
    visuals.widgets.hovered.fg_stroke = Stroke::new(1.0_f32, active_fg);
    visuals.widgets.hovered.corner_radius = r_sm;
    visuals.widgets.hovered.expansion = 0.0;

    visuals.widgets.active.bg_fill = p.bg_active;
    visuals.widgets.active.weak_bg_fill = p.bg_active;
    visuals.widgets.active.bg_stroke = Stroke::new(1.0_f32, p.accent);
    visuals.widgets.active.fg_stroke = Stroke::new(1.0_f32, active_fg);
    visuals.widgets.active.corner_radius = r_sm;
    visuals.widgets.active.expansion = 0.0;

    visuals.widgets.open.bg_fill = p.bg_hover;
    visuals.widgets.open.weak_bg_fill = p.bg_hover;
    visuals.widgets.open.bg_stroke = Stroke::new(1.0_f32, p.accent);
    visuals.widgets.open.fg_stroke = Stroke::new(1.0_f32, active_fg);
    visuals.widgets.open.corner_radius = r_sm;

    let mut style = (*ctx.style_of(egui_theme)).clone();
    style.visuals = visuals;

    style.spacing.item_spacing = Vec2::new(7.0, 5.0);
    style.spacing.button_padding = Vec2::new(9.0, 4.0);
    // As tall as a button with that padding, or combo boxes hang lower than the rest of a row.
    style.spacing.interact_size.y = 24.0;
    style.spacing.window_margin = Margin::same(16);
    style.spacing.menu_margin = Margin::same(6);
    style.spacing.indent = 14.0;
    style.spacing.combo_height = 240.0;
    // Interface labels are not content: selecting them would steal clicks from their row.
    // Errors, messages and DDL opt back in.
    style.interaction.selectable_labels = false;

    style.text_styles.insert(
        TextStyle::Heading,
        FontId::new(14.5, FontFamily::Proportional),
    );
    style
        .text_styles
        .insert(TextStyle::Body, FontId::new(13.0, FontFamily::Proportional));
    style.text_styles.insert(
        TextStyle::Button,
        FontId::new(12.5, FontFamily::Proportional),
    );
    style.text_styles.insert(
        TextStyle::Monospace,
        FontId::new(13.0, FontFamily::Monospace),
    );
    style.text_styles.insert(
        TextStyle::Small,
        FontId::new(11.5, FontFamily::Proportional),
    );

    ctx.set_style_of(egui_theme, style.clone());
    ctx.set_style(style);
}
