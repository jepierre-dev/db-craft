//! What the statements of a change do to the names and the keys of the ones that come after. The
//! server is asked before any of them runs, so it only knows how everything was.
//!
//! Only what is known to be harmless is: anything else means that nobody knows any more.

use dbcraft_core::services::sql_lexer::Token;
use dbcraft_core::{tokenize_for, EngineKind};

use crate::written_tables::name_at;

/// Words with which these statements make or move keys, or change what a name means.
const RISKY: [&str; 18] = [
    "REFERENCES",
    "RENAME",
    "ATTACH",
    "DETACH",
    "INHERIT",
    "INHERITS",
    "SCHEMA",
    "RULE",
    "RULES",
    "LIKE",
    "PARTITION",
    "OF",
    "TEMP",
    "TEMPORARY",
    "REPLACE",
    "GLOBAL",
    "LOCAL",
    "EXECUTE",
];

#[derive(Default)]
pub(crate) struct Earlier {
    /// Something was not harmless.
    is_unknown: bool,
    /// Tables of its own, that nobody points to.
    made: Vec<String>,
    dropped: Vec<String>,
}

/// What is known of a table before the change runs.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Known {
    /// It is as the server says.
    AsItWas,
    /// The change makes it, so it reaches nobody.
    New,
    No,
}

impl Earlier {
    /// A statement that is not of rows.
    pub(crate) fn note_structure(&mut self, sql: &str) {
        let tokens = tokenize_for(sql, EngineKind::Postgres);
        let is = |at: usize, word: &str| tokens.get(at).is_some_and(|t| t.is_word(sql, word));
        let is_risky = tokens
            .iter()
            .any(|t| RISKY.iter().any(|word| t.is_word(sql, word)));
        let table_at = match () {
            () if is_risky => None,
            () if is(0, "TRUNCATE") || is(0, "COMMENT") => return,
            () if is(0, "CREATE") && is(1, "TABLE") => Some(2),
            () if is(0, "CREATE") && is(1, "UNLOGGED") && is(2, "TABLE") => Some(3),
            () if is(0, "CREATE") && (is(1, "INDEX") || is(1, "UNIQUE") || is(1, "SEQUENCE")) => {
                return
            }
            () if (is(0, "ALTER") || is(0, "DROP")) && (is(1, "INDEX") || is(1, "SEQUENCE")) => {
                return
            }
            () if is(0, "ALTER") && is(1, "TABLE") && only_columns(sql, &tokens) => return,
            () if is(0, "DROP") && is(1, "TABLE") => {
                let names = names_from(sql, &tokens, if is(2, "IF") { 4 } else { 2 });
                match names {
                    Some(names) => self.dropped.extend(names),
                    None => self.is_unknown = true,
                }
                return;
            }
            () => None,
        };
        // `IF NOT EXISTS`: it may be another one, with keys.
        let made = table_at.filter(|at| !is(*at, "IF"));
        match made.and_then(|at| name_at(sql, &tokens, at)) {
            Some((name, _)) => self.made.push(folded(&name)),
            None => self.is_unknown = true,
        }
    }

    /// A statement of rows can only make a table with `SELECT … INTO`.
    pub(crate) fn note_rows(&mut self, sql: &str) {
        let tokens = tokenize_for(sql, EngineKind::Postgres);
        self.is_unknown |= (0..tokens.len()).any(|at| {
            let is_before = |word| at > 0 && tokens[at - 1].is_word(sql, word);
            tokens[at].is_word(sql, "INTO") && !is_before("INSERT") && !is_before("MERGE")
        });
    }

    pub(crate) fn known(&self, table: &str) -> Known {
        let table = folded(table);
        if self.is_unknown || self.dropped.iter().any(|t| last(t) == last(&table)) {
            return Known::No;
        }
        match self.made.iter().find(|t| last(t) == last(&table)) {
            Some(made) if *made == table => Known::New,
            // With and without its schema, it may be the same one or not.
            Some(_) => Known::No,
            None => Known::AsItWas,
        }
    }
}

/// `ALTER TABLE` with nothing but `ADD`, `ALTER` or `DROP`.
fn only_columns(sql: &str, tokens: &[Token]) -> bool {
    let is = |at: usize, word: &str| tokens.get(at).is_some_and(|t| t.is_word(sql, word));
    let is_sign = |at: usize, sign: &str| tokens.get(at).is_some_and(|t| t.is_symbol(sql, sign));
    let mut at = if is(2, "IF") { 4 } else { 2 };
    at += usize::from(is(at, "ONLY"));
    let Some((_, end)) = name_at(sql, tokens, at) else {
        return false;
    };
    let mut depth = 0i32;
    let mut starts = vec![end + usize::from(is_sign(end, "*"))];
    for at in end..tokens.len() {
        depth += i32::from(is_sign(at, "(")) - i32::from(is_sign(at, ")"));
        if depth == 0 && is_sign(at, ",") {
            starts.push(at + 1);
        }
    }
    let is_known = |at: usize| ["ADD", "ALTER", "DROP"].iter().any(|word| is(at, word));
    starts.into_iter().all(is_known)
}

fn names_from(sql: &str, tokens: &[Token], mut at: usize) -> Option<Vec<String>> {
    let mut names = Vec::new();
    loop {
        let (name, end) = name_at(sql, tokens, at)?;
        names.push(folded(&name));
        if !tokens.get(end).is_some_and(|t| t.is_symbol(sql, ",")) {
            return Some(names);
        }
        at = end + 1;
    }
}

/// As the server reads it: what has no quotes is in lowercase.
fn folded(name: &str) -> String {
    let mut is_quoted = false;
    let read = |c: char| {
        is_quoted ^= c == '"';
        if is_quoted {
            c
        } else {
            c.to_ascii_lowercase()
        }
    };
    let name: String = name.chars().map(read).collect();
    // `"a"` is `a`, but `"a.b"` is not `a.b`.
    let parts = parts(&name).into_iter();
    let parts = parts.map(|part| {
        let inside = part.strip_prefix('"').and_then(|p| p.strip_suffix('"'));
        let is_plain = |s: &str| {
            !s.is_empty()
                && s.chars()
                    .all(|c| c == '_' || c.is_ascii_digit() || c.is_ascii_lowercase())
        };
        inside.filter(|s| is_plain(s)).unwrap_or(part).to_string()
    });
    parts.collect::<Vec<_>>().join(".")
}

fn last(name: &str) -> &str {
    parts(name).last().copied().unwrap_or(name)
}

fn parts(name: &str) -> Vec<&str> {
    let mut is_quoted = false;
    let split = move |c: char| {
        is_quoted ^= c == '"';
        c == '.' && !is_quoted
    };
    name.split(split).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn after(statements: &[&str], table: &str) -> Known {
        let mut earlier = Earlier::default();
        for sql in statements {
            match sql.starts_with("WITH") {
                true => earlier.note_rows(sql),
                false => earlier.note_structure(sql),
            }
        }
        earlier.known(table)
    }

    #[test]
    fn only_what_is_known_to_be_harmless_is() {
        for harmless in [
            "ALTER TABLE a ADD COLUMN b int DEFAULT 1, ALTER c SET NOT NULL, DROP COLUMN d",
            "ALTER TABLE IF EXISTS ONLY s.a ADD CHECK (b > 0)",
            "CREATE UNIQUE INDEX i ON a (b)",
            "COMMENT ON TABLE a IS 'x'",
            "TRUNCATE z",
            "CREATE TABLE z (a int)",
            "DROP TABLE IF EXISTS z, y",
            "WITH d AS (DELETE FROM b RETURNING *) INSERT INTO c SELECT * FROM d",
        ] {
            assert_eq!(after(&[harmless], "a"), Known::AsItWas, "{harmless}");
        }
        for unknown in [
            "CREATE VIEW a AS SELECT * FROM b",
            "CREATE OR REPLACE VIEW z AS SELECT * FROM b",
            "CREATE MATERIALIZED VIEW z AS SELECT * FROM b",
            "CREATE TEMP TABLE a (b int)",
            "CREATE TABLE z (b int REFERENCES a ON DELETE CASCADE)",
            "CREATE TABLE z (LIKE b)",
            "CREATE TABLE z PARTITION OF b DEFAULT",
            "CREATE TABLE z () INHERITS (a)",
            "CREATE TABLE IF NOT EXISTS z (b int)",
            "ALTER TABLE z ADD FOREIGN KEY (b) REFERENCES a",
            "ALTER TABLE z RENAME TO a",
            "ALTER TABLE z SET SCHEMA public",
            "ALTER TABLE a ATTACH PARTITION z DEFAULT",
            "ALTER TABLE a ENABLE RULE r",
            "ALTER TABLE a OWNER TO b",
            "ALTER VIEW z RENAME TO a",
            "SET search_path = b",
            "DROP VIEW z",
            "DROP TABLE y, b.A",
            "CREATE TABLE b.a (c int)",
            "WITH x AS (SELECT 1) SELECT * INTO a FROM x",
        ] {
            assert_eq!(after(&[unknown], "a"), Known::No, "{unknown}");
        }
        let made = ["CREATE TABLE a (b int)"];
        assert_eq!(after(&made, "\"a\""), Known::New);
        assert_eq!(after(&made, "\"A\""), Known::AsItWas);
        assert_eq!(after(&made, "s.a"), Known::No);
        let made = ["CREATE TABLE \"S\".\"x.y\" AS SELECT 1"];
        assert_eq!(after(&made, "\"S\".\"x.y\""), Known::New);
    }
}
