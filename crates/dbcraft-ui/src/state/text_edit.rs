use std::ops::Range;

/// Result of an editing command: the new text and what stays selected, in bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Edited {
    pub sql: String,
    pub selection: Range<usize>,
}

impl Edited {
    /// Replaces `range` with `text` and leaves the cursor after it.
    pub fn splice(sql: &str, range: Range<usize>, text: &str) -> Self {
        let end = range.start + text.len();
        let mut out = String::with_capacity(sql.len() + text.len());
        out.push_str(&sql[..range.start]);
        out.push_str(text);
        out.push_str(&sql[range.end..]);
        Self {
            sql: out,
            selection: end..end,
        }
    }
}

/// Nearest valid offset at or before `at`.
pub fn floor_boundary(text: &str, at: usize) -> usize {
    let mut at = at.min(text.len());
    while !text.is_char_boundary(at) {
        at -= 1;
    }
    at
}

pub fn byte_offset(text: &str, char_idx: usize) -> usize {
    text.char_indices()
        .nth(char_idx)
        .map_or(text.len(), |(byte, _)| byte)
}

pub fn char_range(text: &str, bytes: Range<usize>) -> Range<usize> {
    let start = text[..bytes.start].chars().count();
    start..start + text[bytes].chars().count()
}

/// 1-based line and column of a byte offset.
pub fn line_and_column(text: &str, offset: usize) -> (usize, usize) {
    let before = text.get(..offset).unwrap_or(text);
    let line_start = before.rfind('\n').map_or(0, |i| i + 1);
    (
        before.matches('\n').count() + 1,
        before[line_start..].chars().count() + 1,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn positions_count_characters_not_bytes() {
        let sql = "SELECT 'ñ';\nSELECT 2";
        assert_eq!(byte_offset(sql, 9), 10);
        assert_eq!(line_and_column(sql, 10), (1, 10));
        assert_eq!(line_and_column(sql, sql.len()), (2, 9));
        assert_eq!(char_range(sql, 13..21), 12..20);
        assert_eq!(floor_boundary(sql, 9), 8);
    }

    #[test]
    fn splicing_leaves_the_cursor_after_the_new_text() {
        let edited = Edited::splice("añb", 1..3, "xyz");
        assert_eq!((edited.sql.as_str(), edited.selection), ("axyzb", 4..4));
    }
}
