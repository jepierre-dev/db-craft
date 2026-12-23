use std::ops::Range;

pub const ROW_HEIGHT: f32 = 26.0;
const MIN_COLUMN: f32 = 56.0;

/// Scroll position and column widths of the results table.
///
/// The vertical position is a `f64`: with `f32`, which is what egui scroll areas use, rows stop
/// lining up after the first few hundred thousand.
#[derive(Debug, Clone, Default)]
pub struct GridState {
    top: f64,
    left: f32,
    pub widths: Vec<f32>,
    /// Result the widths were measured for.
    pub result_id: Option<u64>,
    /// Space for the cells in the last frame.
    pub viewport: [f32; 2],
}

impl GridState {
    pub fn top(&self) -> f64 {
        self.top
    }

    pub fn left(&self) -> f32 {
        self.left
    }

    pub fn content_width(&self) -> f32 {
        self.widths.iter().sum()
    }

    pub fn content_height(rows: usize) -> f64 {
        rows as f64 * f64::from(ROW_HEIGHT)
    }

    /// Keeps the position inside the content, which may have changed size.
    pub fn scroll_to(&mut self, left: f32, top: f64, rows: usize) {
        let [width, height] = self.viewport;
        let last_top = (Self::content_height(rows) - f64::from(height)).max(0.0);
        self.top = top.clamp(0.0, last_top);
        self.left = left.clamp(0.0, (self.content_width() - width).max(0.0));
    }

    pub fn visible_rows(&self, rows: usize) -> Range<usize> {
        let first = (self.top / f64::from(ROW_HEIGHT)) as usize;
        let last = ((self.top + f64::from(self.viewport[1])) / f64::from(ROW_HEIGHT)).ceil();
        first.min(rows)..(last as usize).min(rows)
    }

    /// Distance from the top of the viewport to a row that is visible or close to it.
    pub fn row_offset(&self, row: usize) -> f32 {
        (row as f64 * f64::from(ROW_HEIGHT) - self.top) as f32
    }

    /// Visible columns with their distance from the left of the viewport.
    pub fn visible_columns(&self) -> impl Iterator<Item = (usize, f32, f32)> + '_ {
        let mut x = -self.left;
        self.widths
            .iter()
            .enumerate()
            .map(move |(col, width)| {
                let start = x;
                x += width;
                (col, start, *width)
            })
            .skip_while(|(_, start, width)| start + width <= 0.0)
            .take_while(|(_, start, _)| *start < self.viewport[0])
    }

    /// Cell under a point of the viewport, or the closest one if it is outside.
    pub fn cell_at(&self, x: f32, y: f32, rows: usize) -> Option<(usize, usize)> {
        let last_col = self.widths.len().checked_sub(1)?;
        let last_row = rows.checked_sub(1)?;
        let y = f64::from(y.clamp(0.0, (self.viewport[1] - 1.0).max(0.0)));
        let row = ((self.top + y) / f64::from(ROW_HEIGHT)) as usize;
        let mut edge = -self.left;
        let col = self.widths.iter().position(|width| {
            edge += width;
            x < edge
        });
        Some((row.min(last_row), col.unwrap_or(last_col)))
    }

    /// Scrolls just enough to show a whole cell.
    pub fn reveal(&mut self, row: usize, col: usize, rows: usize) {
        let [width, height] = self.viewport;
        let y = row as f64 * f64::from(ROW_HEIGHT);
        let bottom = y + f64::from(ROW_HEIGHT) - f64::from(height);
        let top = self.top.max(bottom).min(y);
        let x: f32 = self.widths.iter().take(col).sum();
        let cell = self.widths.get(col).copied().unwrap_or(0.0);
        let left = self.left.max(x + cell - width).min(x);
        self.scroll_to(left, top, rows);
    }

    pub fn resize(&mut self, col: usize, delta: f32) {
        if let Some(width) = self.widths.get_mut(col) {
            *width = (*width + delta).max(MIN_COLUMN);
        }
    }

    /// Whole rows that fit, for PageUp and PageDown.
    pub fn page(&self) -> usize {
        ((self.viewport[1] / ROW_HEIGHT) as usize).max(2) - 1
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn grid(cols: usize) -> GridState {
        GridState {
            widths: vec![100.0; cols],
            viewport: [250.0, 260.0],
            ..GridState::default()
        }
    }

    #[test]
    fn only_what_fits_is_visible() {
        let mut g = grid(1000);
        assert_eq!(g.visible_rows(1_000_000), 0..10);
        g.scroll_to(150.0, 13.0, 1_000_000);
        assert_eq!(g.visible_rows(1_000_000), 0..11);
        let cols: Vec<_> = g.visible_columns().map(|(col, x, _)| (col, x)).collect();
        assert_eq!(cols, [(1, -50.0), (2, 50.0), (3, 150.0)]);
        assert_eq!(g.visible_rows(3), 0..3);
    }

    #[test]
    fn rows_line_up_at_the_end_of_huge_results() {
        let rows = 100_000_000;
        let mut g = grid(1);
        g.scroll_to(0.0, f64::MAX, rows);
        assert_eq!(g.visible_rows(rows), rows - 10..rows);
        assert_eq!(g.row_offset(rows - 10), 0.0);
        assert_eq!(g.row_offset(rows - 1), 234.0);
        assert_eq!(g.cell_at(5.0, 259.0, rows), Some((rows - 1, 0)));
    }

    #[test]
    fn revealing_a_cell_moves_the_minimum() {
        let mut g = grid(10);
        g.reveal(5, 1, 100);
        assert_eq!((g.left(), g.top()), (0.0, 0.0));
        g.reveal(10, 2, 100);
        assert_eq!((g.left(), g.top()), (50.0, 26.0));
        g.reveal(0, 0, 100);
        assert_eq!((g.left(), g.top()), (0.0, 0.0));
    }

    #[test]
    fn points_outside_choose_the_closest_cell() {
        let g = grid(2);
        assert_eq!(g.cell_at(-5.0, -5.0, 3), Some((0, 0)));
        assert_eq!(g.cell_at(999.0, 999.0, 3), Some((2, 1)));
        assert_eq!(g.cell_at(0.0, 0.0, 0), None);
    }
}
