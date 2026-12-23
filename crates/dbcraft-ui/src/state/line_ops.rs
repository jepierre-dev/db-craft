use std::ops::Range;

use crate::state::text_edit::Edited;

const COMMENT: &str = "--";

/// Whole lines that the selection touches, without the final line break. A selection ending
/// right at the start of a line does not include it.
fn touched_lines(sql: &str, selection: &Range<usize>) -> Range<usize> {
    let start = sql[..selection.start].rfind('\n').map_or(0, |i| i + 1);
    let mut last = selection.end;
    if last > selection.start && sql[..last].ends_with('\n') {
        last -= 1;
    }
    let end = sql[last..].find('\n').map_or(sql.len(), |i| last + i);
    start..end
}

/// Comments the lines with `--`, or uncomments them when all of them already are.
pub fn toggle_comment(sql: &str, selection: Range<usize>) -> Option<Edited> {
    let lines = touched_lines(sql, &selection);
    let block = &sql[lines.clone()];
    let indent_of = |line: &str| line.len() - line.trim_start().len();
    let written = || block.split('\n').filter(|l| !l.trim().is_empty());
    let uncomment =
        written().next().is_some() && written().all(|line| line.trim_start().starts_with(COMMENT));
    // The marks go in one column, so the relative indentation stays visible.
    let column = written().map(indent_of).min().unwrap_or(0);

    let mut out = String::with_capacity(sql.len() + 64);
    out.push_str(&sql[..lines.start]);
    let mut moved = Vec::new();
    let mut offset = lines.start;
    for (i, line) in block.split('\n').enumerate() {
        if i > 0 {
            out.push('\n');
        }
        if line.trim().is_empty() && written().next().is_some() {
            out.push_str(line);
        } else if uncomment {
            let at = indent_of(line);
            let rest = &line[at + COMMENT.len()..];
            let kept = rest.strip_prefix(' ').unwrap_or(rest);
            out.push_str(&line[..at]);
            out.push_str(kept);
            moved.push((offset + at, -((line.len() - at - kept.len()) as isize)));
        } else {
            let at = column.min(line.len());
            out.push_str(&line[..at]);
            out.push_str("-- ");
            out.push_str(&line[at..]);
            moved.push((offset + at, 3));
        }
        offset += line.len() + 1;
    }
    out.push_str(&sql[lines.end..]);

    let follow = |position: usize| {
        let mut result = position as isize;
        for &(at, shift) in &moved {
            if shift > 0 && at <= position {
                result += shift;
            } else if shift < 0 && at < position {
                result -= (position - at).min(shift.unsigned_abs()) as isize;
            }
        }
        result as usize
    };
    let selection = follow(selection.start)..follow(selection.end);
    Some(Edited {
        sql: out,
        selection,
    })
}

/// Duplicates the selection or, without one, the line of the cursor.
pub fn duplicate(sql: &str, selection: Range<usize>) -> Option<Edited> {
    if !selection.is_empty() {
        let text = &sql[selection.clone()];
        let mut edited = Edited::splice(sql, selection.end..selection.end, text);
        edited.selection = selection.end..selection.end + text.len();
        return Some(edited);
    }
    let line = touched_lines(sql, &selection);
    let copy = format!("\n{}", &sql[line.clone()]);
    let mut edited = Edited::splice(sql, line.end..line.end, &copy);
    let cursor = selection.start + copy.len();
    edited.selection = cursor..cursor;
    Some(edited)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    Up,
    Down,
}

/// Swaps the touched lines with the one above or below. `None` at the edge of the text.
pub fn move_lines(sql: &str, selection: Range<usize>, direction: Direction) -> Option<Edited> {
    let lines = touched_lines(sql, &selection);
    let block = &sql[lines.clone()];
    let (range, text, moved_to) = match direction {
        Direction::Up => {
            let above_end = lines.start.checked_sub(1)?;
            let above_start = sql[..above_end].rfind('\n').map_or(0, |i| i + 1);
            let above = &sql[above_start..above_end];
            let text = format!("{block}\n{above}");
            (above_start..lines.end, text, above_start)
        }
        Direction::Down => {
            let below_start = lines.end + 1;
            if below_start > sql.len() {
                return None;
            }
            let below_end = sql[below_start..]
                .find('\n')
                .map_or(sql.len(), |i| below_start + i);
            let below = &sql[below_start..below_end];
            let text = format!("{below}\n{block}");
            (lines.start..below_end, text, lines.start + below.len() + 1)
        }
    };
    let mut edited = Edited::splice(sql, range, &text);
    let follow = |at: usize| (moved_to + (at - lines.start)).min(edited.sql.len());
    edited.selection = follow(selection.start)..follow(selection.end);
    Some(edited)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `|` marks the cursor or both ends of the selection.
    fn parse(marked: &str) -> (String, Range<usize>) {
        let start = marked.find('|').unwrap();
        let sql = marked.replace('|', "");
        let end = marked.rfind('|').unwrap();
        let end = if end == start { start } else { end - 1 };
        (sql, start..end)
    }

    fn show(edited: Option<Edited>) -> String {
        let Edited { mut sql, selection } = edited.unwrap();
        if !selection.is_empty() {
            sql.insert(selection.end, '|');
        }
        sql.insert(selection.start, '|');
        sql
    }

    fn comment(marked: &str) -> String {
        let (sql, selection) = parse(marked);
        show(toggle_comment(&sql, selection))
    }

    #[test]
    fn comments_and_uncomments_the_line_of_the_cursor() {
        assert_eq!(comment("a\n  b|ñ\nc"), "a\n  -- b|ñ\nc");
        assert_eq!(comment("a\n  -- b|ñ\nc"), "a\n  b|ñ\nc");
        assert_eq!(comment("--|x"), "|x");
        assert_eq!(comment("|"), "-- |");
    }

    #[test]
    fn a_block_with_a_line_left_is_commented_whole() {
        assert_eq!(comment("|-- a\n\n    b|\nc"), "-- |-- a\n\n--     b|\nc");
        assert_eq!(
            comment("|  a\n    b\n|c"),
            "  -- |a\n  --   b\n|c".replace("  -- |a", "|  -- a")
        );
    }

    #[test]
    fn commenting_twice_gives_the_same_text_back() {
        for sql in ["a", "  a\n    b\n\n  c", "-- a\nb", "\ta\n\tñ"] {
            let once = toggle_comment(sql, 0..sql.len()).unwrap();
            let twice = toggle_comment(&once.sql, 0..once.sql.len()).unwrap();
            assert_eq!(twice.sql, sql);
        }
    }

    #[test]
    fn duplicates_the_line_or_the_selection() {
        let dup = |marked: &str| {
            let (sql, selection) = parse(marked);
            show(duplicate(&sql, selection))
        };
        assert_eq!(dup("a|b\nc"), "ab\na|b\nc");
        assert_eq!(dup("a\nb|"), "a\nb\nb|");
        assert_eq!(dup("x |año| y"), "x año|año| y");
    }

    #[test]
    fn moves_lines_with_their_selection() {
        let mv = |marked: &str, direction| {
            let (sql, selection) = parse(marked);
            move_lines(&sql, selection, direction).map(|e| show(Some(e)))
        };
        assert_eq!(mv("a\nb|b\nc", Direction::Up).unwrap(), "b|b\na\nc");
        assert_eq!(mv("a\nb|b\nc", Direction::Down).unwrap(), "a\nc\nb|b");
        assert_eq!(mv("|a\nb\n|c\nd", Direction::Down).unwrap(), "c\n|a\nb\n|d");
        assert_eq!(mv("x|\n", Direction::Down).unwrap(), "\nx|");
        assert_eq!(mv("a|\nb", Direction::Up), None);
        assert_eq!(mv("a\nb|", Direction::Down), None);
    }
}
