use crate::geometry::Point;

/// Width over height of the ideal drawing: about that of a window.
const ASPECT: f32 = 1.6;

/// Puts the boxes in rows, the tallest first. Returns the corner of each one.
pub(crate) fn pack(boxes: &[(f32, f32)], gap: f32) -> Vec<Point> {
    let area: f32 = boxes.iter().map(|(w, h)| (w + gap) * (h + gap)).sum();
    let widest = boxes.iter().map(|b| b.0).fold(0.0, f32::max);
    let row_width = (area * ASPECT).sqrt().max(widest);

    let mut order: Vec<usize> = (0..boxes.len()).collect();
    order.sort_by(|&a, &b| boxes[b].1.total_cmp(&boxes[a].1).then(a.cmp(&b)));

    let mut corners = vec![Point::default(); boxes.len()];
    let (mut x, mut y, mut row_height) = (0.0_f32, 0.0_f32, 0.0_f32);
    for i in order {
        let (w, h) = boxes[i];
        if x > 0.0 && x + w > row_width {
            y += row_height + gap;
            (x, row_height) = (0.0, 0.0);
        }
        corners[i] = Point::new(x.round(), y.round());
        x += w + gap;
        row_height = row_height.max(h);
    }
    corners
}
