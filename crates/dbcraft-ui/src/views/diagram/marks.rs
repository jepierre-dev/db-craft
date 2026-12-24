//! What tells the new, the changed and the removed apart. Never only by color.

use dbcraft_diagram::Mark;
use egui::{Color32, Painter, Pos2, Shape, Stroke, Vec2};

use crate::theme::Palette;

pub fn color(p: &Palette, mark: Mark) -> Color32 {
    match mark {
        Mark::Same => p.text_muted,
        Mark::New => p.success,
        Mark::Changed => p.warning,
        Mark::Removed => p.danger,
    }
}

/// For a table, in the header of its card.
pub fn table_label(mark: Mark) -> Option<&'static str> {
    match mark {
        Mark::Same => None,
        Mark::New => Some("NUEVA"),
        Mark::Changed => Some("CAMBIA"),
        Mark::Removed => Some("SE ELIMINA"),
    }
}

pub fn sign(mark: Mark) -> &'static str {
    match mark {
        Mark::Same => "",
        Mark::New => "+ ",
        Mark::Changed => "± ",
        Mark::Removed => "− ",
    }
}

/// A plus, a diamond or a minus: three shapes that are different without any color.
pub fn paint(painter: &Painter, p: &Palette, center: Pos2, size: f32, mark: Mark) {
    let color = color(p, mark);
    let half = size * 0.5;
    let stroke = Stroke::new((size * 0.2).clamp(1.2, 2.2), color);
    let across = |along: Vec2| [center - along * half, center + along * half];
    match mark {
        Mark::Same => {}
        Mark::New => {
            painter.line_segment(across(Vec2::X), stroke);
            painter.line_segment(across(Vec2::Y), stroke);
        }
        Mark::Changed => {
            let half = half * 0.9;
            let points = [
                Vec2::new(0.0, -half),
                Vec2::new(half, 0.0),
                Vec2::new(0.0, half),
                Vec2::new(-half, 0.0),
            ];
            let points = points.map(|v| center + v).to_vec();
            painter.add(Shape::convex_polygon(points, color, Stroke::NONE));
        }
        Mark::Removed => {
            painter.line_segment(across(Vec2::X), stroke);
        }
    }
}
