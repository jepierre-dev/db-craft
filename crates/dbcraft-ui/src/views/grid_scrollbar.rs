use egui::{CornerRadius, Id, Pos2, Rect, Sense, Vec2};

use crate::state::grid::GridState;
use crate::theme::Palette;

pub const THICKNESS: f32 = 12.0;
const SHORTEST_THUMB: f32 = 28.0;

pub fn vertical(
    ui: &mut egui::Ui,
    p: &Palette,
    id: Id,
    cells: Rect,
    rows: usize,
    grid: &mut GridState,
) {
    let track = Rect::from_min_size(
        Pos2::new(cells.right(), cells.top()),
        Vec2::new(THICKNESS, cells.height()),
    );
    let content = GridState::content_height(rows);
    let position = Bar {
        track,
        start: track.top(),
        length: track.height(),
        axis: Vec2::Y,
        content,
        at: grid.top(),
    }
    .render(ui, p, id.with("vertical"));
    if let Some(top) = position {
        grid.scroll_to(grid.left(), top, rows);
    }
}

pub fn horizontal(
    ui: &mut egui::Ui,
    p: &Palette,
    id: Id,
    cells: Rect,
    rows: usize,
    grid: &mut GridState,
) {
    let track = Rect::from_min_size(
        Pos2::new(cells.left(), cells.bottom()),
        Vec2::new(cells.width(), THICKNESS),
    );
    let position = Bar {
        track,
        start: track.left(),
        length: track.width(),
        axis: Vec2::X,
        content: f64::from(grid.content_width()),
        at: f64::from(grid.left()),
    }
    .render(ui, p, id.with("horizontal"));
    if let Some(left) = position {
        grid.scroll_to(left as f32, grid.top(), rows);
    }
}

struct Bar {
    track: Rect,
    start: f32,
    length: f32,
    axis: Vec2,
    content: f64,
    at: f64,
}

impl Bar {
    /// Paints the bar and returns the new position while the user drags it.
    fn render(&self, ui: &mut egui::Ui, p: &Palette, id: Id) -> Option<f64> {
        let hidden = self.content - f64::from(self.length);
        if hidden <= 0.0 || self.length <= SHORTEST_THUMB {
            return None;
        }
        let share = f64::from(self.length) / self.content;
        let thumb = ((f64::from(self.length) * share) as f32).max(SHORTEST_THUMB);
        let free = self.length - thumb;
        let offset = (self.at / hidden) as f32 * free;

        let response = ui.interact(self.track, id, Sense::click_and_drag());
        let along = |v: Vec2| v.dot(self.axis);
        let across = Vec2::splat(THICKNESS) * (Vec2::splat(1.0) - self.axis);
        let origin = self.track.min + self.axis * offset;
        let rect = Rect::from_min_size(origin, self.axis * thumb + across).shrink(2.5);
        let color = if response.dragged() {
            p.text_muted
        } else if response.hovered() {
            p.text_muted.gamma_multiply(0.7)
        } else {
            p.border
        };
        ui.painter().rect_filled(rect, CornerRadius::same(4), color);

        let pointer = response.interact_pointer_pos()?;
        if !(response.dragged() || response.clicked() || response.drag_started()) {
            return None;
        }
        // Grabbing the thumb keeps it under the pointer; pressing elsewhere centers it there.
        // Read before `data_mut`, which holds the lock of the context: asking again inside it
        // would wait for ever.
        let press = ui.input(|i| i.pointer.press_start_time());
        let press = press.unwrap_or_default();
        let grab = ui.data_mut(|data| {
            let grab = data.get_temp_mut_or_insert_with(id, || (f64::NAN, thumb / 2.0));
            if grab.0 != press {
                let inside = along(pointer.to_vec2()) - self.start - offset;
                let on_thumb = (0.0..=thumb).contains(&inside);
                *grab = (press, if on_thumb { inside } else { thumb / 2.0 });
            }
            grab.1
        });
        let moved = along(pointer.to_vec2()) - self.start - grab;
        Some(f64::from((moved / free).clamp(0.0, 1.0)) * hidden)
    }
}
