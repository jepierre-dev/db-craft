//! From which tables a statement deletes, and where it may change a key, read in its text. Only to
//! tell the user more: when in doubt it says too much, or that it does not know.

use dbcraft_core::services::sql_lexer::Token;
use dbcraft_core::{tokenize_for, EngineKind, TokenKind};

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Change {
    Deletes,
    /// The names in its `SET`, among which are the columns it changes.
    Sets(Vec<String>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Written {
    /// As the statement writes it, with its quotes.
    pub table: String,
    pub change: Change,
}

/// Of a statement that writes rows. `None` if something of it is not understood.
pub(crate) fn written_tables(sql: &str) -> Option<Vec<Written>> {
    let text = Text {
        sql,
        tokens: tokenize_for(sql, EngineKind::Postgres),
    };
    let mut out = Vec::new();
    // The table of the last `INSERT` or `MERGE`, for what they do with the rows they find.
    let mut into = None;
    let mut is_known = false;
    for at in 0..text.tokens.len() {
        // The verb of each one, wherever it is inside a `WITH`.
        if text.is(at, "INSERT") && text.is(at + 1, "INTO")
            || text.is(at, "MERGE") && text.is(at + 1, "INTO")
        {
            into = Some(text.name(text.after_only(at + 2))?.0);
            is_known = true;
        } else if text.is(at, "DELETE") && text.is(at + 1, "FROM") {
            let (table, _) = text.name(text.after_only(at + 2))?;
            let change = Change::Deletes;
            out.push(Written { table, change });
            is_known = true;
        } else if at > 0 && text.is(at - 1, "THEN") && text.is(at, "DELETE") {
            let table = into.clone()?;
            let change = Change::Deletes;
            out.push(Written { table, change });
        } else if text.is(at, "UPDATE") {
            let is_after = |word| at > 0 && text.is(at - 1, word);
            let table = if is_after("DO") || is_after("THEN") {
                into.clone()?
            } else if is_after("FOR") || is_after("KEY") {
                // `FOR UPDATE` and `FOR NO KEY UPDATE` only lock.
                continue;
            } else {
                match text.name(text.after_only(at + 1)) {
                    Some((table, end)) if text.has_set(end) => table,
                    // A column with that name.
                    _ => continue,
                }
            };
            let change = Change::Sets(text.names_in_set(at));
            out.push(Written { table, change });
            is_known = true;
        }
    }
    is_known.then_some(out)
}

struct Text<'a> {
    sql: &'a str,
    tokens: Vec<Token>,
}

impl Text<'_> {
    fn is(&self, at: usize, word: &str) -> bool {
        self.tokens
            .get(at)
            .is_some_and(|t| t.is_word(self.sql, word))
    }

    fn is_sign(&self, at: usize, sign: &str) -> bool {
        self.tokens
            .get(at)
            .is_some_and(|t| t.is_symbol(self.sql, sign))
    }

    fn after_only(&self, at: usize) -> usize {
        at + usize::from(self.is(at, "ONLY"))
    }

    fn is_name(&self, at: usize) -> bool {
        let kind = self.tokens.get(at).map(|t| t.kind);
        matches!(kind, Some(TokenKind::Word | TokenKind::QuotedIdent))
    }

    /// With its schema, and the token that comes after it.
    fn name(&self, mut at: usize) -> Option<(String, usize)> {
        // `ONLY (t)` is the same as `ONLY t`.
        at += usize::from(self.is_sign(at, "("));
        let mut parts = Vec::new();
        loop {
            if !self.is_name(at) {
                return None;
            }
            parts.push(self.tokens[at].text(self.sql));
            at += 1;
            if !self.is_sign(at, ".") {
                return Some((parts.join("."), at));
            }
            at += 1;
        }
    }

    /// After the name there can only be `*`, an alias and `SET`.
    fn has_set(&self, from: usize) -> bool {
        (from..from + 5).any(|at| self.is(at, "SET"))
    }

    fn names_in_set(&self, verb: usize) -> Vec<String> {
        let start = (verb..self.tokens.len()).find(|at| self.is(*at, "SET"));
        let mut names = Vec::new();
        let mut depth = 0i32;
        for at in start.map_or(self.tokens.len(), |at| at + 1)..self.tokens.len() {
            depth += i32::from(self.is_sign(at, "(")) - i32::from(self.is_sign(at, ")"));
            let is_end = |word| self.is(at, word);
            if depth < 0
                || (depth == 0
                    && ["WHERE", "FROM", "RETURNING", "WHEN"]
                        .iter()
                        .any(|w| is_end(w)))
            {
                break;
            }
            let text = self.tokens[at].text(self.sql);
            match self.tokens[at].kind {
                TokenKind::Word if text.starts_with(|c: char| c.is_ascii_digit()) => {}
                TokenKind::Word => names.push(text.to_lowercase()),
                TokenKind::QuotedIdent => {
                    let inside = text.trim_start_matches("U&").trim_matches('"');
                    names.push(inside.replace("\"\"", "\""));
                }
                _ => {}
            }
        }
        names
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(sql: &str) -> Option<Vec<(String, String)>> {
        let found = written_tables(sql)?;
        let show = |w: Written| {
            let change = match w.change {
                Change::Deletes => "-".to_string(),
                Change::Sets(names) => names.join(" "),
            };
            (w.table, change)
        };
        Some(found.into_iter().map(show).collect())
    }

    #[test]
    fn it_finds_every_table_that_loses_rows_or_changes_a_key() {
        for (sql, expected) in [
            ("DELETE FROM a WHERE id = 1", vec![("a", "-")]),
            ("DELETE FROM ONLY s.\"B c\" x", vec![("s.\"B c\"", "-")]),
            (
                "UPDATE a SET id = 1, (B, \"C\") = (1, 2) WHERE d = 3",
                vec![("a", "id b C")],
            ),
            ("UPDATE a * AS x SET id = 1 FROM y", vec![("a", "id")]),
            (
                "WITH d AS (DELETE FROM a RETURNING id), u AS (UPDATE b SET c = 1 RETURNING z) \
                 INSERT INTO e SELECT id FROM d",
                vec![("a", "-"), ("b", "c")],
            ),
            (
                "INSERT INTO a VALUES (1) ON CONFLICT (id) DO UPDATE SET b = 2",
                vec![("a", "b")],
            ),
            (
                "MERGE INTO a USING b ON a.id = b.id WHEN MATCHED AND b.x THEN DELETE \
                 WHEN MATCHED THEN UPDATE SET id = b.y WHEN NOT MATCHED THEN DO NOTHING",
                vec![("a", "-"), ("a", "id b y")],
            ),
            ("INSERT INTO a SELECT * FROM b FOR UPDATE", vec![]),
            ("INSERT INTO a SELECT b.update FROM b", vec![]),
        ] {
            let expected = expected.into_iter();
            let expected = expected.map(|(a, b)| (a.to_string(), b.to_string()));
            assert_eq!(read(sql), Some(expected.collect()), "{sql}");
        }
        assert_eq!(read("SELECT 1"), None);
        assert_eq!(read("DELETE FROM 'a'"), None);
    }
}
