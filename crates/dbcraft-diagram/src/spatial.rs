use std::collections::HashMap;

use crate::geometry::Rect;

/// Uniform grid that answers "what is in this area" without looking at everything.
///
/// It returns candidates: everything that touches the area, and maybe something nearby. The same
/// id may be inserted with several rectangles, which is how a route fits tightly.
#[derive(Clone, Debug)]
pub struct GridIndex {
    cell: f32,
    cells: HashMap<(i32, i32), Vec<u32>>,
}

impl GridIndex {
    pub fn new(cell: f32) -> Self {
        Self {
            cell: cell.max(1.0),
            cells: HashMap::new(),
        }
    }

    pub fn insert(&mut self, id: u32, area: Rect) {
        for key in self.keys(area) {
            let ids = self.cells.entry(key).or_default();
            if !ids.contains(&id) {
                ids.push(id);
            }
        }
    }

    /// `area` must be the one it was inserted with.
    pub fn remove(&mut self, id: u32, area: Rect) {
        for key in self.keys(area) {
            if let Some(ids) = self.cells.get_mut(&key) {
                ids.retain(|&other| other != id);
                if ids.is_empty() {
                    self.cells.remove(&key);
                }
            }
        }
    }

    /// Candidates in ascending order, each one once.
    pub fn query(&self, area: Rect) -> Vec<u32> {
        let (x0, x1, y0, y1) = self.range(area);
        let asked = (i64::from(x1) - i64::from(x0) + 1) * (i64::from(y1) - i64::from(y0) + 1);
        let mut found = Vec::new();
        // Zoomed far out there are more empty cells in view than used ones in the whole grid.
        if asked > self.cells.len() as i64 {
            for (&(x, y), ids) in &self.cells {
                if (x0..=x1).contains(&x) && (y0..=y1).contains(&y) {
                    found.extend_from_slice(ids);
                }
            }
        } else {
            for key in self.keys(area) {
                if let Some(ids) = self.cells.get(&key) {
                    found.extend_from_slice(ids);
                }
            }
        }
        found.sort_unstable();
        found.dedup();
        found
    }

    fn range(&self, area: Rect) -> (i32, i32, i32, i32) {
        let cell = |v: f32| (v / self.cell).floor() as i32;
        (
            cell(area.min.x),
            cell(area.max.x),
            cell(area.min.y),
            cell(area.max.y),
        )
    }

    fn keys(&self, area: Rect) -> impl Iterator<Item = (i32, i32)> {
        let (x0, x1, y0, y1) = self.range(area);
        (x0..=x1).flat_map(move |x| (y0..=y1).map(move |y| (x, y)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_what_touches_the_area_and_nothing_far_away() {
        let mut index = GridIndex::new(100.0);
        index.insert(7, Rect::new(-50.0, -50.0, 20.0, 20.0));
        index.insert(3, Rect::new(10.0, 10.0, 250.0, 20.0));
        index.insert(5, Rect::new(5_000.0, 5_000.0, 10.0, 10.0));
        assert_eq!(index.query(Rect::new(-60.0, -60.0, 100.0, 100.0)), [3, 7]);
        assert_eq!(index.query(Rect::new(210.0, 0.0, 20.0, 20.0)), [3]);
        assert!(index
            .query(Rect::new(1_000.0, 1_000.0, 50.0, 50.0))
            .is_empty());
    }

    #[test]
    fn a_huge_area_returns_everything_once() {
        let mut index = GridIndex::new(10.0);
        for id in 0..50 {
            index.insert(id, Rect::new(id as f32 * 30.0, 0.0, 25.0, 25.0));
        }
        let all = index.query(Rect::new(-1e7, -1e7, 2e7, 2e7));
        assert_eq!(all, (0..50).collect::<Vec<_>>());
    }

    #[test]
    fn removing_leaves_no_trace() {
        let mut index = GridIndex::new(10.0);
        let area = Rect::new(0.0, 0.0, 100.0, 100.0);
        index.insert(1, area);
        index.remove(1, area);
        assert!(index.query(area).is_empty());
        assert!(index.cells.is_empty());
    }
}
