use std::ops::Range;

use dbcraft_core::services::sql_lexer::{tokenize_for, Token, TokenKind};
use dbcraft_core::EngineKind;

use crate::statements::Statements;
use crate::text::{unquote, Text};

/// The statement being written, with an empty token where the cursor is.
pub(crate) struct Cursor<'a> {
    pub(crate) text: Text<'a>,
    /// Position of the empty token.
    pub(crate) hole: usize,
    /// What has been written so far of the name under the cursor, without quotes.
    pub(crate) partial: String,
    pub(crate) is_quoted: bool,
    pub(crate) literal: Option<Literal>,
    /// Bytes of the whole word under the cursor.
    pub(crate) replace: Range<usize>,
}

/// The cursor is inside a text in single quotes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Literal {
    /// Its closing quote is already there.
    pub(crate) is_closed: bool,
}

/// Finds the statement and the word under the cursor. `None` inside comments, numbers and the
/// strings that are not a plain `'...'`, where there is nothing to complete.
pub(crate) fn locate<'a>(
    sql: &'a str,
    cursor: usize,
    engine: EngineKind,
    known: &mut Statements,
) -> Option<Cursor<'a>> {
    let mut cursor = cursor.min(sql.len());
    while !sql.is_char_boundary(cursor) {
        cursor -= 1;
    }
    let (mut tokens, before) = known.around(sql, cursor, engine);
    // First token that is not completely behind the cursor.
    let mut at = tokens.partition_point(|t| t.end < cursor);
    let mut word = cursor..cursor;
    let mut is_quoted = false;
    let mut literal = None;
    match tokens.get(at).filter(|t| t.start < cursor).copied() {
        None => {
            if is_comment(
                sql,
                at.checked_sub(1).map_or(before, |i| tokens[i].end),
                cursor,
                engine,
            ) {
                return None;
            }
        }
        Some(token) => match token.kind {
            TokenKind::StringLiteral => {
                let is_closed = is_closed(token.text(sql), engine);
                if cursor == token.end && is_closed {
                    at += 1;
                } else if token.text(sql).starts_with('\'') {
                    let is_whole = is_closed && ends_here(&sql[cursor..token.end]);
                    let start = token.start + 1;
                    word = if is_whole {
                        tokens.remove(at);
                        start..token.end - 1
                    } else {
                        cut(sql, &mut tokens, at, cursor, engine);
                        start..cursor
                    };
                    literal = Some(Literal {
                        is_closed: is_whole,
                    });
                } else {
                    return None;
                }
            }
            TokenKind::Word => {
                if token.text(sql).starts_with(|c: char| c.is_ascii_digit()) {
                    return None;
                }
                word = token.start..token.end;
                tokens.remove(at);
            }
            TokenKind::QuotedIdent => {
                let is_closed = is_closed(token.text(sql), engine);
                if cursor == token.end && is_closed {
                    at += 1;
                } else {
                    is_quoted = true;
                    if is_closed && ends_here(&sql[cursor..token.end]) {
                        word = token.start..token.end;
                        tokens.remove(at);
                    } else {
                        word = token.start..cursor;
                        cut(sql, &mut tokens, at, cursor, engine);
                    }
                }
            }
            // Symbols are a single byte, so the cursor is right after it.
            TokenKind::Symbol => at += 1,
        },
    }

    tokens.insert(
        at,
        Token {
            kind: TokenKind::Symbol,
            start: cursor,
            end: cursor,
        },
    );
    let written = &sql[word.start..cursor];
    Some(Cursor {
        partial: match literal {
            Some(_) => written.replace("''", "'"),
            None if is_quoted => unquote(written),
            None => written.to_string(),
        },
        literal,
        text: Text::from_tokens(sql, tokens, engine),
        hole: at,
        is_quoted,
        replace: word,
    })
}

/// Replaces the token at `at`, which nobody has closed yet, and what follows with what is after
/// the cursor: the closing quote that was found opens something else.
fn cut(sql: &str, tokens: &mut Vec<Token>, at: usize, cursor: usize, engine: EngineKind) {
    tokens.truncate(at);
    let rest = Statements::default().around(&sql[cursor..], 0, engine).0;
    tokens.extend(rest.into_iter().map(|t| Token {
        start: t.start + cursor,
        end: t.end + cursor,
        ..t
    }));
}

/// Whether what comes after it is still code.
fn is_closed(token: &str, engine: EngineKind) -> bool {
    tokenize_for(&format!("{token} x"), engine).len() == 2
}

/// Between two tokens there are only blanks and comments, so a letter there is either a token or
/// part of a comment.
fn is_comment(sql: &str, from: usize, cursor: usize, engine: EngineKind) -> bool {
    let gap = &sql[from..cursor];
    !gap.trim_start().is_empty() && tokenize_for(&format!("{gap}x"), engine).len() != 1
}

/// Whether the quote at the end of `rest` closes what is before the cursor. If it had not been
/// closed yet, that quote would be the one that opens something else.
fn ends_here(rest: &str) -> bool {
    let text = &rest[..rest.len() - 1];
    text.chars()
        .all(|c| c.is_alphanumeric() || "_ -$".contains(c))
        && !text.starts_with(' ')
        && !text.ends_with(' ')
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The statement with `^` in the place of the empty token, the partial word and its range.
    fn at(marked: &str, engine: EngineKind) -> Option<(String, String, Range<usize>)> {
        let cursor = marked.find('|').unwrap();
        let sql = marked.replacen('|', "", 1);
        let found = locate(&sql, cursor, engine, &mut Statements::default())?;
        let words: Vec<_> = (0..found.text.len())
            .map(|i| match i == found.hole {
                true => "^",
                false => found.text.raw(i),
            })
            .collect();
        Some((
            words.join(" "),
            found.partial.clone(),
            found.replace.clone(),
        ))
    }

    #[test]
    fn finds_the_statement_and_the_word() {
        for (marked, words, partial, range) in [
            ("select 1; se|l x; b", "^ x", "se", 10..13),
            ("a;|b", "^ b", "", 2..2),
            ("a b;  |", "^", "", 6..6),
            ("a /* x */ |", "a ^", "", 10..10),
            ("a -- x\n|", "a ^", "", 7..7),
            ("a.|\nfrom", "a . ^ from", "", 2..2),
            ("'x'|", "'x' ^", "", 3..3),
            ("\"Or|der\" x", "^ x", "Or", 0..7),
            ("\"Or| from \"T\"", "^ from \"T\"", "Or", 0..3),
            ("\"a\"|", "\"a\" ^", "", 3..3),
            ("se|", "^", "se", 0..2),
            ("a = '|' b", "a = ^ b", "", 5..5),
            ("a = 'x|y' b", "a = ^ b", "x", 5..7),
            ("a = 'it''s|", "a = ^", "it's", 5..10),
            ("a = 'x| or b = 'c'", "a = ^ or b = 'c'", "x", 5..6),
        ] {
            let expected = (words.to_string(), partial.to_string(), range);
            assert_eq!(at(marked, EngineKind::Postgres), Some(expected), "{marked}");
        }
    }

    #[test]
    fn there_is_nothing_to_complete_in_comments_strings_and_numbers() {
        for marked in [
            "a -- x|",
            "a -- |x\n b",
            "/* | */",
            "/* |",
            "/|* */",
            "$$ a| $$",
            "$$|",
            "E'\\'|",
            "1|",
            "12.5|",
            "a -|- b",
        ] {
            assert_eq!(at(marked, EngineKind::Postgres), None, "{marked}");
        }
    }

    #[test]
    fn sqlite_has_other_quotes() {
        for (marked, words, partial, range) in [
            ("[my table] |", "[my table] ^", "", 11..11),
            ("a [my ta|ble] b", "a ^ b", "my ta", 2..12),
            ("a [my ta|\nb", "a ^ b", "my ta", 2..8),
            ("`x` `y|", "`x` ^", "y", 4..6),
        ] {
            let expected = (words.to_string(), partial.to_string(), range);
            assert_eq!(at(marked, EngineKind::Sqlite), Some(expected), "{marked}");
        }
    }
}
