use std::fmt::Write;

use crate::domain::{DbValue, EngineKind};

/// Quotes an identifier, doubling any embedded quote character.
pub fn quote_identifier(ident: &str, quote: char) -> String {
    let escaped = format!("{quote}{quote}");
    format!("{quote}{}{quote}", ident.replace(quote, &escaped))
}

/// Renders a value as a SQL literal that can never be read as code by the target engine.
pub fn sql_literal(val: &DbValue, engine: EngineKind) -> String {
    match val {
        DbValue::Null => "NULL".to_string(),
        DbValue::Bool(b) => if *b { "TRUE" } else { "FALSE" }.to_string(),
        DbValue::Int(i) => i.to_string(),
        DbValue::Float(f) if f.is_finite() => f.to_string(),
        DbValue::Float(f) => non_finite_literal(*f, engine),
        // `Decimal` carries raw text (typed by the user or sent by the server): only a plain
        // number may go unquoted, otherwise `1 --` would comment out the WHERE clause.
        DbValue::Decimal(s) if is_plain_number(s) => s.clone(),
        DbValue::Decimal(s)
        | DbValue::Text(s)
        | DbValue::Json(s)
        | DbValue::Uuid(s)
        | DbValue::DateTime(s) => string_literal(s, engine),
        DbValue::Bytes(bytes) => bytes_literal(bytes, engine),
        DbValue::Array(items) => match engine {
            EngineKind::Postgres => string_literal(&pg_array_text(items), engine),
            EngineKind::Sqlite => string_literal(&val.display_compact(), engine),
        },
    }
}

fn string_literal(s: &str, engine: EngineKind) -> String {
    let quoted = s.replace('\'', "''");
    // With `standard_conforming_strings = off` PostgreSQL treats `\'` as an escaped quote.
    // `E''` with doubled backslashes means the same thing under either setting.
    if engine == EngineKind::Postgres && s.contains('\\') {
        format!("E'{}'", quoted.replace('\\', "\\\\"))
    } else {
        format!("'{quoted}'")
    }
}

fn bytes_literal(bytes: &[u8], engine: EngineKind) -> String {
    let mut hex = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        let _ = write!(&mut hex, "{b:02X}");
    }
    match engine {
        // `X'..'` is a bit string in PostgreSQL, not bytea.
        EngineKind::Postgres => format!("decode('{hex}', 'hex')"),
        EngineKind::Sqlite => format!("X'{hex}'"),
    }
}

fn non_finite_literal(f: f64, engine: EngineKind) -> String {
    match engine {
        EngineKind::Postgres => format!("'{f}'"),
        EngineKind::Sqlite if f.is_nan() => "NULL".to_string(),
        EngineKind::Sqlite if f > 0.0 => "9e999".to_string(),
        EngineKind::Sqlite => "-9e999".to_string(),
    }
}

fn pg_array_text(items: &[DbValue]) -> String {
    let parts: Vec<String> = items
        .iter()
        .map(|item| match item {
            DbValue::Null => "NULL".to_string(),
            DbValue::Array(nested) => pg_array_text(nested),
            other => format!(
                "\"{}\"",
                other
                    .display_compact()
                    .replace('\\', "\\\\")
                    .replace('"', "\\\"")
            ),
        })
        .collect();
    format!("{{{}}}", parts.join(","))
}

/// Accepts `[+-]digits[.digits][e[+-]digits]` and nothing else.
pub(crate) fn is_plain_number(s: &str) -> bool {
    let unsigned = s.strip_prefix(['+', '-']).unwrap_or(s);
    let (mantissa, exponent) = match unsigned.split_once(['e', 'E']) {
        Some((m, e)) => (m, Some(e.strip_prefix(['+', '-']).unwrap_or(e))),
        None => (unsigned, None),
    };
    let all_digits = |part: &str| part.bytes().all(|b| b.is_ascii_digit());
    let (int, frac) = mantissa.split_once('.').unwrap_or((mantissa, ""));
    !(int.is_empty() && frac.is_empty())
        && all_digits(int)
        && all_digits(frac)
        && exponent.is_none_or(|e| !e.is_empty() && all_digits(e))
}

#[cfg(test)]
mod tests {
    use super::*;
    use EngineKind::{Postgres, Sqlite};

    fn dec(s: &str) -> DbValue {
        DbValue::Decimal(s.to_string())
    }

    #[test]
    fn only_plain_numbers_go_unquoted() {
        for ok in ["1", "-4.50", "+3", ".5", "7.", "1e10", "2.5E-3"] {
            assert_eq!(sql_literal(&dec(ok), Postgres), ok);
        }
        for bad in [
            "1 --",
            "0 OR 1=1",
            "NaN",
            "",
            "-",
            ".",
            "1e",
            "price * 2",
            "1;2",
        ] {
            assert_eq!(sql_literal(&dec(bad), Postgres), format!("'{bad}'"));
        }
    }

    #[test]
    fn backslashes_cannot_break_out_of_a_postgres_string() {
        let evil = DbValue::Text(r"\'; DROP TABLE t; --".to_string());
        assert_eq!(sql_literal(&evil, Postgres), r"E'\\''; DROP TABLE t; --'");
        assert_eq!(sql_literal(&evil, Sqlite), r"'\''; DROP TABLE t; --'");
    }

    #[test]
    fn binary_values_use_each_engine_syntax() {
        let bytes = DbValue::Bytes(vec![0xDE, 0xAD]);
        assert_eq!(sql_literal(&bytes, Postgres), "decode('DEAD', 'hex')");
        assert_eq!(sql_literal(&bytes, Sqlite), "X'DEAD'");
    }

    #[test]
    fn postgres_arrays_use_brace_syntax() {
        let arr = DbValue::Array(vec![
            DbValue::Text("a\"b".to_string()),
            DbValue::Null,
            DbValue::Int(3),
        ]);
        assert_eq!(sql_literal(&arr, Postgres), r#"E'{"a\\"b",NULL,"3"}'"#);
    }

    #[test]
    fn identifiers_escape_the_quote_character() {
        assert_eq!(quote_identifier("a\"b", '"'), "\"a\"\"b\"");
    }
}
