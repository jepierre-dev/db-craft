//! Foreign keys drawn with the mouse, from one column to another.

use dbcraft_diagram::{metrics, DiagramScene, Mark, Point, Rect as Area};
use egui::{Painter, Pos2, Rect, Stroke, StrokeKind};

use super::look::{Detail, Look};
use crate::state::{Camera, DiagramState, Drag};

/// Around each end of a row, in pixels.
const REACH: f32 = 9.0;

/// Row of a table under a point of the diagram.
pub fn row_at(scene: &DiagramScene, point: Point) -> Option<(usize, usize)> {
    let table = scene.table_at(point)?;
    let top = scene.table_rects()[table].min.y + metrics::HEADER_HEIGHT;
    let row = (point.y - top) / metrics::ROW_HEIGHT;
    let count = scene.graph().tables[table].columns.len();
    (row >= 0.0 && (row as usize) < count).then_some((table, row as usize))
}

/// The row whose handle is under that point.
pub fn handle_at(diagram: &DiagramState, point: Point) -> Option<(usize, usize)> {
    let scene = diagram.scene.as_ref()?;
    if diagram.editing.is_none() || !shows_rows(diagram.camera) {
        return None;
    }
    let reach = REACH / diagram.camera.zoom;
    let near = Area::new(point.x, point.y, 0.0, 0.0).expanded(reach);
    scene.tables_in(near).into_iter().find_map(|table| {
        let rect = scene.table_rects()[table];
        let side = [rect.min.x, rect.max.x]
            .into_iter()
            .find(|x| (point.x - x).abs() <= reach)?;
        // A bit inside, or it would be somewhere else.
        let inside = side.clamp(rect.min.x + 1.0, rect.max.x - 1.0);
        let (found, row) = row_at(scene, Point::new(inside, point.y))?;
        let column = &scene.graph().tables[table].columns[row];
        (found == table && column.mark != Mark::Removed).then_some((table, row))
    })
}

pub fn shows_rows(camera: Camera) -> bool {
    Detail::at(camera.zoom) != Detail::Names
}

/// Handles of the row under the pointer, and the line being dragged.
pub fn paint(painter: &Painter, look: &Look<'_>, diagram: &DiagramState, pointer: Option<Pos2>) {
    let Some(scene) = &diagram.scene else {
        return;
    };
    let Some(pointer) = pointer else {
        return;
    };
    let point = diagram.camera.to_world(Point::new(
        pointer.x - look.corner.x,
        pointer.y - look.corner.y,
    ));
    let p = look.p;
    let row_rect = |(table, row): (usize, usize)| {
        let mut rect = look.rect(&scene.table_rects()[table]);
        let top = metrics::HEADER_HEIGHT + row as f32 * metrics::ROW_HEIGHT;
        rect.min.y += look.size(top);
        rect.max.y = rect.min.y + look.size(metrics::ROW_HEIGHT);
        rect
    };
    let dot = |center: Pos2, filled: bool| {
        let fill = if filled { p.accent_fg } else { p.bg_panel };
        painter.circle(center, 4.5, fill, Stroke::new(1.5_f32, p.accent_fg));
    };
    if let Some(Drag::Link { table, column }) = diagram.drag {
        let from = row_rect((table, column));
        let target = row_at(scene, point).filter(|&to| to != (table, column));
        if let Some(target) = target {
            let rect: Rect = row_rect(target);
            painter.rect_stroke(
                rect,
                4.0,
                Stroke::new(2.0_f32, p.accent_fg),
                StrokeKind::Inside,
            );
        }
        let right = pointer.x > from.center().x;
        let start = if right {
            from.right_center()
        } else {
            from.left_center()
        };
        painter.line_segment([start, pointer], Stroke::new(2.0_f32, p.accent_fg));
        dot(start, true);
        dot(pointer, target.is_some());
        return;
    }
    let near = handle_at(diagram, point);
    let hovered = near.or_else(|| row_at(scene, point));
    let Some((table, row)) = hovered.filter(|_| diagram.drag.is_none()) else {
        return;
    };
    if diagram.editing.is_some() && shows_rows(diagram.camera) {
        let is_removed = scene.graph().tables[table].columns[row].mark == Mark::Removed;
        if !is_removed {
            let rect = row_rect((table, row));
            for end in [rect.left_center(), rect.right_center()] {
                dot(end, near.is_some() && end.distance(pointer) <= REACH * 1.5);
            }
        }
    }
}
