use crate::services::connection_url::redact_url_credentials;
use crate::services::sql_lexer::{tokenize, Token, TokenKind};

const MASK: &str = "'***'";

/// Masks credentials that SQL carries in plain text (`PASSWORD '...'`, `IDENTIFIED BY '...'`,
/// connection strings) so they can be stored in the query history.
pub fn redact_sql_secrets(sql: &str) -> String {
    let tokens = tokenize(sql);
    let mut out = String::with_capacity(sql.len());
    let mut copied = 0;

    for (idx, token) in tokens.iter().enumerate() {
        if token.kind != TokenKind::StringLiteral {
            continue;
        }
        let literal = token.text(sql);
        let replacement = if is_password_value(sql, &tokens[..idx]) {
            MASK.to_string()
        } else {
            let masked = redact_conninfo(&redact_url_credentials(literal));
            if masked == literal {
                continue;
            }
            masked
        };
        out.push_str(&sql[copied..token.start]);
        out.push_str(&replacement);
        copied = token.end;
    }
    out.push_str(&sql[copied..]);
    out
}

fn is_password_value(sql: &str, before: &[Token]) -> bool {
    let mut previous = before.iter().rev();
    let mut last = previous.next();
    if last.is_some_and(|t| t.is_symbol(sql, "=")) {
        last = previous.next();
    }
    let Some(last) = last else { return false };
    last.is_word(sql, "PASSWORD")
        || (last.is_word(sql, "BY")
            && previous
                .next()
                .is_some_and(|t| t.is_word(sql, "IDENTIFIED")))
}

/// Masks `password=...` inside `key=value` connection strings (dblink, subscriptions...).
fn redact_conninfo(text: &str) -> String {
    const KEY: &str = "password=";
    let lower = text.to_ascii_lowercase();
    let mut out = String::with_capacity(text.len());
    let mut cursor = 0;
    while let Some(rel) = lower[cursor..].find(KEY) {
        let value_start = cursor + rel + KEY.len();
        let value_end = text[value_start..]
            .find(|c: char| c.is_whitespace() || matches!(c, '\'' | '&' | '"'))
            .map_or(text.len(), |n| value_start + n);
        out.push_str(&text[cursor..value_start]);
        out.push_str("***");
        cursor = value_end;
    }
    out.push_str(&text[cursor..]);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn masks_credentials_in_ddl() {
        for (sql, expected) in [
            (
                "CREATE ROLE app LOGIN PASSWORD 's3cr3t' VALID UNTIL '2030-01-01'",
                "CREATE ROLE app LOGIN PASSWORD '***' VALID UNTIL '2030-01-01'",
            ),
            (
                "alter user app with encrypted password E'a\\'b';",
                "alter user app with encrypted password '***';",
            ),
            (
                "CREATE USER x IDENTIFIED BY 'abc'",
                "CREATE USER x IDENTIFIED BY '***'",
            ),
            (
                "SELECT dblink_connect('host=db user=u password=abc dbname=x')",
                "SELECT dblink_connect('host=db user=u password=*** dbname=x')",
            ),
            (
                "SELECT dblink_connect('postgres://u:abc@db/x')",
                "SELECT dblink_connect('postgres://u:***@db/x')",
            ),
        ] {
            assert_eq!(redact_sql_secrets(sql), expected);
        }
    }

    #[test]
    fn leaves_ordinary_sql_untouched() {
        for sql in [
            "SELECT password FROM users WHERE name = 'ana'",
            "-- PASSWORD 'x'\nSELECT 'ñandú', 'a@b.com', 'https://x.io/p?q=1'",
            "",
        ] {
            assert_eq!(redact_sql_secrets(sql), sql);
        }
    }
}
