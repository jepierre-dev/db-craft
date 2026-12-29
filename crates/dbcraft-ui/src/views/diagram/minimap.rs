use dbcraft_diagram::Point;
use egui::{Mesh, Pos2, Rect, Sense, Shape, Stroke, StrokeKind, Ui, Vec2};

use crate::state::{Camera, DiagramState, MinimapUse};
use crate::theme::Palette;

const SIZE: Vec2 = Vec2::new(184.0, 124.0);
const MARGIN: f32 = 12.0;
const INSET: f32 = 8.0;

/// Whole diagram in a corner, with the visible part framed. Click or drag to go there.
/// It hides when everything is already in view.
pub fn render(diagram: &mut DiagramState, ui: &mut Ui, p: &Palette, canvas: Rect) {
    let Some(scene) = &diagram.scene else {
        return;
    };
    let size = Point::new(canvas.width(), canvas.height());
    let bounds = scene.bounds();
    let visible = diagram.camera.visible(size);
    let all_in_view = visible.contains(bounds.min) && visible.contains(bounds.max);
    let now = if all_in_view {
        MinimapUse::AllInView
    } else if canvas.width() < SIZE.x * 2.0 || canvas.height() < SIZE.y * 2.0 {
        MinimapUse::NoRoom
    } else {
        MinimapUse::Useful
    };
    if std::mem::replace(&mut diagram.minimap_use, now) != now {
        // The button that shows or hides it has already been drawn.
        ui.ctx().request_repaint();
    }
    if now != MinimapUse::Useful || !diagram.minimap {
        return;
    }

    let frame = Rect::from_min_size(canvas.max - SIZE - Vec2::splat(MARGIN), SIZE);
    let response = ui.interact(
        frame,
        ui.scope_id().with("diagram_minimap"),
        Sense::click_and_drag(),
    );
    let room = frame.shrink(INSET);
    let scale =
        (room.width() / bounds.width().max(1.0)).min(room.height() / bounds.height().max(1.0));
    let center = bounds.center();
    let to_map =
        |point: Point| frame.center() + Vec2::new(point.x - center.x, point.y - center.y) * scale;

    let painter = ui.painter_at(frame);
    painter.rect(
        frame,
        6.0,
        p.bg_panel,
        Stroke::new(1.0_f32, p.border),
        StrokeKind::Inside,
    );
    let mut mesh = Mesh::default();
    let color = p.text_muted.lerp_to_gamma(p.bg_panel, 0.45);
    let to_map_rect = |rect: &dbcraft_diagram::Rect| {
        let min = to_map(rect.min);
        // At least one pixel, or in a large diagram the tables would vanish.
        let size = Vec2::new(rect.width(), rect.height()) * scale;
        Rect::from_min_size(min, size.max(Vec2::splat(1.0)))
    };
    for rect in scene.table_rects() {
        mesh.add_colored_rect(to_map_rect(rect), color);
    }
    if let Some(selected) = diagram.selected {
        let rect = to_map_rect(&scene.table_rects()[selected]).expand(1.0);
        mesh.add_colored_rect(rect, p.accent_fg);
    }
    painter.add(Shape::mesh(mesh));
    let view = Rect::from_min_max(to_map(visible.min), to_map(visible.max));
    let view = view.intersect(frame.shrink(2.0));
    painter.rect(
        view,
        2.0,
        p.accent_fg.gamma_multiply(0.12),
        Stroke::new(1.5_f32, p.accent_fg),
        StrokeKind::Inside,
    );

    let target: Option<Pos2> = response
        .interact_pointer_pos()
        .filter(|_| response.dragged() || response.clicked());
    if let Some(pos) = target {
        let offset = (pos - frame.center()) / scale;
        let point = Point::new(center.x + offset.x, center.y + offset.y);
        diagram.stop_flight();
        diagram.camera = Camera::centered(point, diagram.camera.zoom, size);
        ui.ctx().request_repaint();
    }
    response.on_hover_cursor(egui::CursorIcon::Crosshair);
}
