pub mod fonts;
pub mod icons;
pub mod palette;
pub mod sql_highlight;

pub use icons::Icon;
pub use palette::{Palette, ThemeMode};

use egui::epaint::Shadow;
use egui::{
    Color32, CornerRadius, FontFamily, FontId, Margin, Pos2, Rect, RichText, Sense, Stroke,
    TextStyle, Vec2,
};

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
    visuals.hyperlink_color = p.accent;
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
    style.spacing.window_margin = Margin::same(16);
    style.spacing.menu_margin = Margin::same(6);
    style.spacing.indent = 14.0;
    style.spacing.combo_height = 240.0;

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

/// Transparent 26x26 ghost icon button (ExpUI style: no border box at rest, smooth hover fill).
pub fn icon_button(
    ui: &mut egui::Ui,
    p: &Palette,
    icon: Icon,
    color: Color32,
    tooltip: &str,
    enabled: bool,
) -> egui::Response {
    let sense = if enabled {
        Sense::click()
    } else {
        Sense::hover()
    };
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(26.0), sense);

    if ui.is_rect_visible(rect) {
        if enabled && response.is_pointer_button_down_on() {
            ui.painter()
                .rect_filled(rect, CornerRadius::same(6), p.bg_selected);
        } else if enabled && response.hovered() {
            ui.painter()
                .rect_filled(rect, CornerRadius::same(6), p.bg_hover);
        }

        let icon_rect = Rect::from_center_size(rect.center(), Vec2::splat(15.0));
        let tint = if enabled { color } else { p.text_muted };
        icons::paint_icon(ui.painter(), icon_rect, icon, tint);
    }

    response.on_hover_text(tooltip)
}

/// Transparent ghost button with optional leading vector icon (no heavy gray box at rest).
pub fn ghost_button(
    ui: &mut egui::Ui,
    p: &Palette,
    label: &str,
    icon: Option<(Icon, Color32)>,
    enabled: bool,
) -> egui::Response {
    let text_color = if enabled {
        p.text_primary
    } else {
        p.text_muted
    };
    let galley =
        ui.painter()
            .layout_no_wrap(label.to_owned(), FontId::proportional(12.5), text_color);

    let icon_space = if icon.is_some() { 18.0 } else { 0.0 };
    let desired = Vec2::new(galley.size().x + icon_space + 14.0, 26.0);
    let sense = if enabled {
        Sense::click()
    } else {
        Sense::hover()
    };
    let (rect, response) = ui.allocate_exact_size(desired, sense);

    if ui.is_rect_visible(rect) {
        if enabled && response.is_pointer_button_down_on() {
            ui.painter()
                .rect_filled(rect, CornerRadius::same(6), p.bg_selected);
        } else if enabled && response.hovered() {
            ui.painter()
                .rect_filled(rect, CornerRadius::same(6), p.bg_hover);
        }

        let mut x = rect.left() + 7.0;
        if let Some((ic, col)) = icon {
            let ic_rect =
                Rect::from_center_size(Pos2::new(x + 7.0, rect.center().y), Vec2::splat(14.0));
            let tint = if enabled { col } else { p.text_muted };
            icons::paint_icon(ui.painter(), ic_rect, ic, tint);
            x += 18.0;
        }

        let text_pos = Pos2::new(x, rect.center().y - galley.size().y * 0.5);
        ui.painter().galley(text_pos, galley, text_color);
    }

    response
}

/// Renders a compact rounded pill badge.
pub fn pill_badge(
    ui: &mut egui::Ui,
    text: impl Into<String>,
    fg: Color32,
    bg: Color32,
    border: Option<Color32>,
) {
    let mut frame = egui::Frame::new()
        .fill(bg)
        .corner_radius(CornerRadius::same(10))
        .inner_margin(Margin::symmetric(8, 2));
    if let Some(b) = border {
        frame = frame.stroke(Stroke::new(1.0_f32, b));
    }
    frame.show(ui, |ui| {
        ui.label(RichText::new(text.into()).color(fg).small().strong());
    });
}

/// Renders a compact square-ish tag (used for engine labels `PG`, `SQLite`, `PK`, `DEL`, shortcuts).
pub fn compact_tag(ui: &mut egui::Ui, text: &str, fg: Color32, bg: Color32) {
    egui::Frame::new()
        .fill(bg)
        .corner_radius(CornerRadius::same(4))
        .inner_margin(Margin::symmetric(5, 1))
        .show(ui, |ui| {
            ui.label(
                RichText::new(text)
                    .color(fg)
                    .monospace()
                    .size(10.5)
                    .strong(),
            );
        });
}

/// Primary JetBrains Blue accent button (e.g. Save & Connect, Apply Changes).
pub fn primary_button<'a>(p: &Palette, label: &'a str) -> egui::Button<'a> {
    egui::Button::new(RichText::new(label).color(p.accent_text).strong())
        .fill(p.accent)
        .stroke(Stroke::new(1.0_f32, p.accent))
        .corner_radius(CornerRadius::same(6))
}

/// Secondary subtle button (e.g. Test Connection, Copy SQL).
pub fn secondary_button<'a>(p: &Palette, label: &'a str) -> egui::Button<'a> {
    egui::Button::new(RichText::new(label).color(p.text_primary))
        .fill(p.bg_elevated)
        .stroke(Stroke::new(1.0_f32, p.border))
        .corner_radius(CornerRadius::same(6))
}

/// Soft destructive button (e.g. Discard draft).
pub fn danger_button<'a>(p: &Palette, label: &'a str, active: bool) -> egui::Button<'a> {
    if active {
        egui::Button::new(RichText::new(label).color(p.danger).strong())
            .fill(p.danger_bg)
            .stroke(Stroke::new(1.0_f32, p.danger_border))
            .corner_radius(CornerRadius::same(6))
    } else {
        egui::Button::new(RichText::new(label).color(p.text_muted))
            .fill(p.bg_elevated)
            .stroke(Stroke::new(1.0_f32, p.border_subtle))
            .corner_radius(CornerRadius::same(6))
    }
}

/// Flat JetBrains New UI tab with a crisp 2px bottom accent underline when active.
/// Returns `(clicked, close_clicked)`.
pub fn underline_tab(
    ui: &mut egui::Ui,
    label: &str,
    selected: bool,
    running: bool,
    closable: bool,
    p: &Palette,
) -> (bool, bool) {
    let mut clicked = false;
    let mut close_clicked = false;

    let inner = egui::Frame::new()
        .fill(Color32::TRANSPARENT)
        .inner_margin(Margin::symmetric(10, 5))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 5.0;
                if running {
                    ui.label(RichText::new("●").color(p.success).size(8.5));
                }
                let text_color = if selected {
                    p.text_primary
                } else {
                    p.text_secondary
                };
                let rt = if selected {
                    RichText::new(label).color(text_color).strong()
                } else {
                    RichText::new(label).color(text_color)
                };
                let btn = ui.add(egui::Button::new(rt).frame(false));
                if btn.clicked() {
                    clicked = true;
                }
                if closable {
                    let (x_rect, x_resp) =
                        ui.allocate_exact_size(Vec2::splat(16.0), Sense::click());
                    if ui.is_rect_visible(x_rect) {
                        if x_resp.hovered() {
                            ui.painter()
                                .rect_filled(x_rect, CornerRadius::same(4), p.bg_hover);
                        }
                        let ic_rect = Rect::from_center_size(x_rect.center(), Vec2::splat(10.0));
                        icons::paint_icon(
                            ui.painter(),
                            ic_rect,
                            Icon::Close,
                            if x_resp.hovered() {
                                p.text_primary
                            } else {
                                p.text_muted
                            },
                        );
                    }
                    if x_resp.on_hover_text("Cerrar pestaña").clicked() {
                        close_clicked = true;
                    }
                }
            });
        });

    let rect = inner.response.rect;
    if selected {
        let y = rect.bottom() - 1.0;
        ui.painter().line_segment(
            [
                Pos2::new(rect.left() + 4.0, y),
                Pos2::new(rect.right() - 4.0, y),
            ],
            Stroke::new(2.0_f32, p.accent),
        );
    } else if inner.response.hovered() {
        let y = rect.bottom() - 1.0;
        ui.painter().line_segment(
            [
                Pos2::new(rect.left() + 4.0, y),
                Pos2::new(rect.right() - 4.0, y),
            ],
            Stroke::new(1.0_f32, p.border),
        );
    }

    (clicked, close_clicked)
}

/// Framed feedback banner for errors, success messages, or empty states.
pub fn status_banner(ui: &mut egui::Ui, text: &str, fg: Color32, bg: Color32, border: Color32) {
    egui::Frame::new()
        .fill(bg)
        .stroke(Stroke::new(1.0_f32, border))
        .corner_radius(CornerRadius::same(6))
        .inner_margin(Margin::symmetric(12, 8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(RichText::new(text).color(fg));
        });
}

/// Paints the DB Craft geometric brand logo (DataGrip-inspired silhouette in Rust-Orange,
/// Warm Amber, Cobalt Blue, and Vivid Cyan with a matte dark core, "DC" monogram, and bottom bar).
pub fn paint_brand_logo(ui: &mut egui::Ui, size: f32) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(size), Sense::hover());
    let painter = ui.painter();
    let radius = (size * 0.22).round().max(4.0) as u8;

    let orange = Color32::from_rgb(0xFF, 0x6B, 0x2B);
    let amber = Color32::from_rgb(0xFF, 0xB0, 0x20);
    let cyan = Color32::from_rgb(0x0E, 0xA5, 0xE9);
    let cobalt = Color32::from_rgb(0x25, 0x63, 0xEB);
    let core = Color32::from_rgb(0x0D, 0x10, 0x17);

    // Base vibrant tile
    painter.rect_filled(rect, CornerRadius::same(radius), amber);

    // Clipped facet accents (top-left orange, top-right cyan, bottom-left cobalt, bottom-right orange)
    let p_clipped = painter.with_clip_rect(rect);
    let l = rect.left();
    let r = rect.right();
    let t = rect.top();
    let b = rect.bottom();
    let w = rect.width();
    let h = rect.height();

    p_clipped.add(egui::Shape::convex_polygon(
        vec![
            Pos2::new(l, t),
            Pos2::new(l + w * 0.56, t),
            Pos2::new(l + w * 0.22, b),
            Pos2::new(l, b),
        ],
        orange,
        Stroke::NONE,
    ));
    p_clipped.add(egui::Shape::convex_polygon(
        vec![
            Pos2::new(l + w * 0.52, t),
            Pos2::new(r, t),
            Pos2::new(r, t + h * 0.58),
            Pos2::new(l + w * 0.45, t + h * 0.45),
        ],
        cyan,
        Stroke::NONE,
    ));
    p_clipped.add(egui::Shape::convex_polygon(
        vec![
            Pos2::new(l, t + h * 0.52),
            Pos2::new(l + w * 0.48, t + h * 0.55),
            Pos2::new(l + w * 0.35, b),
            Pos2::new(l, b),
        ],
        cobalt,
        Stroke::NONE,
    ));

    // Matte dark inner core
    let inset = size * 0.16;
    let core_rect = rect.shrink(inset);
    let core_radius = (size * 0.08).round().max(2.0) as u8;
    painter.rect_filled(core_rect, CornerRadius::same(core_radius), core);

    // Crisp white "DC" monogram
    let font_size = (size * 0.34).max(8.5);
    painter.text(
        Pos2::new(
            core_rect.left() + core_rect.width() * 0.11,
            core_rect.top() + core_rect.height() * 0.08,
        ),
        egui::Align2::LEFT_TOP,
        "DC",
        FontId::proportional(font_size),
        Color32::WHITE,
    );

    // Signature white bottom-left bar
    let bar_h = (size * 0.075).max(1.5);
    let bar_rect = egui::Rect::from_min_size(
        Pos2::new(
            core_rect.left() + core_rect.width() * 0.13,
            core_rect.bottom() - core_rect.height() * 0.20 - bar_h * 0.5,
        ),
        Vec2::new(core_rect.width() * 0.44, bar_h),
    );
    painter.rect_filled(bar_rect, CornerRadius::same(1), Color32::WHITE);
}
