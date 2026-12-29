use egui::text::LayoutJob;
use egui::{Color32, FontId, TextFormat};

use crate::theme::Palette;

/// Sorted uppercase SQL keywords for fast binary search lookup.
const SQL_KEYWORDS: &[&str] = &[
    "ADD",
    "ALL",
    "ALTER",
    "ANALYZE",
    "AND",
    "AS",
    "ASC",
    "AVG",
    "BEGIN",
    "BETWEEN",
    "BY",
    "CASCADE",
    "CASE",
    "CAST",
    "CHECK",
    "COALESCE",
    "COLUMN",
    "COMMIT",
    "CONFLICT",
    "CONSTRAINT",
    "COUNT",
    "CREATE",
    "CROSS",
    "CURRENT_DATE",
    "CURRENT_TIME",
    "CURRENT_TIMESTAMP",
    "DATABASE",
    "DEFAULT",
    "DELETE",
    "DESC",
    "DISTINCT",
    "DO",
    "DROP",
    "ELSE",
    "END",
    "EXCEPT",
    "EXISTS",
    "EXPLAIN",
    "FALSE",
    "FILTER",
    "FIRST",
    "FOREIGN",
    "FROM",
    "FULL",
    "GRANT",
    "GROUP",
    "HAVING",
    "IF",
    "ILIKE",
    "IN",
    "INDEX",
    "INNER",
    "INSERT",
    "INTERSECT",
    "INTO",
    "IS",
    "JOIN",
    "KEY",
    "LAST",
    "LEFT",
    "LIKE",
    "LIMIT",
    "MATERIALIZED",
    "MAX",
    "MIN",
    "NOT",
    "NOTHING",
    "NULL",
    "NULLS",
    "OFFSET",
    "ON",
    "OR",
    "ORDER",
    "OUTER",
    "OVER",
    "PARTITION",
    "PRAGMA",
    "PRIMARY",
    "RECURSIVE",
    "REFERENCES",
    "RENAME",
    "REPLACE",
    "RESTRICT",
    "RETURNING",
    "REVOKE",
    "RIGHT",
    "ROLLBACK",
    "ROW",
    "ROWS",
    "SAVEPOINT",
    "SCHEMA",
    "SELECT",
    "SET",
    "SHOW",
    "SUM",
    "TABLE",
    "TEMP",
    "TEMPORARY",
    "THEN",
    "TO",
    "TRANSACTION",
    "TRIGGER",
    "TRUE",
    "TRUNCATE",
    "UNION",
    "UNIQUE",
    "UPDATE",
    "USING",
    "VACUUM",
    "VALUES",
    "VIEW",
    "WHEN",
    "WHERE",
    "WINDOW",
    "WITH",
];

pub fn is_keyword(word: &str) -> bool {
    if word.len() > 24 {
        return false;
    }
    let upper = word.to_ascii_uppercase();
    SQL_KEYWORDS.binary_search(&upper.as_str()).is_ok()
}

fn append_span(job: &mut LayoutJob, text: &str, font_id: &FontId, color: Color32) {
    if text.is_empty() {
        return;
    }
    // Fewer sections make both the layout and its cache faster, which is noticeable in long texts.
    if let Some(last) = job.sections.last_mut() {
        if last.format.color == color {
            job.text.push_str(text);
            last.byte_range.end = job.text.len().into();
            return;
        }
    }
    job.append(
        text,
        0.0,
        TextFormat {
            font_id: font_id.clone(),
            color,
            ..Default::default()
        },
    );
}

/// Builds a syntax-highlighted `LayoutJob` for SQL text.
/// Every byte of `text` is appended in-order so cursor positions match 1:1.
pub fn highlight_sql(text: &str, font_id: FontId, palette: &Palette, wrap_width: f32) -> LayoutJob {
    let mut job = LayoutJob::default();
    job.wrap.max_width = wrap_width;

    let bytes = text.as_bytes();
    let len = bytes.len();
    let mut i = 0;

    while i < len {
        let b = bytes[i];

        // Line comment: -- ... \n
        if b == b'-' && i + 1 < len && bytes[i + 1] == b'-' {
            let start = i;
            i += 2;
            while i < len && bytes[i] != b'\n' {
                i += 1;
            }
            append_span(&mut job, &text[start..i], &font_id, palette.sql_comment);
            continue;
        }

        // Block comment: /* ... */
        if b == b'/' && i + 1 < len && bytes[i + 1] == b'*' {
            let start = i;
            i += 2;
            while i + 1 < len && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                i += 1;
            }
            if i + 1 < len {
                i += 2;
            } else {
                i = len;
            }
            append_span(&mut job, &text[start..i], &font_id, palette.sql_comment);
            continue;
        }

        // Single-quoted string literal: '...' (with '' escape)
        if b == b'\'' {
            let start = i;
            i += 1;
            while i < len {
                if bytes[i] == b'\'' {
                    i += 1;
                    if i < len && bytes[i] == b'\'' {
                        i += 1;
                        continue;
                    }
                    break;
                }
                i += 1;
            }
            append_span(&mut job, &text[start..i], &font_id, palette.sql_string);
            continue;
        }

        // Double-quoted identifier: "..."
        if b == b'"' {
            let start = i;
            i += 1;
            while i < len {
                if bytes[i] == b'"' {
                    i += 1;
                    if i < len && bytes[i] == b'"' {
                        i += 1;
                        continue;
                    }
                    break;
                }
                i += 1;
            }
            append_span(&mut job, &text[start..i], &font_id, palette.sql_identifier);
            continue;
        }

        // Numeric literal
        if b.is_ascii_digit() {
            let start = i;
            i += 1;
            while i < len
                && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'.' || bytes[i] == b'_')
            {
                i += 1;
            }
            append_span(&mut job, &text[start..i], &font_id, palette.sql_number);
            continue;
        }

        // Word (keyword or identifier)
        if b.is_ascii_alphabetic() || b == b'_' {
            let start = i;
            i += 1;
            while i < len && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                i += 1;
            }
            let word = &text[start..i];
            let color = if is_keyword(word) {
                palette.sql_keyword
            } else {
                palette.text_primary
            };
            append_span(&mut job, word, &font_id, color);
            continue;
        }

        // Operators and SQL punctuation
        if matches!(
            b,
            b'=' | b'<' | b'>' | b'!' | b'+' | b'-' | b'*' | b'/' | b'%' | b'|' | b':' | b';'
        ) {
            let start = i;
            i += 1;
            append_span(&mut job, &text[start..i], &font_id, palette.sql_operator);
            continue;
        }

        // Whitespace, parentheses, commas, or multi-byte UTF-8 characters
        let start = i;
        let ch = text[i..].chars().next().unwrap();
        i += ch.len_utf8();
        append_span(&mut job, &text[start..i], &font_id, palette.text_primary);
    }

    job
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keyword_table_is_sorted() {
        for pair in SQL_KEYWORDS.windows(2) {
            assert!(
                pair[0] < pair[1],
                "SQL_KEYWORDS not sorted: {} >= {}",
                pair[0],
                pair[1]
            );
        }
    }

    #[test]
    fn highlight_preserves_exact_text_and_utf8() {
        let sql = "-- Comentario con acentos: áéíóú\n\
                   /* bloque */\n\
                   SELECT \"usuario\", 'hola ''mundo''', 42, 3.14 FROM usuarios WHERE id >= 1;";
        let palette = Palette::dark();
        let job = highlight_sql(sql, FontId::monospace(13.0), &palette, f32::INFINITY);

        assert_eq!(job.text, sql);
        let mut covered = 0;
        for section in &job.sections {
            assert_eq!(section.byte_range.start.0, covered);
            covered = section.byte_range.end.0;
        }
        assert_eq!(covered, sql.len());
        assert!(job
            .sections
            .iter()
            .any(|s| s.format.color == palette.sql_keyword));
        assert!(job
            .sections
            .iter()
            .any(|s| s.format.color == palette.sql_string));
        assert!(job
            .sections
            .iter()
            .any(|s| s.format.color == palette.sql_comment));
        assert!(job
            .sections
            .iter()
            .any(|s| s.format.color == palette.sql_number));
    }
}
