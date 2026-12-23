/// A single SQL statement extracted from a multi-statement script, with byte offsets.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SqlStatement<'a> {
    pub sql: &'a str,
    pub start: usize,
    pub end: usize,
}

/// Splits a SQL script into individual non-empty statements while respecting:
/// - single-quoted strings (`'...'` with `''` escapes)
/// - double-quoted identifiers (`"..."` with `""` escapes)
/// - line comments (`-- ...\n`)
/// - block comments (`/* ... */`, including nested comments)
/// - PostgreSQL dollar-quoted strings (`$$...$$`, `$tag$...$tag$`)
pub fn split_statements(input: &str) -> Vec<SqlStatement<'_>> {
    let bytes = input.as_bytes();
    let len = bytes.len();
    let mut i = 0;
    let mut stmt_start = 0;
    let mut statements = Vec::new();

    while i < len {
        match bytes[i] {
            b'\'' => {
                i += 1;
                while i < len {
                    if bytes[i] == b'\'' {
                        if i + 1 < len && bytes[i + 1] == b'\'' {
                            i += 2;
                        } else {
                            i += 1;
                            break;
                        }
                    } else {
                        i += 1;
                    }
                }
            }
            b'"' => {
                i += 1;
                while i < len {
                    if bytes[i] == b'"' {
                        if i + 1 < len && bytes[i + 1] == b'"' {
                            i += 2;
                        } else {
                            i += 1;
                            break;
                        }
                    } else {
                        i += 1;
                    }
                }
            }
            b'-' if i + 1 < len && bytes[i + 1] == b'-' => {
                i += 2;
                while i < len && bytes[i] != b'\n' {
                    i += 1;
                }
            }
            b'/' if i + 1 < len && bytes[i + 1] == b'*' => {
                i += 2;
                let mut depth = 1usize;
                while i < len && depth > 0 {
                    if i + 1 < len && bytes[i] == b'/' && bytes[i + 1] == b'*' {
                        depth += 1;
                        i += 2;
                    } else if i + 1 < len && bytes[i] == b'*' && bytes[i + 1] == b'/' {
                        depth -= 1;
                        i += 2;
                    } else {
                        i += 1;
                    }
                }
            }
            b'$' => {
                if let Some((tag, after_open)) = parse_dollar_tag(input, i) {
                    i = after_open;
                    if let Some(rel_close) = input[i..].find(tag) {
                        i += rel_close + tag.len();
                    } else {
                        i = len;
                    }
                } else {
                    i += 1;
                }
            }
            b';' => {
                push_trimmed(input, stmt_start, i, &mut statements);
                i += 1;
                stmt_start = i;
            }
            _ => {
                i += 1;
            }
        }
    }

    push_trimmed(input, stmt_start, len, &mut statements);
    statements
}

/// Returns the SQL statement containing `cursor_byte_offset` (or the nearest preceding statement).
pub fn statement_at_offset(input: &str, cursor_byte_offset: usize) -> Option<SqlStatement<'_>> {
    let stmts = split_statements(input);
    if stmts.is_empty() {
        return None;
    }

    let clamped = cursor_byte_offset.min(input.len());

    if let Some(stmt) = stmts
        .iter()
        .find(|s| clamped >= s.start && clamped <= s.end)
    {
        return Some(stmt.clone());
    }

    if let Some(stmt) = stmts.iter().rev().find(|s| s.end <= clamped) {
        return Some(stmt.clone());
    }

    stmts.into_iter().next()
}

fn parse_dollar_tag(input: &str, start: usize) -> Option<(&str, usize)> {
    let bytes = input.as_bytes();
    if bytes.get(start) != Some(&b'$') {
        return None;
    }
    let mut j = start + 1;
    while j < bytes.len() {
        let b = bytes[j];
        if b == b'$' {
            return Some((&input[start..=j], j + 1));
        }
        if !(b.is_ascii_alphanumeric() || b == b'_') {
            return None;
        }
        j += 1;
    }
    None
}

fn push_trimmed<'a>(
    input: &'a str,
    raw_start: usize,
    raw_end: usize,
    out: &mut Vec<SqlStatement<'a>>,
) {
    if raw_start >= raw_end {
        return;
    }
    let slice = &input[raw_start..raw_end];
    let leading_ws = slice.len() - slice.trim_start().len();
    let trimmed = slice.trim();
    if trimmed.is_empty() || is_only_comments(trimmed) {
        return;
    }
    let start = raw_start + leading_ws;
    let end = start + trimmed.len();
    out.push(SqlStatement {
        sql: &input[start..end],
        start,
        end,
    });
}

fn is_only_comments(s: &str) -> bool {
    let bytes = s.as_bytes();
    let len = bytes.len();
    let mut i = 0;
    while i < len {
        if bytes[i].is_ascii_whitespace() {
            i += 1;
        } else if i + 1 < len && bytes[i] == b'-' && bytes[i + 1] == b'-' {
            i += 2;
            while i < len && bytes[i] != b'\n' {
                i += 1;
            }
        } else if i + 1 < len && bytes[i] == b'/' && bytes[i + 1] == b'*' {
            i += 2;
            let mut depth = 1usize;
            while i < len && depth > 0 {
                if i + 1 < len && bytes[i] == b'/' && bytes[i + 1] == b'*' {
                    depth += 1;
                    i += 2;
                } else if i + 1 < len && bytes[i] == b'*' && bytes[i + 1] == b'/' {
                    depth -= 1;
                    i += 2;
                } else {
                    i += 1;
                }
            }
        } else {
            return false;
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_basic_statements_and_ignores_trailing_comments() {
        let sql = "SELECT 1; SELECT 2; -- trailing comment";
        let stmts = split_statements(sql);
        assert_eq!(stmts.len(), 2);
        assert_eq!(stmts[0].sql, "SELECT 1");
        assert_eq!(stmts[1].sql, "SELECT 2");
    }

    #[test]
    fn respects_strings_and_comments_with_semicolons() {
        let sql = r#"
            -- comment; with semicolon
            SELECT 'hello; world' AS greeting, 'it''s; fine';
            /* block; /* nested; */ comment */
            SELECT 42;
        "#;
        let stmts = split_statements(sql);
        assert_eq!(stmts.len(), 2);
        assert!(stmts[0].sql.contains("'hello; world'"));
        assert!(stmts[1].sql.ends_with("SELECT 42"));
    }

    #[test]
    fn respects_postgres_dollar_quoting() {
        let sql = r#"
            CREATE FUNCTION foo() RETURNS void AS $fn$
            BEGIN
                PERFORM 1;
                PERFORM 2;
            END;
            $fn$ LANGUAGE plpgsql;
            SELECT foo();
        "#;
        let stmts = split_statements(sql);
        assert_eq!(stmts.len(), 2);
        assert!(stmts[0].sql.starts_with("CREATE FUNCTION"));
        assert_eq!(stmts[1].sql, "SELECT foo()");
    }

    #[test]
    fn finds_statement_at_cursor_offset() {
        let sql = "SELECT 1;\nSELECT 2;\nSELECT 3;";
        let second_pos = sql.find("SELECT 2").unwrap() + 3;
        let stmt = statement_at_offset(sql, second_pos).unwrap();
        assert_eq!(stmt.sql, "SELECT 2");
    }
}
