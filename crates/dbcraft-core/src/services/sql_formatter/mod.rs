//! Cautious SQL formatter. It only changes the case of keywords and the white space between
//! tokens, and checks its own output: when in doubt it gives up instead of altering the SQL.

mod keywords;
mod layout;
mod pieces;

use std::ops::Range;

use crate::domain::EngineKind;
use crate::services::sql_splitter::split_statements;
use layout::layout_statement;
use pieces::{scan, Piece, PieceKind};

/// Formats a whole script. `None` means that it could not be done without risk.
pub fn format_sql(sql: &str, engine: EngineKind) -> Option<String> {
    let pieces = scan(sql, engine)?;
    let mut out = String::with_capacity(sql.len() + sql.len() / 4);

    for statement in pieces.split_inclusive(|p| p.is_symbol(";")) {
        if is_query(statement) {
            layout_statement(statement, &mut out);
        } else {
            // DDL, functions and utility commands keep the shape their author gave them.
            for piece in statement {
                out.push_str(piece.gap);
                out.push_str(&piece.cased());
            }
        }
    }
    let end = pieces.last().map_or(0, |p| p.end);
    if sql[end..].contains('\n') {
        out.push('\n');
    }
    same_code(sql, &out, engine).then_some(out)
}

/// Formats the statements that `range` touches, and returns the bytes to replace with the result.
pub fn format_statements_in(
    sql: &str,
    range: Range<usize>,
    engine: EngineKind,
) -> Option<(Range<usize>, String)> {
    let statements = split_statements(sql, engine);
    let touched = || {
        statements
            .iter()
            .filter(|s| s.start < range.end && range.start < s.end)
    };
    let whole = touched().next()?.start..touched().next_back()?.end;
    let formatted = format_sql(&sql[whole.clone()], engine)?;
    Some((whole, formatted))
}

fn is_query(statement: &[Piece<'_>]) -> bool {
    statement
        .iter()
        .find(|p| !p.is_comment() && !p.is_symbol("("))
        .is_some_and(|p| {
            [
                "SELECT", "WITH", "INSERT", "UPDATE", "DELETE", "VALUES", "REPLACE",
            ]
            .iter()
            .any(|w| p.is_word(w))
        })
}

/// The same tokens and comments, glued or apart just as they were.
fn same_code(before: &str, after: &str, engine: EngineKind) -> bool {
    let (Some(a), Some(b)) = (scan(before, engine), scan(after, engine)) else {
        return false;
    };
    let same_text = |x: &Piece<'_>, y: &Piece<'_>| {
        x.kind == y.kind
            && if x.keyword {
                x.text.eq_ignore_ascii_case(y.text)
            } else {
                x.text == y.text
            }
    };
    let free =
        |p: &Piece<'_>| p.is_comment() || [",", "(", ")", ";"].iter().any(|s| p.is_symbol(s));
    let same_glue = |i: usize| {
        i == 0
            || free(&a[i])
            || free(&a[i - 1])
            || a[i].gap.is_empty() == b[i].gap.is_empty()
                // `'a'` and `'b'` on different lines are a single string.
                && (a[i].kind != PieceKind::String
                    || a[i - 1].kind != PieceKind::String
                    || a[i].gap.contains('\n') == b[i].gap.contains('\n'))
    };
    a.len() == b.len() && (0..a.len()).all(|i| same_text(&a[i], &b[i]) && same_glue(i))
}

#[cfg(test)]
mod tests;
