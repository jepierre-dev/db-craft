/// Lexical category of a SQL token. Comments and whitespace are never emitted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TokenKind {
    /// Keyword, bare identifier or number.
    Word,
    /// `'...'`, `E'...'` or `$tag$...$tag$`.
    StringLiteral,
    /// `"..."` identifier.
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
pub fn tokenize(sql: &str) -> Vec<Token> {
    tokens(sql).collect()
}

/// The same as `tokenize`, one by one, for those that do not need to keep them all.
pub fn tokens(sql: &str) -> impl Iterator<Item = Token> + '_ {
    let mut position = 0;
    std::iter::from_fn(move || {
        let token = next_token(sql, position)?;
        position = token.end;
        Some(token)
    })
}

fn next_token(sql: &str, mut i: usize) -> Option<Token> {
    let bytes = sql.as_bytes();
    let len = bytes.len();

    while i < len {
        let start = i;
        let kind = match bytes[i] {
            b if b.is_ascii_whitespace() => {
                i += 1;
                continue;
            }
            b'-' if bytes.get(i + 1) == Some(&b'-') => {
                while i < len && bytes[i] != b'\n' {
                    i += 1;
                }
                continue;
            }
            b'/' if bytes.get(i + 1) == Some(&b'*') => {
                i = skip_block_comment(bytes, i);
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
            b'E' | b'e' if bytes.get(i + 1) == Some(&b'\'') => {
                i = skip_quoted(bytes, i + 1, b'\'', true);
                TokenKind::StringLiteral
            }
            b'$' => match dollar_tag_end(bytes, i) {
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
                while i < len && (is_word_byte(bytes[i]) || bytes[i] == b'$') {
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
pub fn leading_keywords(sql: &str) -> Vec<String> {
    tokenize(sql)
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

pub(crate) fn skip_block_comment(bytes: &[u8], open: usize) -> usize {
    let mut i = open + 2;
    let mut depth = 1usize;
    while i < bytes.len() && depth > 0 {
        match (bytes[i], bytes.get(i + 1)) {
            (b'/', Some(b'*')) => {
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
    fn leading_keywords_ignore_comments() {
        assert_eq!(
            leading_keywords("-- nota\n/* x */ rollback to a;"),
            vec!["ROLLBACK", "TO", "A"]
        );
        assert!(leading_keywords("  -- nada").is_empty());
    }
}
