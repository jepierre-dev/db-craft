//! Hides the credentials written in SQL before it is stored, for example in the query history.
//! It is a heuristic: when in doubt it hides too much, except in ordinary queries.

mod embedded;
mod error;
#[cfg(test)]
mod tests;

use crate::services::sql_lexer::{ends_in_code, tokenize, Token, TokenKind};

pub use error::redact_sql_error;

const MASK: &str = "'***'";
/// Code inside `$$...$$` can hold more code. Nobody nests it deeper than this.
const MAX_DEPTH: usize = 3;

/// What can follow the password in `CREATE ROLE` and `ALTER ROLE`, or in the options of a user
/// mapping. Anything else means that the password was not well written.
const AFTER_PASSWORD: [&str; 27] = [
    "VALID",
    "IN",
    "ROLE",
    "ADMIN",
    "USER",
    "GROUP",
    "SYSID",
    "CONNECTION",
    "ENCRYPTED",
    "UNENCRYPTED",
    "SUPERUSER",
    "NOSUPERUSER",
    "CREATEDB",
    "NOCREATEDB",
    "CREATEROLE",
    "NOCREATEROLE",
    "CREATEUSER",
    "NOCREATEUSER",
    "INHERIT",
    "NOINHERIT",
    "LOGIN",
    "NOLOGIN",
    "REPLICATION",
    "NOREPLICATION",
    "BYPASSRLS",
    "NOBYPASSRLS",
    "PASSWORD",
];

/// Masks credentials that SQL carries in plain text (`PASSWORD '...'`, `IDENTIFIED BY '...'`,
/// connection strings) so they can be stored in the query history.
pub fn redact_sql_secrets(sql: &str) -> String {
    redact(sql, 0).text
}

struct Secret {
    text: String,
    /// It was not well written, so the server may repeat any piece of it.
    malformed: bool,
}

#[derive(Default)]
struct Redacted {
    text: String,
    secrets: Vec<Secret>,
}

impl Redacted {
    fn hide(&mut self, secret: &str, malformed: bool) {
        self.text.push_str(MASK);
        self.secrets.push(Secret {
            text: secret.to_string(),
            malformed,
        });
    }
}

fn redact(sql: &str, depth: usize) -> Redacted {
    let tokens = tokenize(sql);
    if let Some(start) = value_in_broken_sql(sql, &tokens) {
        let mut out = redact(&sql[..start], depth);
        out.hide(&sql[start..], true);
        return out;
    }

    let mut out = Redacted::default();
    let mut copied = 0;
    let mut idx = 0;
    while let Some(token) = tokens.get(idx) {
        idx += 1;
        if token.kind == TokenKind::StringLiteral {
            if let Some((text, secrets)) = embedded::redact_literal(token.text(sql), depth) {
                out.text.push_str(&sql[copied..token.start]);
                out.text.push_str(&text);
                out.secrets.extend(secrets);
                copied = token.end;
            }
            continue;
        }
        if !announces_password(sql, &tokens[..idx]) {
            continue;
        }
        let Some(value) = password_value(sql, &tokens, idx) else {
            continue;
        };
        out.text.push_str(&sql[copied..value.start]);
        out.hide(&sql[value.start..value.end], value.malformed);
        copied = value.end;
        idx = value.next;
    }
    out.text.push_str(&sql[copied..]);
    out
}

/// With a quote left open nobody knows which part is the password: from the first one on,
/// everything is taken for it.
fn value_in_broken_sql(sql: &str, tokens: &[Token]) -> Option<usize> {
    let last = tokens.last()?;
    let quoted = matches!(last.kind, TokenKind::StringLiteral | TokenKind::QuotedIdent);
    if !quoted || last.end != sql.len() || ends_in_code(sql) {
        return None;
    }
    let lower = sql.to_ascii_lowercase();
    lower.match_indices("password").find_map(|(at, key)| {
        let rest = sql[at + key.len()..].trim_start();
        let value = rest.strip_prefix('=').unwrap_or(rest).trim_start();
        let assigned = value.len() < rest.len();
        let quoted = value.starts_with(['\'', '"']) || starts_with_unicode_quote(value);
        let written = value.chars().any(|c| !matches!(c, '\'' | '"'));
        ((assigned || quoted) && written).then_some(sql.len() - value.len())
    })
}

fn starts_with_unicode_quote(text: &str) -> bool {
    text.get(..3)
        .is_some_and(|start| start.eq_ignore_ascii_case("u&'"))
}

/// Whether the last of `tokens` is the word that comes before a password.
fn announces_password(sql: &str, tokens: &[Token]) -> bool {
    match tokens {
        [.., last] if last.is_word(sql, "PASSWORD") => true,
        [.., first, last] => first.is_word(sql, "IDENTIFIED") && last.is_word(sql, "BY"),
        _ => false,
    }
}

struct Value {
    start: usize,
    end: usize,
    /// First token after it.
    next: usize,
    malformed: bool,
}

/// The password that starts at the token `idx`, right after the word that announces it.
fn password_value(sql: &str, tokens: &[Token], mut idx: usize) -> Option<Value> {
    let role = is_role_statement(sql, &tokens[..idx]);
    // `=`, and `:=` or `=>` in the arguments of a function.
    while [":", "=", ">"]
        .iter()
        .any(|s| tokens.get(idx).is_some_and(|t| t.is_symbol(sql, s)))
    {
        idx += 1;
    }
    let first = tokens.get(idx)?;
    let ends_well = |next: usize| {
        tokens.get(next).is_none_or(|t| {
            [";", ",", ")"].iter().any(|s| t.is_symbol(sql, s))
                || AFTER_PASSWORD.iter().any(|word| t.is_word(sql, word))
        })
    };
    let literal = literal_at(sql, tokens, idx);
    match literal {
        Some(last) if !role || ends_well(last + 1) => {
            let end = tokens[last].end;
            let empty = sql[first.start..end].chars().all(|c| c == '\'');
            (!empty).then_some(Value {
                start: first.start,
                end,
                next: last + 1,
                malformed: false,
            })
        }
        // A column called like that, not a password.
        None if !role || ends_well(idx) => None,
        None if first.is_word(sql, "NULL") && ends_well(idx + 1) => None,
        // Without quotes, or with some of them out of place, it can go on until the end.
        _ => Some(Value {
            start: first.start,
            end: sql.len(),
            next: tokens.len(),
            malformed: true,
        }),
    }
}

/// Index of the literal that starts at the token `idx`, which is another one if it has a prefix
/// that the lexer takes for a word: `U&'...'`, `N'...'`.
fn literal_at(sql: &str, tokens: &[Token], idx: usize) -> Option<usize> {
    let prefix = match tokens.get(idx)? {
        t if t.is_word(sql, "U") && tokens.get(idx + 1)?.is_symbol(sql, "&") => 2,
        t if t.kind == TokenKind::Word && t.end - t.start == 1 => 1,
        _ => 0,
    };
    let last = tokens.get(idx + prefix)?;
    let together = tokens[idx..=idx + prefix]
        .windows(2)
        .all(|pair| pair[0].end == pair[1].start);
    (last.kind == TokenKind::StringLiteral && together).then_some(idx + prefix)
}

/// Whether the statement that `tokens` leave open is `CREATE` or `ALTER` of a role or a user.
fn is_role_statement(sql: &str, tokens: &[Token]) -> bool {
    let start = tokens
        .iter()
        .rposition(|t| t.is_symbol(sql, ";"))
        .map_or(0, |at| at + 1);
    let is_any = |t: &Token, words: &[&str]| words.iter().any(|word| t.is_word(sql, word));
    tokens[start..].windows(2).any(|pair| {
        is_any(&pair[0], &["CREATE", "ALTER"]) && is_any(&pair[1], &["ROLE", "USER", "GROUP"])
    })
}
