use std::sync::Arc;

use egui::text::{LayoutJob, TextWrapping};
use egui::{
    Color32, CornerRadius, FontId, Galley, Label, Margin, Pos2, Rect, RichText, Role, Sense,
    Stroke, Vec2, WidgetInfo,
};

use crate::theme::{icons, with_name, Icon, NamedButton, Palette};

/// Side of an icon button, and so the minimum height of the rows that hold one.
pub const ICON_BUTTON_SIZE: f32 = 26.0;

/// Color of controls that cannot be used right now.
fn disabled(p: &Palette) -> Color32 {
    p.text_muted.gamma_multiply(0.6)
}

/// Gives a custom-painted control the name screen readers announce and a visible focus ring.
pub fn as_button(ui: &egui::Ui, p: &Palette, response: &egui::Response, enabled: bool, name: &str) {
    response.widget_info(|| WidgetInfo::labeled(Role::Button, enabled, name));
    if response.has_focus() {
        ui.painter().rect_stroke(
            response.rect,
            CornerRadius::same(6),
            Stroke::new(1.5_f32, p.accent_fg),
            egui::StrokeKind::Inside,
        );
    }
}

/// Example text for an empty field, clearly lighter than a real value.
pub fn placeholder(text: &str, p: &Palette) -> RichText {
    RichText::new(text).color(p.text_muted).italics()
}

/// Lays out `text` in a single line, cut with an ellipsis when it exceeds `max_width`.
pub fn elided(
    ui: &egui::Ui,
    text: &str,
    font: FontId,
    color: Color32,
    max_width: f32,
) -> Arc<Galley> {
    let mut job = LayoutJob::simple_singleline(text.to_owned(), font, color);
    job.wrap = TextWrapping::truncate_at_width(max_width.max(0.0));
    ui.fonts_mut(|f| f.layout_job(job))
}

/// Single-line label that never grows past `max_width`; the full text shows on hover.
pub fn elided_label(
    ui: &mut egui::Ui,
    text: &str,
    font: FontId,
    color: Color32,
    max_width: f32,
) -> egui::Response {
    let galley = elided(ui, text, font, color, max_width);
    let is_cut = galley.elided;
    let (rect, response) = ui.allocate_exact_size(galley.size(), Sense::hover());
    ui.painter().galley(rect.min, galley, color);
    if is_cut {
        response.on_hover_text(text)
    } else {
        response
    }
}

/// Small state marker next to a name. Always goes with text: color alone is not enough.
pub fn status_dot(ui: &mut egui::Ui, color: Color32, filled: bool) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(8.0), Sense::hover());
    if filled {
        ui.painter().circle_filled(rect.center(), 3.4, color);
    } else {
        ui.painter()
            .circle_stroke(rect.center(), 3.0, Stroke::new(1.3_f32, color));
    }
}

/// Button that opens a menu, marked with a chevron.
pub fn chevron_menu(
    ui: &mut egui::Ui,
    p: &Palette,
    label: &str,
    content: impl FnOnce(&mut egui::Ui),
) {
    let text = RichText::new(format!("{label}     "))
        .color(p.text_primary)
        .size(12.5);
    let rect = ui.menu_button(text, content).response.rect;
    let icon_rect = Rect::from_center_size(
        Pos2::new(rect.right() - 13.0, rect.center().y + 0.5),
        Vec2::splat(11.0),
    );
    icons::paint_icon(ui.painter(), icon_rect, Icon::ChevronDown, p.text_secondary);
}

/// Full-width clickable row: icon, name and an optional detail on the right. Both texts are cut
/// to fit, so no name or path can ever push the panel wider.
pub fn list_row(
    ui: &mut egui::Ui,
    p: &Palette,
    icon: (Icon, Color32),
    label: &str,
    detail: Option<&str>,
) -> egui::Response {
    let size = Vec2::new(ui.available_width(), 22.0);
    let (rect, response) = with_name(ui, label, |ui| ui.allocate_exact_size(size, Sense::click()));
    if ui.is_rect_visible(rect) {
        if response.hovered() || response.context_menu_opened() {
            ui.painter()
                .rect_filled(rect, CornerRadius::same(4), p.bg_hover);
        }
        let icon_rect = Rect::from_center_size(
            Pos2::new(rect.left() + 10.0, rect.center().y),
            Vec2::splat(13.0),
        );
        icons::paint_icon(ui.painter(), icon_rect, icon.0, icon.1);

        let mut right = rect.right() - 6.0;
        if let Some(detail) = detail.filter(|d| !d.is_empty()) {
            let font = FontId::monospace(10.5);
            let galley = elided(ui, detail, font, p.text_muted, rect.width() * 0.4);
            right -= galley.size().x;
            let pos = Pos2::new(right, rect.center().y - galley.size().y * 0.5);
            ui.painter().galley(pos, galley, p.text_muted);
            right -= 8.0;
        }
        let left = rect.left() + 22.0;
        let font = FontId::proportional(12.5);
        let galley = elided(ui, label, font, p.text_primary, right - left);
        let pos = Pos2::new(left, rect.center().y - galley.size().y * 0.5);
        ui.painter().galley(pos, galley, p.text_primary);
    }
    as_button(ui, p, &response, true, label);
    response
}

/// Horizontal 1px divider.
pub fn hairline(ui: &mut egui::Ui, color: Color32) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 1.0), Sense::hover());
    ui.painter()
        .hline(rect.x_range(), rect.center().y, Stroke::new(1.0_f32, color));
}

/// Title of a dialog with its close button. Returns whether it was pressed.
pub fn dialog_title(ui: &mut egui::Ui, p: &Palette, title: &str) -> bool {
    ui.horizontal(|ui| {
        ui.set_min_height(ICON_BUTTON_SIZE);
        ui.label(
            RichText::new(title)
                .color(p.text_primary)
                .size(15.0)
                .strong(),
        );
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            icon_button(ui, p, Icon::Close, p.text_secondary, "Cerrar (Esc)", true).clicked()
        })
        .inner
    })
    .inner
}

/// Checkbox with a visible square box: the default one blends into the panels.
pub fn checkbox(ui: &mut egui::Ui, p: &Palette, checked: &mut bool, label: &str) -> egui::Response {
    ui.scope(|ui| {
        let widgets = &mut ui.visuals_mut().widgets;
        for (state, border) in [
            (&mut widgets.inactive, p.text_muted),
            (&mut widgets.hovered, p.accent_fg),
            (&mut widgets.active, p.accent_fg),
        ] {
            state.corner_radius = CornerRadius::same(3);
            state.bg_fill = p.bg_input;
            state.bg_stroke = Stroke::new(1.0_f32, border);
        }
        with_name(ui, label, |ui| ui.checkbox(checked, label))
    })
    .inner
}

/// Row of dialog buttons aligned to the right, first one outermost. The row takes only the
/// height of the buttons: a bare right-to-left layout would stretch the dialog.
pub fn button_row<R>(ui: &mut egui::Ui, content: impl FnOnce(&mut egui::Ui) -> R) -> R {
    ui.horizontal(|ui| {
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), content)
            .inner
    })
    .inner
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
    with_name(ui, tooltip, |ui| {
        draw_icon_button(ui, p, icon, color, tooltip, enabled)
    })
}

/// Icon button that changes what it says when it is pressed, and is still the same `name`.
pub fn icon_switch(
    ui: &mut egui::Ui,
    p: &Palette,
    name: &str,
    (icon, color): (Icon, Color32),
    tooltip: &str,
) -> egui::Response {
    with_name(ui, name, |ui| {
        draw_icon_button(ui, p, icon, color, tooltip, true)
    })
}

fn draw_icon_button(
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
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(ICON_BUTTON_SIZE), sense);

    if ui.is_rect_visible(rect) {
        if enabled && response.is_pointer_button_down_on() {
            ui.painter()
                .rect_filled(rect, CornerRadius::same(6), p.bg_selected);
        } else if enabled && response.hovered() {
            ui.painter()
                .rect_filled(rect, CornerRadius::same(6), p.bg_hover);
        }

        let icon_rect = Rect::from_center_size(rect.center(), Vec2::splat(15.0));
        let tint = if enabled { color } else { disabled(p) };
        icons::paint_icon(ui.painter(), icon_rect, icon, tint);
    }

    as_button(ui, p, &response, enabled, tooltip);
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
    with_name(ui, label, |ui| {
        draw_ghost_button(ui, p, label, icon, enabled)
    })
}

/// Ghost button that changes its text when it is pressed, and is still the same `name`.
pub fn ghost_switch(
    ui: &mut egui::Ui,
    p: &Palette,
    name: &str,
    label: &str,
    enabled: bool,
) -> egui::Response {
    with_name(ui, name, |ui| {
        draw_ghost_button(ui, p, label, None, enabled)
    })
}

fn draw_ghost_button(
    ui: &mut egui::Ui,
    p: &Palette,
    label: &str,
    icon: Option<(Icon, Color32)>,
    enabled: bool,
) -> egui::Response {
    let text_color = if enabled { p.text_primary } else { disabled(p) };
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
            let tint = if enabled { col } else { disabled(p) };
            icons::paint_icon(ui.painter(), ic_rect, ic, tint);
            x += 18.0;
        }

        let text_pos = Pos2::new(x, rect.center().y - galley.size().y * 0.5);
        ui.painter().galley(text_pos, galley, text_color);
    }

    as_button(ui, p, &response, enabled, label);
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
        ui.spacing_mut().interact_size.y = 0.0;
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
            // Not something to click: it hugs its text instead of being as tall as a button.
            ui.spacing_mut().interact_size.y = 0.0;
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
pub fn primary_button<'a>(p: &Palette, label: &'a str) -> NamedButton<'a> {
    let button = egui::Button::new(RichText::new(label).color(p.accent_text).strong())
        .fill(p.accent)
        .stroke(Stroke::new(1.0_f32, p.accent))
        .corner_radius(CornerRadius::same(6));
    NamedButton::new(label, button)
}

/// Secondary subtle button (e.g. Test Connection, Copy SQL).
pub fn secondary_button<'a>(p: &Palette, label: &'a str) -> NamedButton<'a> {
    let button = egui::Button::new(RichText::new(label).color(p.text_primary))
        .fill(p.bg_elevated)
        .stroke(Stroke::new(1.0_f32, p.border))
        .corner_radius(CornerRadius::same(6));
    NamedButton::new(label, button)
}

/// Soft destructive button (e.g. Discard draft).
pub fn danger_button<'a>(p: &Palette, label: &'a str, active: bool) -> NamedButton<'a> {
    let button = if active {
        egui::Button::new(RichText::new(label).color(p.danger).strong())
            .fill(p.danger_bg)
            .stroke(Stroke::new(1.0_f32, p.danger_border))
            .corner_radius(CornerRadius::same(6))
    } else {
        egui::Button::new(RichText::new(label).color(p.text_muted))
            .fill(p.bg_elevated)
            .stroke(Stroke::new(1.0_f32, p.border_subtle))
            .corner_radius(CornerRadius::same(6))
    };
    NamedButton::new(label, button)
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
                    status_dot(ui, p.success, true);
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
                if closable && btn.middle_clicked() {
                    close_clicked = true;
                }
                if closable {
                    let (x_rect, x_resp) = with_name(ui, label, |ui| {
                        ui.allocate_exact_size(Vec2::splat(16.0), Sense::click())
                    });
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
                    as_button(ui, p, &x_resp, true, &format!("Cerrar {label}"));
                    if x_resp
                        .on_hover_text(super::keys(ui.ctx(), "Cerrar pestaña (Ctrl+W)"))
                        .clicked()
                    {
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
            ui.add(Label::new(RichText::new(text).color(fg)).selectable(true));
        });
}

fn second_click_id() -> egui::Id {
    egui::Id::unique("second_click")
}

/// Notes whether the last press of the mouse is the second one of a double click.
pub fn set_second_click(ctx: &egui::Context, second: bool) {
    ctx.data_mut(|d| d.insert_temp(second_click_id(), second));
}

fn is_second_click(ctx: &egui::Context) -> bool {
    ctx.data(|d| d.get_temp(second_click_id()).unwrap_or(false))
}

/// A click on something that runs SQL or answers a question. A double click counts once, even
/// if the first click has put another button under the pointer.
pub fn clicked_once(response: &egui::Response) -> bool {
    response.clicked() && !is_second_click(&response.ctx)
}

/// Escape or a click outside, except the second one of the double click that opened the dialog.
pub fn dismissed<T>(modal: &egui::ModalResponse<T>) -> bool {
    let outside = modal.backdrop_response.clicked();
    modal.should_close() && !(outside && is_second_click(&modal.backdrop_response.ctx))
}
