//! Which lines of a change have been in front of the user. It only counts: whoever paints says
//! which rows are whole on screen, and approving asks here whether any line is missing.

use std::ops::Range;

/// How long a row has to stay. While the text slides, each one is on screen for an instant, and
/// nobody can read that.
pub const LOOK_SECONDS: f64 = 0.4;

/// What the rows depend on. If anything here changes, what was read has to be read again: a row
/// is not the same one any more, or it may have been left outside.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Page {
    pub screen: [f32; 2],
    pub pixels_per_point: f32,
    pub width: f32,
    pub is_dark: bool,
}

struct Row {
    line: usize,
    is_seen: bool,
}

#[derive(Default)]
pub struct Reading {
    rows: Vec<Row>,
    /// Rows without seeing, by line.
    unseen: Vec<usize>,
    lines_left: usize,
    /// None before it is missing.
    first_unseen: usize,
    /// The rows of the last frame, in order, and since when each one is there.
    in_view: Vec<(usize, f64)>,
}

impl Reading {
    /// Starts from nothing, with the line that each row belongs to. The lines go in order.
    pub fn start(&mut self, lines: impl Iterator<Item = usize>) {
        *self = Self::default();
        for line in lines {
            if self.unseen.len() <= line {
                self.unseen.resize(line + 1, 0);
            }
            self.unseen[line] += 1;
            self.rows.push(Row {
                line,
                is_seen: false,
            });
        }
        self.lines_left = self.unseen.iter().filter(|rows| **rows > 0).count();
    }

    /// The rows that are whole on screen in this frame, in order. Returns in how many seconds the
    /// next one will have been there for long enough, if any is waiting.
    pub fn look(&mut self, visible: impl Iterator<Item = usize>, now: f64) -> Option<f64> {
        let last = std::mem::take(&mut self.in_view);
        let mut last = last.into_iter().peekable();
        let mut next: Option<f64> = None;
        for row in visible {
            while last.next_if(|(other, _)| *other < row).is_some() {}
            let since = last.next_if(|(other, _)| *other == row);
            let since = since.map_or(now, |(_, since)| since);
            self.in_view.push((row, since));
            let left = LOOK_SECONDS - (now - since);
            if left <= 0.0 {
                self.see(row);
            } else if self.rows.get(row).is_some_and(|row| !row.is_seen) {
                next = Some(next.map_or(left, |next| next.min(left)));
            }
        }
        while self.rows.get(self.first_unseen).is_some_and(|r| r.is_seen) {
            self.first_unseen += 1;
        }
        next
    }

    /// Something is over the text, or the user is somewhere else.
    pub fn look_away(&mut self) {
        self.in_view.clear();
    }

    fn see(&mut self, row: usize) {
        let Some(row) = self.rows.get_mut(row) else {
            return;
        };
        if !std::mem::replace(&mut row.is_seen, true) {
            self.unseen[row.line] -= 1;
            self.lines_left -= usize::from(self.unseen[row.line] == 0);
        }
    }

    /// A line counts until its last row has been seen.
    pub fn lines_left(&self) -> usize {
        self.lines_left
    }

    pub fn first_unseen(&self) -> Option<usize> {
        (self.first_unseen < self.rows.len()).then_some(self.first_unseen)
    }

    /// Nothing is complete until there is something to read.
    pub fn is_complete(&self) -> bool {
        !self.rows.is_empty() && self.lines_left == 0
    }
}

/// A row of the SQL as it is painted. A long line has several.
pub struct CodeRow {
    /// Bytes of the text that is shown.
    pub text: Range<usize>,
    pub top: f32,
    pub bottom: f32,
    pub width: f32,
    pub line: usize,
    pub starts_line: bool,
}

/// Where each row goes. Calculated once per page, so that each frame only touches the rows that
/// are on screen, however long the SQL is.
#[derive(Default)]
pub struct CodeRows {
    pub rows: Vec<CodeRow>,
    pub height: f32,
}

impl CodeRows {
    /// The ones that touch that strip.
    pub fn between(&self, top: f32, bottom: f32) -> Range<usize> {
        let start = self.rows.partition_point(|row| row.bottom <= top);
        let end = self.rows.partition_point(|row| row.top < bottom);
        start..end.max(start)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn started(lines: &[usize]) -> Reading {
        let mut reading = Reading::default();
        reading.start(lines.iter().copied());
        reading
    }

    #[test]
    fn nothing_is_read_before_it_is_painted() {
        assert!(!Reading::default().is_complete());
    }

    #[test]
    fn a_row_needs_time_and_not_only_frames() {
        let mut reading = started(&[0, 1, 2]);
        assert_eq!(reading.look(0..2, 1.0), Some(LOOK_SECONDS));
        for frame in 0..5 {
            reading.look(0..2, 1.0 + f64::from(frame) * 0.05);
        }
        assert_eq!(reading.lines_left(), 3);
        // It sleeps between frames, with the same on screen.
        assert_eq!(reading.look(0..2, 9.0), None);
        assert_eq!((reading.lines_left(), reading.first_unseen()), (1, Some(2)));
        // Sliding by, or going and coming back, is not staying.
        for frame in 0..200 {
            let row = 2 * (frame % 2);
            reading.look(row..row + 1, 10.0 + f64::from(frame as u32) * 0.3);
        }
        assert_eq!(reading.lines_left(), 1);
        reading.look_away();
        reading.look(2..3, 100.0);
        reading.look_away();
        reading.look(2..3, 101.0);
        assert!(!reading.is_complete());
        reading.look(2..3, 101.5);
        assert!(reading.is_complete() && reading.first_unseen().is_none());
    }

    #[test]
    fn a_line_is_seen_when_all_its_rows_are_even_if_the_end_comes_first() {
        let mut reading = started(&[0, 1, 1, 1, 2]);
        for t in [0.0, 1.0] {
            reading.look(2..5, t);
        }
        assert_eq!((reading.lines_left(), reading.first_unseen()), (2, Some(0)));
        for t in [2.0, 3.0] {
            // One of them is under something.
            reading.look([0, 3].into_iter(), t);
        }
        assert_eq!((reading.lines_left(), reading.first_unseen()), (1, Some(1)));
        reading.start([0, 0].into_iter());
        assert_eq!((reading.lines_left(), reading.first_unseen()), (1, Some(0)));
    }
}
