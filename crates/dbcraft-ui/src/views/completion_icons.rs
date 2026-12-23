use dbcraft_complete::ProposalKind;
use egui::{Color32, Painter, Pos2, Rect, Shape, Stroke, Vec2};

use crate::theme::icons::paint_icon;
use crate::theme::{Icon, Palette};

/// Each kind has its own shape: the color only helps.
pub fn paint_kind(painter: &Painter, rect: Rect, kind: ProposalKind, p: &Palette) {
    let color = match kind {
        ProposalKind::Table | ProposalKind::View | ProposalKind::Cte => p.accent_fg,
        ProposalKind::EnumValue => p.sql_string,
        ProposalKind::Keyword | ProposalKind::Type => p.sql_keyword,
        ProposalKind::Function => p.warning,
        ProposalKind::Source | ProposalKind::JoinCondition => p.success,
        ProposalKind::Column | ProposalKind::Schema => p.text_secondary,
    };
    let known = match kind {
        ProposalKind::Column => Some(Icon::Column),
        ProposalKind::Table => Some(Icon::Table),
        ProposalKind::View => Some(Icon::View),
        ProposalKind::Schema => Some(Icon::Schema),
        ProposalKind::Cte => Some(Icon::Structure),
        _ => None,
    };
    match known {
        Some(icon) => paint_icon(painter, rect, icon, color),
        None => paint_own(painter, rect, kind, color),
    }
}

fn paint_own(painter: &Painter, rect: Rect, kind: ProposalKind, color: Color32) {
    let size = rect.width();
    let at = |x: f32, y: f32| rect.center() + Vec2::new(x, y) * size;
    let stroke = Stroke::new((size * 0.11).clamp(1.2, 1.75), color);
    let line = |points: &[Pos2]| {
        painter.add(Shape::line(points.to_vec(), stroke));
    };
    match kind {
        // Two ticks, like the marks around a text.
        ProposalKind::EnumValue => {
            line(&[at(-0.12, -0.3), at(-0.2, 0.05)]);
            line(&[at(0.2, -0.3), at(0.12, 0.05)]);
            line(&[at(-0.32, 0.32), at(0.32, 0.32)]);
        }
        // Two ends tied together.
        ProposalKind::JoinCondition => {
            painter.circle_stroke(at(-0.24, 0.14), size * 0.15, stroke);
            painter.circle_stroke(at(0.24, -0.14), size * 0.15, stroke);
            line(&[at(-0.11, 0.07), at(0.11, -0.07)]);
        }
        // An arrow to what the name stands for.
        ProposalKind::Source => {
            line(&[at(-0.34, 0.0), at(0.32, 0.0)]);
            line(&[at(0.1, -0.22), at(0.32, 0.0), at(0.1, 0.22)]);
        }
        // Parentheses waiting for their content.
        ProposalKind::Function => {
            for side in [-1.0, 1.0] {
                line(&[
                    at(0.16 * side, -0.36),
                    at(0.28 * side, -0.18),
                    at(0.32 * side, 0.0),
                    at(0.28 * side, 0.18),
                    at(0.16 * side, 0.36),
                ]);
            }
            painter.circle_filled(at(0.0, 0.0), size * 0.07, color);
        }
        ProposalKind::Type => {
            line(&[at(-0.28, -0.28), at(0.28, -0.28)]);
            line(&[at(0.0, -0.28), at(0.0, 0.32)]);
        }
        // Two brackets that open and close: a word of the language.
        _ => {
            for side in [-1.0, 1.0] {
                line(&[
                    at(0.12 * side, -0.24),
                    at(0.36 * side, 0.0),
                    at(0.12 * side, 0.24),
                ]);
            }
        }
    }
}
