use dbcraft_core::services::sql_lexer::{tokenize, Token, TokenKind};

/// Forward-only reader over the text of a `CREATE` statement. It adds to the shared lexer the
/// `[name]` and `` `name` `` identifiers that only SQLite accepts.
#[derive(Clone, Copy)]
pub(crate) struct Cursor<'a> {
    sql: &'a str,
    tokens: &'a [Token],
}

pub(crate) fn sqlite_tokens(sql: &str) -> Vec<Token> {
    let mut merged: Vec<Token> = Vec::new();
    let mut offset = 0;
    // Whatever is inside those identifiers must not be read as SQL, so lexing restarts after each.
    'restart: loop {
        for token in tokenize(&sql[offset..]) {
            let start = offset + token.start;
            let end = offset + token.end;
            let close = match &sql[start..end] {
                "[" => "]",
                "`" => "`",
                _ => {
                    merged.push(Token {
                        kind: token.kind,
                        start,
                        end,
                    });
                    continue;
                }
            };
            let end = closing(sql, end, close);
            merged.push(Token {
                kind: TokenKind::QuotedIdent,
                start,
                end,
            });
            offset = end;
            continue 'restart;
        }
        return merged;
    }
}

fn closing(sql: &str, mut from: usize, close: &str) -> usize {
    while let Some(found) = sql[from..].find(close) {
        let end = from + found + 1;
        if close == "`" && sql[end..].starts_with('`') {
            from = end + 1;
        } else {
            return end;
        }
    }
    sql.len()
}

impl<'a> Cursor<'a> {
    pub(crate) fn new(sql: &'a str, tokens: &'a [Token]) -> Self {
        Self { sql, tokens }
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.tokens.is_empty()
    }

    pub(crate) fn position(&self) -> usize {
        self.tokens.first().map_or(self.sql.len(), |t| t.start)
    }

    pub(crate) fn at_word(&self, word: &str) -> bool {
        self.tokens
            .first()
            .is_some_and(|t| t.is_word(self.sql, word))
    }

    pub(crate) fn at_symbol(&self, symbol: &str) -> bool {
        self.tokens
            .first()
            .is_some_and(|t| t.is_symbol(self.sql, symbol))
    }

    /// Consumes the given words if all of them come next.
    pub(crate) fn eat(&mut self, words: &str) -> bool {
        let mut ahead = *self;
        for word in words.split(' ') {
            if !ahead.at_word(word) {
                return false;
            }
            ahead.advance();
        }
        *self = ahead;
        true
    }

    pub(crate) fn eat_symbol(&mut self, symbol: &str) -> bool {
        let found = self.at_symbol(symbol);
        if found {
            self.advance();
        }
        found
    }

    pub(crate) fn advance(&mut self) -> Option<&'a str> {
        let (first, rest) = self.tokens.split_first()?;
        self.tokens = rest;
        Some(first.text(self.sql))
    }

    /// Next name without its quotes. SQLite also accepts `'name'` where a name is expected.
    pub(crate) fn name(&mut self) -> Option<String> {
        let kind = self.tokens.first()?.kind;
        if kind == TokenKind::Symbol {
            return None;
        }
        let text = self.advance()?;
        if kind == TokenKind::Word {
            return Some(text.to_string());
        }
        let inner = text.get(1..text.len() - 1)?;
        Some(match text.as_bytes()[0] {
            b'"' => inner.replace("\"\"", "\""),
            b'\'' => inner.replace("''", "'"),
            b'`' => inner.replace("``", "`"),
            _ => inner.to_string(),
        })
    }

    /// Consumes a parenthesized group and returns its content.
    pub(crate) fn group(&mut self) -> Option<Cursor<'a>> {
        if !self.at_symbol("(") {
            return None;
        }
        let mut depth = 0usize;
        for (i, token) in self.tokens.iter().enumerate() {
            if token.is_symbol(self.sql, "(") {
                depth += 1;
            } else if token.is_symbol(self.sql, ")") {
                depth -= 1;
                if depth == 0 {
                    let inner = Cursor::new(self.sql, &self.tokens[1..i]);
                    self.tokens = &self.tokens[i + 1..];
                    return Some(inner);
                }
            }
        }
        None
    }

    /// Splits on the commas that are not inside parentheses.
    pub(crate) fn split_commas(self) -> Vec<Cursor<'a>> {
        let mut parts = Vec::new();
        let (mut depth, mut start) = (0i32, 0);
        for (i, token) in self.tokens.iter().enumerate() {
            match token.text(self.sql) {
                "(" => depth += 1,
                ")" => depth -= 1,
                "," if depth == 0 => {
                    parts.push(Cursor::new(self.sql, &self.tokens[start..i]));
                    start = i + 1;
                }
                _ => {}
            }
        }
        parts.push(Cursor::new(self.sql, &self.tokens[start..]));
        parts
    }

    /// Original text of everything left, without surrounding comments.
    pub(crate) fn text(&self) -> &'a str {
        match (self.tokens.first(), self.tokens.last()) {
            (Some(first), Some(last)) => &self.sql[first.start..last.end],
            _ => "",
        }
    }

    /// Original text consumed since `earlier`, a previous copy of this cursor.
    pub(crate) fn text_since(&self, earlier: &Cursor<'a>) -> &'a str {
        let consumed = earlier.tokens.len() - self.tokens.len();
        Cursor::new(self.sql, &earlier.tokens[..consumed]).text()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn understands_every_quoting_style() {
        let sql = "[a b's] `c``d` \"e\"\"f\" 'g''h' plain";
        let tokens = sqlite_tokens(sql);
        let mut cursor = Cursor::new(sql, &tokens);
        let names: Vec<_> = std::iter::from_fn(|| cursor.name()).collect();
        assert_eq!(names, ["a b's", "c`d", "e\"f", "g'h", "plain"]);
    }

    #[test]
    fn only_splits_on_top_level_commas() {
        let sql = "a DECIMAL(10,2), b CHECK (b IN (1, 2)), -- x, y\n c";
        let tokens = sqlite_tokens(sql);
        let parts: Vec<_> = Cursor::new(sql, &tokens)
            .split_commas()
            .iter()
            .map(Cursor::text)
            .collect();
        assert_eq!(parts, ["a DECIMAL(10,2)", "b CHECK (b IN (1, 2))", "c"]);
    }
}
