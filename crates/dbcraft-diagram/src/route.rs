//! Lines between columns: horizontal and vertical only.

use crate::geometry::{Point, Rect};
use crate::graph::{DiagramGraph, Relation};
use crate::metrics;

/// How far a line leaves the table before turning.
const STUB: f32 = 26.0;

/// Height of both ends inside their tables: `(source, target)`. A key with several columns is
/// drawn once, from its first pair.
pub(crate) fn anchor_offsets(graph: &DiagramGraph, relation: &Relation) -> (f32, f32) {
    let offset = |table: usize, columns: &[usize]| {
        metrics::anchor_offset(&graph.tables[table], columns.first().copied())
    };
    (
        offset(relation.source, &relation.source_columns),
        offset(relation.target, &relation.target_columns),
    )
}

/// Route that only looks at its two tables. Used for self-references and for moved tables, where
/// the lanes reserved by the automatic layout no longer apply.
pub(crate) fn direct(graph: &DiagramGraph, relation: &Relation, tables: &[Rect]) -> Vec<Point> {
    let (source, target) = (tables[relation.source], tables[relation.target]);
    let (source_offset, target_offset) = anchor_offsets(graph, relation);
    let from_y = source.min.y + source_offset;
    let to_y = target.min.y + target_offset;

    let (from_x, middle, to_x) = if source.min.x - target.max.x >= STUB * 2.0 {
        let middle = (source.min.x + target.max.x) * 0.5;
        (source.min.x, middle, target.max.x)
    } else if target.min.x - source.max.x >= STUB * 2.0 {
        let middle = (source.max.x + target.min.x) * 0.5;
        (source.max.x, middle, target.min.x)
    } else {
        // One above the other: go around by the side where the borders are closest.
        let right = (source.max.x - target.max.x).abs();
        let left = (source.min.x - target.min.x).abs();
        if relation.source == relation.target || right < left {
            let outside = source.max.x.max(target.max.x) + STUB;
            (source.max.x, outside, target.max.x)
        } else {
            let outside = source.min.x.min(target.min.x) - STUB;
            (source.min.x, outside, target.min.x)
        }
    };
    if relation.source == relation.target && from_y == to_y {
        // A column that references itself still needs a visible loop.
        let below = from_y + metrics::ROW_HEIGHT * 0.5;
        return vec![
            Point::new(from_x, from_y),
            Point::new(middle, from_y),
            Point::new(middle, below),
            Point::new(from_x, below),
        ];
    }
    simplify(vec![
        Point::new(from_x, from_y),
        Point::new(middle, from_y),
        Point::new(middle, to_y),
        Point::new(to_x, to_y),
    ])
}

/// Removes repeated points and the ones in the middle of a straight stretch.
pub(crate) fn simplify(points: Vec<Point>) -> Vec<Point> {
    let mut kept: Vec<Point> = Vec::with_capacity(points.len());
    for point in points {
        if kept.last() == Some(&point) {
            continue;
        }
        if let [.., a, b] = kept.as_slice() {
            let straight = (a.x == b.x && b.x == point.x) || (a.y == b.y && b.y == point.y);
            if straight {
                kept.pop();
            }
        }
        kept.push(point);
    }
    kept
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn simplify_keeps_only_the_corners() {
        let p = Point::new;
        let route = vec![
            p(0.0, 0.0),
            p(5.0, 0.0),
            p(5.0, 0.0),
            p(9.0, 0.0),
            p(9.0, 4.0),
        ];
        assert_eq!(simplify(route), [p(0.0, 0.0), p(9.0, 0.0), p(9.0, 4.0)]);
    }
}
