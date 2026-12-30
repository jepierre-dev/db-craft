//! Everything that can be done on the drawing without a mouse.

use dbcraft_design::Edit;
use dbcraft_diagram::Point;
use egui::os::OperatingSystem;
use egui::{EventFilter, Key, Modifiers, Response, Ui};

use super::input::fit;
use crate::state::{DiagramState, Field};

const ZOOM: f32 = 1.25;
/// How far a table goes with each press.
const STEP: f32 = 24.0;

const SIDES: [(Key, (f32, f32)); 4] = [
    (Key::ArrowLeft, (-1.0, 0.0)),
    (Key::ArrowRight, (1.0, 0.0)),
    (Key::ArrowUp, (0.0, -1.0)),
    (Key::ArrowDown, (0.0, 1.0)),
];

/// Returns the table that has been moved to another place.
pub fn handle(
    diagram: &mut DiagramState,
    ui: &Ui,
    response: &Response,
    size: Point,
) -> Option<usize> {
    // With nothing focused the keyboard belongs to the diagram, unless a dialog is open.
    let focused = ui.memory(|m| m.focused());
    let on_top = ui.memory(|m| m.top_modal_layer().is_none());
    if !on_top || focused.is_some_and(|id| id != response.id) {
        return None;
    }
    if response.has_focus() {
        // The arrows are for the tables, not to go to the next button.
        let own = EventFilter {
            horizontal_arrows: true,
            vertical_arrows: true,
            escape: true,
            tab: false,
        };
        ui.memory_mut(|m| m.set_focus_lock_filter(response.id, own));
    }
    let pressed = |modifiers, key| ui.input_mut(|i| i.consume_key(modifiers, key));
    let now = ui.input(|i| i.time);
    let center = Point::new(size.x * 0.5, size.y * 0.5);
    if pressed(Modifiers::NONE, Key::Plus) || pressed(Modifiers::NONE, Key::Equals) {
        diagram.camera.zoom_at(center, ZOOM);
    }
    if pressed(Modifiers::NONE, Key::Minus) {
        diagram.camera.zoom_at(center, 1.0 / ZOOM);
    }
    if pressed(Modifiers::NONE, Key::Num0) {
        fit(diagram, size, now);
    }
    if pressed(Modifiers::NONE, Key::Escape) {
        diagram.selected = None;
    }
    let mut moved = None;
    for (key, side) in SIDES {
        if pressed(Modifiers::ALT, key) {
            moved = nudge(diagram, side).or(moved);
        } else if pressed(Modifiers::NONE, key) {
            diagram.select_next(side, size, now);
        }
    }
    if diagram.editing.is_some() {
        editing_keys(diagram, ui);
    } else if let (true, Some(table)) = (pressed(Modifiers::NONE, Key::Enter), diagram.selected) {
        diagram.go_to(table, size, now);
    }
    moved
}

fn nudge(diagram: &mut DiagramState, side: (f32, f32)) -> Option<usize> {
    // The drawing about to replace this one would not have the change.
    let table = diagram.selected.filter(|_| !diagram.is_arranging())?;
    let scene = diagram.scene.as_mut()?;
    let corner = scene.table_rects().get(table)?.min;
    let corner = Point::new(corner.x + side.0 * STEP, corner.y + side.1 * STEP);
    scene.move_table(table, corner);
    scene.settle(table);
    Some(table)
}

fn editing_keys(diagram: &mut DiagramState, ui: &Ui) {
    let pressed = |modifiers, key| ui.input_mut(|i| i.consume_key(modifiers, key));
    let shifted = Modifiers::COMMAND | Modifiers::SHIFT;
    if pressed(shifted, Key::Z) || pressed(Modifiers::COMMAND, Key::Y) {
        diagram.redo();
    } else if pressed(Modifiers::COMMAND, Key::Z) {
        diagram.undo();
    }
    // The keyboards of a Mac do not have the first one.
    let is_mac = ui.ctx().os() == OperatingSystem::Mac;
    let insert =
        pressed(Modifiers::NONE, Key::Insert) || (is_mac && pressed(Modifiers::COMMAND, Key::N));
    let selected = diagram.selected.filter(|&t| !diagram.is_removed(t));
    let table = selected.and_then(|t| diagram.drawn_table(t));
    let Some(table) = table.map(|t| t.id.clone()) else {
        if insert {
            create_table(diagram);
        }
        return;
    };
    if insert {
        diagram.add_column(&table);
    } else if pressed(Modifiers::NONE, Key::F2) || pressed(Modifiers::NONE, Key::Enter) {
        diagram.focus_field(Field::TableName(table));
    } else if pressed(Modifiers::NONE, Key::Delete) {
        diagram.edit(&Edit::DropTable(table));
    }
}

/// In the middle of what is in view.
pub fn create_table(diagram: &mut DiagramState) {
    let middle = Point::new(diagram.canvas.x * 0.4, diagram.canvas.y * 0.3);
    let corner = diagram.camera.to_world(middle);
    diagram.create_table(corner);
}

/// To the plan and back. It works from any field, and there is no canvas while the plan is shown.
pub fn handle_page(diagram: &mut DiagramState, ctx: &egui::Context) {
    let Some(editing) = &mut diagram.editing else {
        return;
    };
    let pressed = |modifiers, key| ctx.input_mut(|i| i.consume_key(modifiers, key));
    if !editing.shows_page() {
        // What is being typed may be the first change.
        let has_changes = editing.design.has_changes() || editing.draft.is_some();
        if has_changes && pressed(Modifiers::COMMAND, Key::Enter) {
            diagram.start_review();
        }
    } else if editing.applying.is_none() && pressed(Modifiers::NONE, Key::Escape) {
        editing.review = None;
        editing.outcome = None;
    }
}
