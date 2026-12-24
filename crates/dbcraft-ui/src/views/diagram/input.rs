use dbcraft_diagram::Point;
use egui::{CursorIcon, Key, Modifiers, PointerButton, Rect, Response, Ui};

use crate::state::{Camera, DiagramState, Drag};

const KEY_ZOOM: f32 = 1.25;

/// Wheel moves, `Ctrl` + wheel or a pinch zooms, dragging moves a table or the canvas. Returns
/// the table that was just dropped in another place.
pub fn handle(
    diagram: &mut DiagramState,
    ui: &Ui,
    response: &Response,
    rect: Rect,
) -> Option<usize> {
    let mut dropped = None;
    let local = |pos: egui::Pos2| Point::new(pos.x - rect.left(), pos.y - rect.top());
    let size = Point::new(rect.width(), rect.height());

    if response.hovered() {
        let (scroll, zoom, pointer) =
            ui.input(|i| (i.smooth_scroll_delta, i.zoom_delta(), i.pointer.hover_pos()));
        if scroll != egui::Vec2::ZERO {
            diagram.stop_flight();
            diagram.camera.pan(scroll.x, scroll.y);
        }
        if let (true, Some(pointer)) = (zoom != 1.0, pointer) {
            diagram.stop_flight();
            diagram.camera.zoom_at(local(pointer), zoom);
        }
    }

    let table_at = |diagram: &DiagramState, pos: egui::Pos2| {
        let scene = diagram.scene.as_ref()?;
        scene.table_at(diagram.camera.to_world(local(pos)))
    };

    if response.drag_started() {
        diagram.stop_flight();
        // Where the button went down, not where the pointer is once it counts as a drag.
        let origin = ui.input(|i| i.pointer.press_origin());
        let table = origin
            // The drawing about to replace this one would not have the change.
            .filter(|_| response.drag_started_by(PointerButton::Primary) && !diagram.is_arranging())
            .and_then(|pos| table_at(diagram, pos));
        diagram.drag = Some(match (table, origin, &diagram.scene) {
            (Some(table), Some(origin), Some(scene)) => {
                let corner = scene.table_rects()[table].min;
                let point = diagram.camera.to_world(local(origin));
                Drag::Table {
                    table,
                    grab: Point::new(point.x - corner.x, point.y - corner.y),
                }
            }
            _ => Drag::Canvas,
        });
    }
    if response.dragged() {
        match diagram.drag {
            Some(Drag::Table { table, grab }) => {
                if let (Some(pos), Some(scene)) =
                    (response.interact_pointer_pos(), &mut diagram.scene)
                {
                    let point = diagram.camera.to_world(local(pos));
                    let corner = Point::new(point.x - grab.x, point.y - grab.y);
                    // A still pointer with the button down must not redo the lines.
                    if scene.table_rects()[table].min != corner {
                        scene.move_table(table, corner);
                        diagram.moved = Some(table);
                    }
                }
            }
            Some(Drag::Canvas) => {
                let delta = response.drag_delta();
                diagram.camera.pan(delta.x, delta.y);
            }
            None => {}
        }
    } else {
        diagram.drag = None;
        dropped = diagram.moved.take();
    }

    if response.clicked() || response.double_clicked() {
        diagram.search_open = false;
        response.request_focus();
        let table = response
            .interact_pointer_pos()
            .and_then(|pos| table_at(diagram, pos));
        diagram.selected = table;
        if let (true, Some(table)) = (response.double_clicked(), table) {
            diagram.go_to(table, size, ui.input(|i| i.time));
        }
    }

    if response.secondary_clicked() {
        let pos = response.interact_pointer_pos();
        diagram.menu_table = pos.and_then(|pos| table_at(diagram, pos));
        diagram.selected = diagram.menu_table.or(diagram.selected);
    }

    handle_keys(diagram, ui, response, size);
    set_cursor(diagram, ui, response, table_at);
    dropped
}

fn handle_keys(diagram: &mut DiagramState, ui: &Ui, response: &Response, size: Point) {
    // With nothing focused the keyboard belongs to the diagram, unless a dialog is open.
    let focused = ui.memory(|m| m.focused());
    let on_top = ui.memory(|m| m.top_modal_layer().is_none());
    if !on_top || focused.is_some_and(|id| id != response.id) {
        return;
    }
    let pressed = |key| ui.input_mut(|i| i.consume_key(Modifiers::NONE, key));
    let center = Point::new(size.x * 0.5, size.y * 0.5);
    let zoom_in = pressed(Key::Plus) || pressed(Key::Equals);
    if zoom_in {
        diagram.camera.zoom_at(center, KEY_ZOOM);
    }
    if pressed(Key::Minus) {
        diagram.camera.zoom_at(center, 1.0 / KEY_ZOOM);
    }
    if pressed(Key::Num0) {
        fit(diagram, size, ui.input(|i| i.time));
    }
    if pressed(Key::Escape) {
        diagram.selected = None;
    }
}

pub fn fit(diagram: &mut DiagramState, size: Point, now: f64) {
    if let Some(scene) = &diagram.scene {
        let camera = Camera::fitting(scene.bounds(), size);
        diagram.fly_to(camera, now);
    }
}

fn set_cursor(
    diagram: &DiagramState,
    ui: &Ui,
    response: &Response,
    table_at: impl Fn(&DiagramState, egui::Pos2) -> Option<usize>,
) {
    let cursor = match (diagram.drag, response.hover_pos()) {
        (Some(_), _) => CursorIcon::Grabbing,
        (None, Some(pos)) if table_at(diagram, pos).is_some() => CursorIcon::PointingHand,
        _ => return,
    };
    ui.ctx().set_cursor_icon(cursor);
}
