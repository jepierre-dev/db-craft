//! Lines that go around the tables in their way.

use std::cmp::Ordering;
use std::collections::BinaryHeap;

use crate::geometry::{Point, Rect};
use crate::route::simplify;

/// Closest that a line runs along a table.
const NEAR: f32 = 12.0;
/// Lines with different numbers do not run one over the other so often.
const LANES: usize = 4;
const LANE: f32 = 4.0;
/// What a turn costs, in length: a straight line is easier to follow than a short one.
const TURN: f32 = 60.0;
/// With more tables than this in between, any line is hard to follow and slow to find.
pub(crate) const MAX_OBSTACLES: usize = 90;

/// Where a line starts or ends: a table and the height of its column.
#[derive(Clone, Copy)]
pub(crate) struct End {
    pub table: Rect,
    pub y: f32,
}

/// Shortest line between two tables with few turns and nothing in its way. `obstacles` includes
/// both tables. `None` if there is no way within the area that the obstacles cover.
pub(crate) fn around(from: End, to: End, obstacles: &[Rect], lane: usize) -> Option<Vec<Point>> {
    let near = NEAR + (lane % LANES) as f32 * LANE;
    let grid = Grid::new(from, to, obstacles, near);
    let starts = grid.sides(from, near);
    let ends = grid.sides(to, near);
    let path = grid.search(&starts, &ends)?;
    let (first, last) = (path[0], path[path.len() - 1]);
    let border = |end: End, x: f32| match x < end.table.min.x {
        true => Point::new(end.table.min.x, end.y),
        false => Point::new(end.table.max.x, end.y),
    };
    let mut points = vec![border(from, first.x)];
    points.extend(path.iter().copied());
    points.push(border(to, last.x));
    Some(simplify(points))
}

/// Every line worth trying: along the borders of the tables and at the height of both ends.
struct Grid {
    xs: Vec<f32>,
    ys: Vec<f32>,
    /// Whether the stretch from each crossing to the next one, to the right and down, is free.
    free_right: Vec<bool>,
    free_down: Vec<bool>,
    /// Whether the crossing itself is out of every table.
    free: Vec<bool>,
}

#[derive(Clone, Copy, PartialEq)]
struct Step {
    /// Cost so far plus the least that is missing.
    total: f32,
    cost: f32,
    state: usize,
}

impl Eq for Step {}

impl Ord for Step {
    fn cmp(&self, other: &Self) -> Ordering {
        // The heap gives the greatest one first. The state makes it deterministic.
        let by_total = other.total.total_cmp(&self.total);
        by_total.then(other.state.cmp(&self.state))
    }
}

impl PartialOrd for Step {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

const UNKNOWN: usize = usize::MAX;

impl Grid {
    fn new(from: End, to: End, obstacles: &[Rect], near: f32) -> Self {
        let sorted = |mut values: Vec<f32>| {
            values.sort_by(f32::total_cmp);
            values.dedup();
            values
        };
        let sides = |r: &Rect| [r.min.x - near, r.max.x + near];
        let xs = obstacles.iter().chain([&from.table, &to.table]);
        let xs = sorted(xs.flat_map(sides).collect());
        let ys = obstacles.iter();
        let ys = ys.flat_map(|r| [r.min.y - near, r.max.y + near]);
        let ys = sorted(ys.chain([from.y, to.y]).collect());

        let count = xs.len() * ys.len();
        let mut this = Self {
            xs,
            ys,
            free_right: vec![true; count],
            free_down: vec![true; count],
            free: vec![true; count],
        };
        for obstacle in obstacles {
            this.block(&obstacle.expanded(NEAR * 0.5));
        }
        this
    }

    fn block(&mut self, area: &Rect) {
        let inside = |values: &[f32], from: f32, to: f32| {
            values.partition_point(|&v| v <= from)..values.partition_point(|&v| v < to)
        };
        let columns = inside(&self.xs, area.min.x, area.max.x);
        let rows = inside(&self.ys, area.min.y, area.max.y);
        let width = self.xs.len();
        // A stretch is blocked from the crossing just before the table too.
        for row in rows.clone() {
            for column in columns.start.saturating_sub(1)..columns.end {
                self.free_right[row * width + column] = false;
            }
        }
        for row in rows.start.saturating_sub(1)..rows.end {
            for column in columns.clone() {
                self.free_down[row * width + column] = false;
            }
        }
        for row in rows {
            self.free[row * width + columns.start..row * width + columns.end].fill(false);
        }
    }

    /// The crossings where a line leaves a table, on each side that is not covered.
    fn sides(&self, end: End, near: f32) -> Vec<usize> {
        let at = |values: &[f32], v: f32| values.iter().position(|&other| other == v);
        let sides = [end.table.min.x - near, end.table.max.x + near];
        let found = sides.iter().filter_map(|&x| {
            let node = at(&self.ys, end.y)? * self.xs.len() + at(&self.xs, x)?;
            self.free[node].then_some(node)
        });
        found.collect()
    }

    fn point(&self, node: usize) -> Point {
        let width = self.xs.len();
        Point::new(self.xs[node % width], self.ys[node / width])
    }

    /// A state is a crossing and whether it was reached vertically: turning has a cost.
    fn search(&self, starts: &[usize], ends: &[usize]) -> Option<Vec<Point>> {
        let targets: Vec<Point> = ends.iter().map(|&e| self.point(e)).collect();
        let missing = |node: usize| {
            let at = self.point(node);
            let far = |t: &Point| (t.x - at.x).abs() + (t.y - at.y).abs();
            targets.iter().map(far).fold(f32::INFINITY, f32::min)
        };
        let states = self.free.len() * 2;
        let mut best = vec![f32::INFINITY; states];
        let mut previous = vec![UNKNOWN; states];
        let mut open = BinaryHeap::new();
        for &start in starts {
            // Out of a table a line is always horizontal.
            best[start * 2] = 0.0;
            open.push(Step {
                total: missing(start),
                cost: 0.0,
                state: start * 2,
            });
        }
        let width = self.xs.len();
        while let Some(Step { cost, state, .. }) = open.pop() {
            if cost > best[state] {
                continue;
            }
            let (node, vertical) = (state / 2, state % 2 == 1);
            if !vertical && ends.contains(&node) {
                return Some(self.path(&previous, state));
            }
            let (column, row) = (node % width, node / width);
            let mut reach = |next: usize, turns: bool| {
                let (a, b) = (self.point(node), self.point(next));
                let length = (a.x - b.x).abs() + (a.y - b.y).abs();
                let turn = if turns != vertical { TURN } else { 0.0 };
                let next_state = next * 2 + usize::from(turns);
                let cost = cost + length + turn;
                if cost < best[next_state] {
                    best[next_state] = cost;
                    previous[next_state] = state;
                    open.push(Step {
                        total: cost + missing(next),
                        cost,
                        state: next_state,
                    });
                }
            };
            if column + 1 < width && self.free_right[node] {
                reach(node + 1, false);
            }
            if column > 0 && self.free_right[node - 1] {
                reach(node - 1, false);
            }
            if row + 1 < self.ys.len() && self.free_down[node] {
                reach(node + width, true);
            }
            if row > 0 && self.free_down[node - width] {
                reach(node - width, true);
            }
            // At the end, to go into the table.
            if vertical && ends.contains(&node) {
                let next_state = node * 2;
                let cost = cost + TURN;
                if cost < best[next_state] {
                    best[next_state] = cost;
                    previous[next_state] = state;
                    open.push(Step {
                        total: cost,
                        cost,
                        state: next_state,
                    });
                }
            }
        }
        None
    }

    fn path(&self, previous: &[usize], last: usize) -> Vec<Point> {
        let mut states = vec![last];
        while let Some(&state) = states.last().filter(|&&s| previous[s] != UNKNOWN) {
            states.push(previous[state]);
        }
        states.iter().rev().map(|s| self.point(s / 2)).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn end(table: Rect) -> End {
        End {
            table,
            y: table.center().y,
        }
    }

    fn crosses(route: &[Point], tables: &[Rect]) -> bool {
        route.windows(2).any(|w| {
            let piece = Rect::from_corners(w[0], w[1]);
            tables.iter().any(|t| piece.touches(&t.expanded(-1.0)))
        })
    }

    #[test]
    fn a_table_in_the_middle_is_gone_around_by_the_short_side() {
        let from = Rect::new(0.0, 0.0, 100.0, 100.0);
        let wall = Rect::new(200.0, -20.0, 100.0, 400.0);
        let to = Rect::new(400.0, 0.0, 100.0, 100.0);
        let tables = [from, wall, to];
        let route = around(end(from), end(to), &tables, 0).unwrap();
        assert!(!crosses(&route, &tables), "{route:?}");
        assert_eq!(route[0], Point::new(100.0, 50.0));
        assert_eq!(route[route.len() - 1], Point::new(400.0, 50.0));
        assert!(route.iter().all(|p| p.y <= 50.0), "{route:?}");
        assert!(route.len() <= 6);
    }

    #[test]
    fn a_straight_line_stays_straight() {
        let from = Rect::new(0.0, 0.0, 100.0, 100.0);
        let to = Rect::new(400.0, 0.0, 100.0, 100.0);
        let route = around(end(from), end(to), &[from, to], 2).unwrap();
        assert_eq!(route, [Point::new(100.0, 50.0), Point::new(400.0, 50.0)]);
    }

    #[test]
    fn with_a_table_over_both_sides_there_is_no_way() {
        let from = Rect::new(0.0, 0.0, 100.0, 100.0);
        let over = Rect::new(-50.0, -50.0, 200.0, 200.0);
        let to = Rect::new(400.0, 0.0, 100.0, 100.0);
        assert_eq!(around(end(from), end(to), &[from, over, to], 0), None);
    }
}
