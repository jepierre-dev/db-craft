use crate::domain::EngineKind;

/// Lexical category of a SQL token. Comments and whitespace are never emitted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TokenKind {
    /// Keyword, bare identifier or number.
    Word,
    /// `'...'` in any engine; `E'...'` and `$tag$...$tag$` in PostgreSQL.
    StringLiteral,
    /// `"..."` in any engine; `` `...` `` and `[...]` in SQLite.
    QuotedIdent,
    /// Any other single character (`;`, `(`, `=`...).
    Symbol,
}

/// A token expressed as a byte range over the original SQL text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Token {
    pub kind: TokenKind,
    pub start: usize,
    pub end: usize,
}

impl Token {
    pub fn text<'a>(&self, sql: &'a str) -> &'a str {
        &sql[self.start..self.end]
    }

    pub fn is_word(&self, sql: &str, expected: &str) -> bool {
        self.kind == TokenKind::Word && self.text(sql).eq_ignore_ascii_case(expected)
    }

    pub fn is_symbol(&self, sql: &str, expected: &str) -> bool {
        self.kind == TokenKind::Symbol && self.text(sql) == expected
    }
}

/// Single source of truth for reading SQL text. Every service that needs to know whether a
/// character is code, string or comment goes through here, so they can never disagree.
///
/// Engines do disagree on where a comment ends, and code taken for a comment runs without anybody
/// noticing. So whatever is going to run is read with the rules of the engine that runs it.
pub fn tokenize_for(sql: &str, engine: EngineKind) -> Vec<Token> {
    tokens(sql, engine).collect()
}

/// For text that does not run, or whose engine is not known. It reads it as PostgreSQL does.
pub fn tokenize(sql: &str) -> Vec<Token> {
    tokenize_for(sql, EngineKind::Postgres)
}

/// The same as `tokenize_for`, one by one, for those that do not need to keep them all.
pub fn tokens(sql: &str, engine: EngineKind) -> impl Iterator<Item = Token> + '_ {
    // SQLite reads nothing after a NUL, not even the end of a comment. PostgreSQL refuses it all.
    let read = match engine {
        EngineKind::Sqlite => sql.find('\0').unwrap_or(sql.len()),
        EngineKind::Postgres => sql.len(),
    };
    let sql = &sql[..read];
    let mut position = 0;
    std::iter::from_fn(move || {
        let token = next_token(sql, position, engine)?;
        position = token.end;
        Some(token)
    })
}

fn next_token(sql: &str, mut i: usize, engine: EngineKind) -> Option<Token> {
    let bytes = sql.as_bytes();
    let len = bytes.len();
    let postgres = engine == EngineKind::Postgres;

    while i < len {
        let start = i;
        let kind = match bytes[i] {
            b if is_space(b) => {
                i += 1;
                continue;
            }
            _ if !postgres && bytes[i..].starts_with(BYTE_ORDER_MARK) => {
                i += BYTE_ORDER_MARK.len();
                continue;
            }
            b'-' if bytes.get(i + 1) == Some(&b'-') => {
                i = skip_line_comment(bytes, i, engine);
                continue;
            }
            b'/' if bytes.get(i + 1) == Some(&b'*') => {
                i = skip_block_comment(bytes, i, engine);
                continue;
            }
            b'\'' => {
                i = skip_quoted(bytes, i, b'\'', false);
                TokenKind::StringLiteral
            }
            b'"' => {
                i = skip_quoted(bytes, i, b'"', false);
                TokenKind::QuotedIdent
            }
            b'`' if !postgres => {
                i = skip_quoted(bytes, i, b'`', false);
                TokenKind::QuotedIdent
            }
            b'[' if !postgres => {
                let close = bytes[i..].iter().position(|b| *b == b']');
                i = close.map_or(len, |close| i + close + 1);
                TokenKind::QuotedIdent
            }
            b'E' | b'e' if postgres && bytes.get(i + 1) == Some(&b'\'') => {
                i = skip_escape_string(bytes, i + 1);
                TokenKind::StringLiteral
            }
            b'$' if postgres => match dollar_tag_end(bytes, i) {
                Some(after_open) => {
                    let tag = &sql[i..after_open];
                    i = sql[after_open..]
                        .find(tag)
                        .map_or(len, |rel| after_open + rel + tag.len());
                    TokenKind::StringLiteral
                }
                None => {
                    i += 1;
                    TokenKind::Symbol
                }
            },
            b if is_word_byte(b) => {
                // `1$$a$$` is a number and a string.
                let is_name = !b.is_ascii_digit();
                while i < len && (is_word_byte(bytes[i]) || is_name && bytes[i] == b'$') {
                    i += 1;
                }
                TokenKind::Word
            }
            _ => {
                i += 1;
                TokenKind::Symbol
            }
        };
        return Some(Token {
            kind,
            start,
            end: i,
        });
    }

    None
}

/// Bare words that open the statement, in uppercase and ignoring any comments before them.
pub fn leading_keywords(sql: &str, engine: EngineKind) -> Vec<String> {
    tokenize_for(sql, engine)
        .iter()
        .take_while(|t| t.kind == TokenKind::Word)
        .map(|t| t.text(sql).to_ascii_uppercase())
        .collect()
}

/// True when whatever is written right after `prefix` is code: not a string, a quoted
/// identifier nor a comment.
pub fn ends_in_code(prefix: &str) -> bool {
    // A character that is always a token of its own, unless something swallows it.
    let probe = format!("{prefix}\0");
    tokenize(&probe)
        .last()
        .is_some_and(|t| t.kind == TokenKind::Symbol && t.start == prefix.len())
}

const BYTE_ORDER_MARK: &[u8] = b"\xEF\xBB\xBF";

/// The standard library leaves out the vertical tab, which both engines take for a space.
fn is_space(b: u8) -> bool {
    b.is_ascii_whitespace() || b == b'\x0b'
}

fn is_word_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b >= 0x80
}

fn skip_quoted(bytes: &[u8], open: usize, quote: u8, backslash_escapes: bool) -> usize {
    let mut i = open + 1;
    while i < bytes.len() {
        if backslash_escapes && bytes[i] == b'\\' {
            i += 2;
        } else if bytes[i] == quote {
            if bytes.get(i + 1) == Some(&quote) {
                i += 2;
            } else {
                return i + 1;
            }
        } else {
            i += 1;
        }
    }
    bytes.len()
}

/// The end of `E'...'`, whose quote is at `open`. A string can go on after a line break, with
/// another quote, and the backslashes still escape there.
fn skip_escape_string(bytes: &[u8], mut open: usize) -> usize {
    loop {
        let end = skip_quoted(bytes, open, b'\'', true);
        match continuation(bytes, end) {
            Some(quote) => open = quote,
            None => return end,
        }
    }
}

/// The quote that continues the string closed right before `i`: between them there are only
/// blanks and line comments, with at least one line break.
fn continuation(bytes: &[u8], mut i: usize) -> Option<usize> {
    let mut has_break = false;
    loop {
        match *bytes.get(i)? {
            b'\'' => return has_break.then_some(i),
            b'-' if bytes.get(i + 1) == Some(&b'-') => {
                i = skip_line_comment(bytes, i, EngineKind::Postgres);
            }
            b if is_space(b) => {
                has_break |= matches!(b, b'\n' | b'\r');
                i += 1;
            }
            _ => return None,
        }
    }
}

/// PostgreSQL ends the comment at any end of line, even a lone carriage return. SQLite only at a
/// line feed. What ends it is not part of it.
pub(crate) fn skip_line_comment(bytes: &[u8], open: usize, engine: EngineKind) -> usize {
    let ends = |b: &u8| *b == b'\n' || (*b == b'\r' && engine == EngineKind::Postgres);
    let length = bytes[open..].iter().position(ends);
    length.map_or(bytes.len(), |length| open + length)
}

/// A comment inside another only counts in PostgreSQL. In SQLite the first `*/` ends it.
pub(crate) fn skip_block_comment(bytes: &[u8], open: usize, engine: EngineKind) -> usize {
    let mut i = open + 2;
    let mut depth = 1usize;
    while i < bytes.len() && depth > 0 {
        match (bytes[i], bytes.get(i + 1)) {
            (b'/', Some(b'*')) if engine == EngineKind::Postgres => {
                depth += 1;
                i += 2;
            }
            (b'*', Some(b'/')) => {
                depth -= 1;
                i += 2;
            }
            _ => i += 1,
        }
    }
    i.min(bytes.len())
}

/// Returns the offset right after an opening `$tag$`, or `None` for `$1` style parameters.
fn dollar_tag_end(bytes: &[u8], start: usize) -> Option<usize> {
    let mut j = start + 1;
    if bytes.get(j).is_some_and(u8::is_ascii_digit) {
        return None;
    }
    while let Some(&b) = bytes.get(j) {
        if b == b'$' {
            return Some(j + 1);
        }
        if !is_word_byte(b) {
            return None;
        }
        j += 1;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texts(sql: &str) -> Vec<&str> {
        tokenize(sql).iter().map(|t| t.text(sql)).collect()
    }

    #[test]
    fn skips_comments_and_keeps_literals_whole() {
        assert_eq!(
            texts("/* a; */ SELECT 'x; -- y' -- z\n, \"col;1\""),
            vec!["SELECT", "'x; -- y'", ",", "\"col;1\""]
        );
    }

    #[test]
    fn escape_strings_do_not_end_at_a_backslashed_quote() {
        let sql = r"SELECT E'a\'; DROP TABLE t; --' AS x";
        assert_eq!(
            texts(sql),
            vec!["SELECT", r"E'a\'; DROP TABLE t; --'", "AS", "x"]
        );
    }

    #[test]
    fn positional_parameters_are_not_dollar_quotes() {
        assert_eq!(texts("$1;$2"), vec!["$", "1", ";", "$", "2"]);
    }

    #[test]
    fn unterminated_input_never_panics() {
        for sql in ["'abc", "\"abc", "/* abc", "$a$ abc", r"E'abc\", "$", "ñ'é"] {
            let _ = tokenize(sql);
        }
    }

    #[test]
    fn tells_code_from_strings_and_comments() {
        for prefix in [
            "", "SELECT ", "'a'", "'a' ", "-- x\n", "/* x */", "$$x$$", "a -",
        ] {
            assert!(ends_in_code(prefix), "{prefix}");
        }
        for prefix in ["'a", "'it''s", "\"a", "-- x", "/* x", "$$x", r"E'\'"] {
            assert!(!ends_in_code(prefix), "{prefix}");
        }
    }

    #[test]
    fn each_engine_ends_its_comments_in_its_own_way() {
        use EngineKind::{Postgres, Sqlite};
        for (sql, engine, code) in [
            ("a -- b\rc", Postgres, "a c"),
            ("a -- b\rc", Sqlite, "a"),
            ("a -- b\r\nc", Postgres, "a c"),
            ("a -- b\r\nc", Sqlite, "a c"),
            ("a -- b\x0b\x0cc", Postgres, "a"),
            ("a /* /* */ b */ c", Postgres, "a c"),
            ("a /* /* */ b -- */ c", Sqlite, "a b"),
            ("a /*/ b */ c", Sqlite, "a c"),
            ("a /* b", Sqlite, "a"),
            // After a NUL there is nothing, not even the line where the comment would end.
            ("a -- b\0\nc", Sqlite, "a"),
            ("a \0 b", Sqlite, "a"),
        ] {
            let words: Vec<_> = tokenize_for(sql, engine)
                .iter()
                .map(|t| t.text(sql))
                .collect();
            assert_eq!(words.join(" "), code, "{engine}: {sql:?}");
        }
    }

    #[test]
    fn each_engine_has_its_own_quotes() {
        use EngineKind::{Postgres, Sqlite};
        for (sql, engine, code) in [
            ("[a'b] c -- '", Sqlite, "[a'b]|c"),
            ("[a;\nb]c]", Sqlite, "[a;\nb]|c|]"),
            ("`a``'b`c", Sqlite, "`a``'b`|c"),
            ("a[1] b", Postgres, "a|[|1|]|b"),
            ("e'\\' c", Sqlite, "e|'\\'|c"),
            ("$a$ ; $a$", Sqlite, "$|a$|;|$|a$"),
            ("$a$ ; $a$", Postgres, "$a$ ; $a$"),
            ("a$$ ; $$", Postgres, "a$$|;|$$"),
            ("1$$ ; $$", Postgres, "1|$$ ; $$"),
            ("n'\\' b", Postgres, "n|'\\'|b"),
            ("u&'\\' b", Postgres, "u|&|'\\'|b"),
        ] {
            let words: Vec<_> = tokenize_for(sql, engine)
                .iter()
                .map(|t| t.text(sql))
                .collect();
            assert_eq!(words.join("|"), code, "{engine}: {sql:?}");
        }
    }

    #[test]
    fn a_string_with_escapes_goes_on_after_a_line_break() {
        for between in ["\n", "\r", " \x0b\n\x0c", " -- c\n", "\n -- c\r\n-- d\n\t"] {
            let sql = format!("E'a'{between}'\\'' b");
            assert_eq!(texts(&sql).len(), 2, "{sql:?}");
            // Without escapes, the backslash is one more character.
            assert_eq!(texts(&format!("'a'{between}'\\' b")).len(), 3);
        }
        for between in ["", " ", " /* c */\n", "\n/* c */", " x\n"] {
            let sql = format!("E'a' {between}'\\'");
            assert!(texts(&sql).len() > 1, "{sql:?}");
        }
    }

    #[test]
    fn whatever_an_engine_takes_for_a_space_is_one() {
        for engine in [EngineKind::Postgres, EngineKind::Sqlite] {
            assert_eq!(tokenize_for("a \x0b\x0cb", engine).len(), 2);
        }
        let mark = "\u{feff}drop";
        assert_eq!(leading_keywords(mark, EngineKind::Sqlite), ["DROP"]);
        // For PostgreSQL it is a letter.
        assert_eq!(leading_keywords(mark, EngineKind::Postgres).len(), 1);
        assert_ne!(leading_keywords(mark, EngineKind::Postgres), ["DROP"]);
    }

    #[test]
    fn leading_keywords_ignore_comments() {
        assert_eq!(
            leading_keywords("-- nota\n/* x */ rollback to a;", EngineKind::Sqlite),
            vec!["ROLLBACK", "TO", "A"]
        );
        assert!(leading_keywords("  -- nada", EngineKind::Sqlite).is_empty());
    }
}
