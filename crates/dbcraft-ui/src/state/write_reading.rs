//! Which lines of a change have been in front of the user. It only counts: whoever paints says
//! which rows are whole on screen, and approving asks here whether any line is missing.

use std::ops::Range;

/// How long a row has to stay. While the text slides, each one is on screen for an instant, and
/// nobody can read that.
pub const LOOK_SECONDS: f64 = 0.4;
/// The most that a frame adds. The time since the last one may have been spent behind another
/// window, where nothing is painted and nobody is told.
pub const LONGEST_FRAME: f64 = 0.1;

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
    /// The rows of the last frame, in order, and for how long each one has been there.
    in_view: Vec<(usize, f64)>,
    /// When that frame was.
    looked_at: f64,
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

    /// The rows that are whole on screen in this frame, in order. Returns in how many seconds to
    /// look again, if any of them has not been there for long enough.
    pub fn look(&mut self, visible: impl Iterator<Item = usize>, now: f64) -> Option<f64> {
        let last = std::mem::take(&mut self.in_view);
        let mut last = last.into_iter().peekable();
        let step = (now - self.looked_at).clamp(0.0, LONGEST_FRAME);
        self.looked_at = now;
        let mut next: Option<f64> = None;
        for row in visible {
            while last.next_if(|(other, _)| *other < row).is_some() {}
            let before = last.next_if(|(other, _)| *other == row);
            let time = before.map_or(0.0, |(_, time)| time + step);
            self.in_view.push((row, time));
            let left = LOOK_SECONDS - time;
            // Adding up steps does not give the exact number.
            if left <= 1e-6 {
                self.see(row);
            } else if self.rows.get(row).is_some_and(|row| !row.is_seen) {
                let left = left.min(LONGEST_FRAME);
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
    pub line: usize,
    pub starts_line: bool,
}

/// Where each row goes. Calculated once per page, so that each frame only touches the rows that
/// are on screen, however long the SQL is.
#[derive(Default)]
pub struct CodeRows {
    pub rows: Vec<CodeRow>,
    pub height: f32,
    /// Whether any of them joins the next one.
    pub has_joins: bool,
    /// There is no way to show all of it, so there are no rows and it cannot be approved.
    pub is_broken: bool,
}

impl CodeRows {
    pub fn broken() -> Self {
        Self {
            is_broken: true,
            ..Self::default()
        }
    }

    /// Whether they are the whole text, one after another, with a line break exactly where a line
    /// ends.
    pub fn are_all_of(&self, text: &str) -> bool {
        let mut at = 0;
        for (i, row) in self.rows.iter().enumerate() {
            if i > 0 && row.starts_line {
                if text.as_bytes().get(at) != Some(&b'\n') {
                    return false;
                }
                at += 1;
            }
            let is_next = row.text.start == at && (i > 0 || row.starts_line);
            let piece = text.get(row.text.clone());
            if !is_next || piece.is_none_or(|piece| piece.contains('\n')) {
                return false;
            }
            at = row.text.end;
        }
        at == text.len() && !self.rows.is_empty()
    }

    /// Whether the line goes on in the next row and there is no blank where it is cut. A blank there
    /// is not seen, so this has to be said.
    pub fn joins_next(&self, i: usize, text: &str) -> bool {
        let goes_on = self.rows.get(i + 1).is_some_and(|next| !next.starts_line);
        let row = text.get(self.rows[i].text.clone());
        goes_on && row.is_some_and(|row| !row.ends_with([' ', '\t']))
    }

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
        assert_eq!(reading.look(0..2, 1.0), Some(LONGEST_FRAME));
        for frame in 0..5 {
            reading.look(0..2, 1.0 + f64::from(frame) * 0.05);
        }
        assert_eq!(reading.lines_left(), 3);
        // Behind another window there are no frames, and nobody says so.
        assert!(reading.look(0..2, 300.0).is_some());
        assert_eq!(reading.lines_left(), 3);
        assert_eq!(reading.look(0..2, 300.2), None);
        assert_eq!((reading.lines_left(), reading.first_unseen()), (1, Some(2)));
        // Sliding by, or going and coming back, is not staying.
        for frame in 0..200 {
            let row = 2 * (frame % 2);
            reading.look(row..row + 1, 310.0 + f64::from(frame as u32) * 0.3);
        }
        assert_eq!(reading.lines_left(), 1);
        reading.look_away();
        reading.look(2..3, 400.0);
        reading.look_away();
        reading.look(2..3, 401.0);
        assert!(!reading.is_complete());
        for frame in 1..=5 {
            reading.look(2..3, 401.0 + f64::from(frame) * 0.1);
        }
        assert!(reading.is_complete() && reading.first_unseen().is_none());
    }

    #[test]
    fn a_line_is_seen_when_all_its_rows_are_even_if_the_end_comes_first() {
        let mut reading = started(&[0, 1, 1, 1, 2]);
        for frame in 0..5 {
            reading.look(2..5, f64::from(frame));
        }
        assert_eq!((reading.lines_left(), reading.first_unseen()), (2, Some(0)));
        for frame in 5..10 {
            // One of them is under something.
            reading.look([0, 3].into_iter(), f64::from(frame));
        }
        assert_eq!((reading.lines_left(), reading.first_unseen()), (1, Some(1)));
        reading.start([0, 0].into_iter());
        assert_eq!((reading.lines_left(), reading.first_unseen()), (1, Some(0)));
    }

    #[test]
    fn rows_that_are_not_the_whole_text_are_found() {
        let rows = |rows: &[(Range<usize>, bool)]| CodeRows {
            rows: rows
                .iter()
                .map(|(text, starts_line)| CodeRow {
                    text: text.clone(),
                    top: 0.0,
                    bottom: 1.0,
                    line: 0,
                    starts_line: *starts_line,
                })
                .collect(),
            ..CodeRows::default()
        };
        let text = "añb\n\ncd";
        let whole = [(0..3, true), (3..4, false), (5..5, true), (6..8, true)];
        assert!(rows(&whole).are_all_of(text));
        for (i, other) in [
            (3, (6..7, true)),
            (3, (7..8, true)),
            (3, (6..8, false)),
            (2, (4..5, true)),
            (0, (0..2, true)),
            (0, (0..3, false)),
            (1, (3..5, false)),
            (3, (6..9, true)),
        ] {
            let mut wrong = whole.clone();
            wrong[i] = other;
            assert!(!rows(&wrong).are_all_of(text), "{wrong:?}");
        }
        assert!(!rows(&whole[..3]).are_all_of(text));
        assert!(!rows(&[]).are_all_of(""));
        assert!(rows(&[(0..0, true)]).are_all_of(""));
    }
}
