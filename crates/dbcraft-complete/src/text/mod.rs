mod keywords;

use keywords::{keyword, SOFT};

use dbcraft_core::services::sql_lexer::{tokenize_for, Token, TokenKind};
use dbcraft_core::EngineKind;

/// Range of positions in `Text`, not of bytes.
pub(crate) type Span = (usize, usize);

/// A piece of SQL ready to walk through: each token, its keyword if it is one, and which
/// parentheses go together. Nothing here assumes that the SQL is right.
pub(crate) struct Text<'a> {
    pub(crate) sql: &'a str,
    pub(crate) engine: EngineKind,
    tokens: Vec<Token>,
    keywords: Vec<&'static str>,
    /// For each `(`, the position of its `)`, or the end if it is missing. Itself otherwise.
    pairs: Vec<usize>,
}

impl<'a> Text<'a> {
    pub(crate) fn new(sql: &'a str, engine: EngineKind) -> Self {
        Self::from_tokens(sql, tokenize_for(sql, engine), engine)
    }

    pub(crate) fn from_tokens(sql: &'a str, tokens: Vec<Token>, engine: EngineKind) -> Self {
        let mut keywords = Vec::with_capacity(tokens.len());
        let mut pairs: Vec<usize> = (0..tokens.len()).collect();
        let mut open = Vec::new();
        for (i, token) in tokens.iter().enumerate() {
            let after_dot = i > 0 && tokens[i - 1].is_symbol(sql, ".");
            keywords.push(match token.kind {
                TokenKind::Word if !after_dot => keyword(token.text(sql)),
                _ => "",
            });
            if token.is_symbol(sql, "(") {
                pairs[i] = tokens.len();
                open.push(i);
            } else if token.is_symbol(sql, ")") {
                if let Some(start) = open.pop() {
                    pairs[start] = i;
                }
            }
        }
        Self {
            sql,
            engine,
            tokens,
            keywords,
            pairs,
        }
    }

    pub(crate) fn len(&self) -> usize {
        self.tokens.len()
    }

    /// In uppercase. Empty if it is anything but a keyword.
    pub(crate) fn keyword(&self, i: usize) -> &'static str {
        self.keywords.get(i).copied().unwrap_or("")
    }

    pub(crate) fn symbol(&self, i: usize) -> &'a str {
        match self.tokens.get(i) {
            Some(token) if token.kind == TokenKind::Symbol => token.text(self.sql),
            _ => "",
        }
    }

    pub(crate) fn is_word(&self, i: usize, word: &str) -> bool {
        self.tokens
            .get(i)
            .is_some_and(|t| t.is_word(self.sql, word))
    }

    /// Exactly as written.
    pub(crate) fn raw(&self, i: usize) -> &'a str {
        self.tokens.get(i).map_or("", |t| t.text(self.sql))
    }

    pub(crate) fn raw_span(&self, (start, end): Span) -> &'a str {
        match (
            self.tokens.get(start),
            end.checked_sub(1).and_then(|i| self.tokens.get(i)),
        ) {
            (Some(first), Some(last)) if start < end => &self.sql[first.start..last.end],
            _ => "",
        }
    }

    /// Position after `i`, or after the whole parenthesis that opens there.
    pub(crate) fn next(&self, i: usize) -> usize {
        self.pairs.get(i).map_or(i, |&pair| pair.max(i)) + 1
    }

    /// What is inside the parenthesis that opens at `i`.
    pub(crate) fn group(&self, i: usize) -> Option<Span> {
        (self.symbol(i) == "(").then(|| (i + 1, self.pairs[i]))
    }

    pub(crate) fn is_closed(&self, open: usize) -> bool {
        self.pairs[open] < self.len()
    }

    /// Positions of the same level, skipping what is in parentheses.
    pub(crate) fn level(&self, (start, end): Span) -> impl Iterator<Item = usize> + '_ {
        let first = Some(start).filter(|&i| i < end);
        std::iter::successors(first, move |&i| Some(self.next(i)).filter(|&i| i < end))
    }

    /// Parts of the level between the given symbol.
    pub(crate) fn split(&self, span: Span, separator: &str) -> Vec<Span> {
        let mut parts = Vec::new();
        let mut start = span.0;
        for i in self.level(span).filter(|&i| self.symbol(i) == separator) {
            parts.push((start, i));
            start = i + 1;
        }
        parts.push((start, span.1));
        parts
    }

    /// The identifier written at `i`, as the engine reads it.
    pub(crate) fn name(&self, i: usize) -> Option<String> {
        let token = self.tokens.get(i)?;
        let text = token.text(self.sql);
        match token.kind {
            TokenKind::Word => {
                let keyword = self.keyword(i);
                let is_name = keyword.is_empty() || SOFT.contains(&keyword);
                let is_number = text.starts_with(|c: char| c.is_ascii_digit());
                (is_name && !is_number).then(|| match self.engine {
                    EngineKind::Postgres => text.to_ascii_lowercase(),
                    EngineKind::Sqlite => text.to_string(),
                })
            }
            TokenKind::QuotedIdent => Some(unquote(text)),
            _ => None,
        }
    }

    /// Names joined by dots, and the position after them.
    pub(crate) fn path(&self, start: usize) -> Option<(Vec<String>, usize)> {
        let mut path = vec![self.name(start)?];
        let mut next = start + 1;
        while self.symbol(next) == "." {
            let Some(name) = self.name(next + 1) else {
                break;
            };
            path.push(name);
            next += 2;
        }
        Some((path, next))
    }

    /// The names joined by dots that end right before `end`, and where they start.
    pub(crate) fn path_before(&self, end: usize) -> Option<(Vec<String>, usize)> {
        let mut start = end.checked_sub(1)?;
        let mut path = vec![self.name(start)?];
        while start >= 2 && self.symbol(start - 1) == "." {
            let Some(name) = self.name(start - 2) else {
                break;
            };
            path.insert(0, name);
            start -= 2;
        }
        Some((path, start))
    }
}

/// Without the quotes, which may be `"`, a backtick or brackets.
pub(crate) fn unquote(text: &str) -> String {
    let mut chars = text.chars();
    let quote = chars.next().unwrap_or('"');
    let close = if quote == '[' { ']' } else { quote };
    let inner = chars.as_str();
    let inner = inner.strip_suffix(close).unwrap_or(inner);
    inner.replace(&format!("{close}{close}"), &close.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unbalanced_parentheses_have_an_end() {
        let text = Text::new(") f(a, (b), c", EngineKind::Postgres);
        assert_eq!(text.group(2), Some((3, text.len())));
        assert_eq!(text.split((3, text.len()), ",").len(), 3);
        assert_eq!(text.path(1).unwrap().0, ["f"]);
    }
}
