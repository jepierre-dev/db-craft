use std::borrow::Cow;
use std::ops::Range;

use super::keywords;
use crate::domain::EngineKind;
use crate::services::sql_lexer::{
    skip_block_comment, skip_line_comment, tokenize_for, Token, TokenKind,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum PieceKind {
    Word,
    String,
    QuotedIdent,
    Symbol,
    /// `[...]` or a backticked name, copied as is: SQLite allows any text inside.
    Verbatim,
    LineComment,
    BlockComment,
}

/// A token or comment together with the white space before it.
#[derive(Debug, Clone, Copy)]
pub(super) struct Piece<'a> {
    pub kind: PieceKind,
    pub text: &'a str,
    pub gap: &'a str,
    pub end: usize,
    pub keyword: bool,
}

impl<'a> Piece<'a> {
    pub fn is_comment(&self) -> bool {
        matches!(self.kind, PieceKind::LineComment | PieceKind::BlockComment)
    }

    pub fn is_symbol(&self, expected: &str) -> bool {
        self.kind == PieceKind::Symbol && self.text == expected
    }

    pub fn is_word(&self, expected: &str) -> bool {
        self.kind == PieceKind::Word && self.text.eq_ignore_ascii_case(expected)
    }

    pub fn is_any_word(&self, expected: &[&str]) -> bool {
        expected.iter().any(|w| self.is_word(w))
    }

    pub fn cased(&self) -> Cow<'a, str> {
        if self.keyword {
            Cow::Owned(self.text.to_ascii_uppercase())
        } else {
            Cow::Borrowed(self.text)
        }
    }
}

/// Splits the SQL without losing a byte: gaps plus texts add up to the original, except for the
/// final white space. `None` when quotes inside a bracketed name make the reading ambiguous.
pub(super) fn scan(sql: &str, engine: EngineKind) -> Option<Vec<Piece<'_>>> {
    let tokens = tokenize_for(sql, engine);
    let mut pieces = Vec::with_capacity(tokens.len());
    let mut end = 0;
    let mut i = 0;
    while i < tokens.len() {
        let token = tokens[i];
        end = push_comments(sql, end..token.start, engine, &mut pieces);
        let (kind, last) = match token.kind {
            TokenKind::Word => (PieceKind::Word, i),
            TokenKind::StringLiteral => (PieceKind::String, i),
            TokenKind::QuotedIdent => (PieceKind::QuotedIdent, i),
            TokenKind::Symbol => match token.text(sql) {
                "[" | "`" => (PieceKind::Verbatim, closing(sql, &tokens, i)?),
                _ => (PieceKind::Symbol, i),
            },
        };
        let token_end = tokens[last].end;
        pieces.push(Piece {
            kind,
            text: &sql[token.start..token_end],
            gap: &sql[end..token.start],
            end: token_end,
            keyword: false,
        });
        end = token_end;
        i = last + 1;
    }
    push_comments(sql, end..sql.len(), engine, &mut pieces);
    keywords::mark(&mut pieces);
    Some(pieces)
}

fn closing(sql: &str, tokens: &[Token], open: usize) -> Option<usize> {
    let backtick = tokens[open].is_symbol(sql, "`");
    let close = if backtick { "`" } else { "]" };
    let rest = &sql[tokens[open].end..];
    let inside = &rest[..rest.find(close)?];
    let paired = |quote: char| inside.matches(quote).count().is_multiple_of(2);
    if !paired('\'') || !paired('"') {
        return None;
    }
    let mut depth = 1;
    for (i, token) in tokens.iter().enumerate().skip(open + 1) {
        if token.is_symbol(sql, close) {
            depth -= 1;
            if depth == 0 {
                return Some(i);
            }
        } else if token.is_symbol(sql, "[") && !backtick {
            depth += 1;
        }
    }
    None
}

/// Adds the comments between two tokens and returns where the last one ends.
fn push_comments<'a>(
    sql: &'a str,
    between: Range<usize>,
    engine: EngineKind,
    pieces: &mut Vec<Piece<'a>>,
) -> usize {
    let Range {
        start: mut end,
        end: to,
    } = between;
    loop {
        let rest = &sql[end..to];
        let start = end + (rest.len() - rest.trim_ascii_start().len());
        if start >= to {
            return end;
        }
        let (kind, comment_end) = if sql[start..].starts_with("--") {
            let line = skip_line_comment(sql.as_bytes(), start, engine);
            // The `\r` of a `\r\n` belongs to the end of the line.
            let line = match sql.as_bytes().get(line) {
                Some(_) => start + sql[start..line].trim_end_matches('\r').len(),
                None => line,
            };
            (PieceKind::LineComment, line)
        } else {
            let close = skip_block_comment(sql.as_bytes(), start, engine);
            (PieceKind::BlockComment, close)
        };
        pieces.push(Piece {
            kind,
            text: &sql[start..comment_end],
            gap: &sql[end..start],
            end: comment_end,
            keyword: false,
        });
        end = comment_end;
    }
}
