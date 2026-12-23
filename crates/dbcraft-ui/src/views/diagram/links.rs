use dbcraft_diagram::{DiagramScene, Mark};
use egui::{Mesh, Painter, Pos2, Rect, Shape, Stroke, Vec2};

use super::canvas::Highlight;
use super::look::Look;
use super::marks;

const CORNER: f32 = 8.0;
/// Below this zoom corners and end marks are smaller than a pixel or two.
const MIN_DECORATED_ZOOM: f32 = 0.35;

/// Draws `relations`, either faded or in the color that corresponds to them.
pub fn paint(
    painter: &Painter,
    look: &Look<'_>,
    scene: &DiagramScene,
    highlight: &Highlight,
    relations: &[usize],
    faded: bool,
) {
    let accented = highlight.dims && highlight.selected.is_some() && !faded;
    let color = if accented {
        look.p.accent_fg
    } else {
        look.faded(look.line_color(), faded)
    };
    let extra = if accented { 0.6 } else { 0.0 };
    let stroke = Stroke::new(look.size(1.4).clamp(1.0, 2.2) + extra, color);
    if look.camera.zoom < MIN_DECORATED_ZOOM {
        paint_plain(painter, look, scene, relations, stroke);
        return;
    }
    for &relation in relations {
        let mark = scene.graph().relations[relation].mark;
        let stroke = match mark {
            Mark::Same => stroke,
            _ => Stroke::new(stroke.width, look.faded(marks::color(look.p, mark), faded)),
        };
        paint_one(painter, look, scene, relation, stroke, mark);
    }
}

/// From far away every stretch is a thin rectangle and all of them fit in one mesh: much cheaper
/// than lines with smooth edges, which nobody could tell apart at this size.
fn paint_plain(
    painter: &Painter,
    look: &Look<'_>,
    scene: &DiagramScene,
    relations: &[usize],
    stroke: Stroke,
) {
    let pixel = 1.0 / painter.ctx().pixels_per_point();
    let width = (stroke.width / pixel).round().max(1.0) * pixel;
    let snap = |v: f32| (v / pixel).round() * pixel;
    let mut mesh = Mesh::default();
    for &relation in relations {
        for pair in scene.route(relation).windows(2) {
            let ends = Rect::from_two_pos(look.pos(pair[0]), look.pos(pair[1]));
            let min = Pos2::new(snap(ends.min.x), snap(ends.min.y));
            let size = Vec2::new(ends.width() + width, ends.height() + width);
            mesh.add_colored_rect(Rect::from_min_size(min, size), stroke.color);
        }
    }
    painter.add(Shape::mesh(mesh));
}

fn paint_one(
    painter: &Painter,
    look: &Look<'_>,
    scene: &DiagramScene,
    relation: usize,
    stroke: Stroke,
    mark: Mark,
) {
    let corners: Vec<Pos2> = scene.route(relation).iter().map(|&p| look.pos(p)).collect();
    let [first, second, ..] = corners[..] else {
        return;
    };
    let (last, previous) = (corners[corners.len() - 1], corners[corners.len() - 2]);
    let line = rounded(&corners, look.size(CORNER));
    if mark == Mark::Removed {
        painter.extend(Shape::dashed_line(&line, stroke, 5.0, 4.0));
    } else {
        painter.add(Shape::line(line, stroke));
    }
    paint_mark(painter, look, &corners, mark);

    // Crow's foot on the side that repeats, a bar on the side that does not.
    let graph = scene.graph();
    let half = look.size(5.0);
    let bar = |end: Pos2, from: Pos2| {
        let x = end.x + look.size(8.0) * (from.x - end.x).signum();
        painter.line_segment(
            [Pos2::new(x, end.y - half), Pos2::new(x, end.y + half)],
            stroke,
        );
    };
    bar(last, previous);
    if graph.is_one_to_one(&graph.relations[relation]) {
        bar(first, second);
    } else {
        let tip = first + Vec2::new(look.size(10.0) * (second.x - first.x).signum(), 0.0);
        for side in [-half, half] {
            painter.line_segment([tip, first + Vec2::new(0.0, side)], stroke);
        }
    }
}

/// In the middle of the longest stretch, where there is room.
fn paint_mark(painter: &Painter, look: &Look<'_>, corners: &[Pos2], mark: Mark) {
    let longest = corners
        .windows(2)
        .max_by(|a, b| a[0].distance(a[1]).total_cmp(&b[0].distance(b[1])));
    if let (Some(ends), true) = (longest, mark != Mark::Same) {
        let center = ends[0].lerp(ends[1], 0.5);
        let size = look.size(9.0).max(7.0);
        painter.circle_filled(center, size * 0.85, look.p.bg_canvas);
        marks::paint(painter, look.p, center, size, mark);
    }
}

/// Replaces each corner with a short curve.
fn rounded(corners: &[Pos2], radius: f32) -> Vec<Pos2> {
    let mut points = Vec::with_capacity(corners.len() * 4);
    points.push(corners[0]);
    for w in corners.windows(3) {
        let (a, b, c) = (w[0], w[1], w[2]);
        let radius = radius.min(a.distance(b) * 0.5).min(b.distance(c) * 0.5);
        let from = b + (a - b).normalized() * radius;
        let to = b + (c - b).normalized() * radius;
        for t in [0.0, 0.33, 0.67, 1.0_f32] {
            let (near, far) = (from.lerp(b, t), b.lerp(to, t));
            points.push(near.lerp(far, t));
        }
    }
    points.push(corners[corners.len() - 1]);
    points
}
