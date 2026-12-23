use egui::{CursorIcon, EventFilter, Key, Rect, Sense, Stroke, Ui, Vec2};

use crate::state::{DiagramState, PANEL_WIDTH};
use crate::theme::Palette;

const MIN_WIDTH: f32 = 320.0;
/// What the drawing never loses, unless there is not even room for the panel.
const MIN_CANVAS: f32 = 260.0;
const KEY_STEP: f32 = 24.0;

/// The width that the user wants, if it fits with some room for the drawing.
pub fn width(diagram: &DiagramState, rect: Rect) -> f32 {
    diagram.panel_width.clamp(MIN_WIDTH, most(rect))
}

fn most(rect: Rect) -> f32 {
    (rect.width() - MIN_CANVAS).max(MIN_WIDTH)
}

/// The border of the panel, which can be dragged or moved with the arrows. It goes after the
/// panel to be on top of it. Returns whether the user has settled on another width.
pub fn resize(diagram: &mut DiagramState, ui: &mut Ui, p: &Palette, rect: Rect) -> bool {
    let width = width(diagram, rect);
    let border = rect.right() - width;
    let handle = Rect::from_x_y_ranges(border..=border + 7.0, rect.y_range());
    let id = ui.id().with("design_panel_border");
    let response = ui.interact(handle, id, Sense::click_and_drag());
    response.widget_info(|| {
        egui::WidgetInfo::labeled(egui::WidgetType::Slider, true, "Ancho del panel")
    });

    let mut wanted = width;
    if let (true, Some(pointer)) = (response.dragged(), response.interact_pointer_pos()) {
        wanted = rect.right() - pointer.x;
    }
    if response.double_clicked() {
        wanted = PANEL_WIDTH;
    }
    if response.has_focus() {
        let arrows = EventFilter {
            horizontal_arrows: true,
            ..EventFilter::default()
        };
        ui.memory_mut(|m| m.set_focus_lock_filter(id, arrows));
        let pressed = |key| ui.input(|i| i.key_pressed(key));
        if pressed(Key::ArrowLeft) {
            wanted += KEY_STEP;
        }
        if pressed(Key::ArrowRight) {
            wanted -= KEY_STEP;
        }
    }
    let wanted = wanted.clamp(MIN_WIDTH, most(rect));
    if wanted != width {
        diagram.panel_width = wanted;
        ui.ctx().request_repaint();
    }

    if response.hovered() || response.dragged() || response.has_focus() {
        if !response.has_focus() {
            ui.ctx().set_cursor_icon(CursorIcon::ResizeHorizontal);
        }
        let line = Rect::from_min_size(handle.min, Vec2::new(3.0, handle.height()));
        ui.painter().rect_filled(line, 0.0, p.accent_fg);
    } else {
        let line = Stroke::new(1.0_f32, p.border_subtle);
        ui.painter().vline(border, rect.y_range(), line);
    }
    response.drag_stopped() || (wanted != width && !response.dragged())
}
