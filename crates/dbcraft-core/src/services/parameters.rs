use std::collections::HashMap;
use std::ops::Range;

use crate::domain::{DbValue, EngineKind};
use crate::services::sql_lexer::{tokenize_for, Token, TokenKind};
use crate::services::sql_literal::{is_plain_number, sql_literal};

/// A `:name` placeholder found in the SQL. `range` covers the colon and the name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SqlParameter<'a> {
    pub name: &'a str,
    pub range: Range<usize>,
}

/// What a colon means depends on what encloses it.
enum Enclosure {
    Parens,
    /// `ARRAY[...]`, where elements may be parameters.
    ArrayLiteral,
    /// `col[low:high]`. The first colon of each dimension separates the bounds.
    Subscript {
        separator_seen: bool,
    },
    /// `JSON_OBJECT('key': value)`.
    JsonObject,
}

/// Finds the `:name` placeholders, in order and with repetitions. Casts (`::text`), array slices
/// and anything inside strings, comments, quoted identifiers or dollar quoting are not one.
pub fn find_parameters(sql: &str, engine: EngineKind) -> Vec<SqlParameter<'_>> {
    let tokens = tokenize_for(sql, engine);
    let mut found = Vec::new();
    let mut enclosing: Vec<Enclosure> = Vec::new();

    for (idx, token) in tokens.iter().enumerate() {
        if token.kind != TokenKind::Symbol {
            continue;
        }
        let previous = idx.checked_sub(1).map(|i| &tokens[i]);
        match token.text(sql) {
            "(" => enclosing.push(match previous {
                Some(t) if t.is_word(sql, "JSON_OBJECT") || t.is_word(sql, "JSON_OBJECTAGG") => {
                    Enclosure::JsonObject
                }
                _ => Enclosure::Parens,
            }),
            "[" => {
                let nested = matches!(enclosing.last(), Some(Enclosure::ArrayLiteral))
                    && previous.is_some_and(|t| t.is_symbol(sql, "[") || t.is_symbol(sql, ","));
                let literal = nested || previous.is_some_and(|t| t.is_word(sql, "ARRAY"));
                enclosing.push(if literal {
                    Enclosure::ArrayLiteral
                } else {
                    Enclosure::Subscript {
                        separator_seen: false,
                    }
                });
            }
            ")" | "]" => {
                enclosing.pop();
            }
            ":" => {
                let next = tokens.get(idx + 1);
                if is_cast_colon(sql, previous, token, next) {
                    continue;
                }
                match enclosing.last_mut() {
                    Some(Enclosure::Subscript { separator_seen }) if !*separator_seen => {
                        *separator_seen = true;
                        continue;
                    }
                    Some(Enclosure::JsonObject) if previous.is_some_and(|t| ends_value(sql, t)) => {
                        continue;
                    }
                    _ => {}
                }
                if let Some(name) = next.filter(|t| is_name(sql, t) && t.start == token.end) {
                    found.push(SqlParameter {
                        name: name.text(sql),
                        range: token.start..name.end,
                    });
                }
            }
            _ => {}
        }
    }
    found
}

/// Name of every parameter once, in order of appearance.
pub fn parameter_names<'a>(
    statements: impl IntoIterator<Item = &'a str>,
    engine: EngineKind,
) -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    for sql in statements {
        for parameter in find_parameters(sql, engine) {
            if !names.iter().any(|n| n == parameter.name) {
                names.push(parameter.name.to_string());
            }
        }
    }
    names
}

/// Value for a parameter, already checked: a number is always a plain number.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParameterValue(ValueKind);

#[derive(Debug, Clone, PartialEq, Eq)]
enum ValueKind {
    Text(String),
    Number(String),
    Null,
}

impl ParameterValue {
    pub fn null() -> Self {
        Self(ValueKind::Null)
    }

    pub fn text(value: impl Into<String>) -> Self {
        Self(ValueKind::Text(value.into()))
    }

    /// `None` when it is not a plain number such as `-4.50` or `1e10`.
    pub fn number(value: &str) -> Option<Self> {
        let value = value.trim();
        is_plain_number(value).then(|| Self(ValueKind::Number(value.to_string())))
    }

    fn literal(&self, engine: EngineKind) -> String {
        match &self.0 {
            ValueKind::Null => sql_literal(&DbValue::Null, engine),
            ValueKind::Text(s) => sql_literal(&DbValue::Text(s.clone()), engine),
            // A bare sign could join the text around it: `a -:x` would become a `--` comment.
            ValueKind::Number(s) if s.starts_with(['-', '+']) => format!("({s})"),
            ValueKind::Number(s) => sql_literal(&DbValue::Decimal(s.clone()), engine),
        }
    }
}

/// Replaces the parameters with literals. Names without a value are left as they are.
pub fn substitute_parameters(
    sql: &str,
    values: &HashMap<String, ParameterValue>,
    engine: EngineKind,
) -> String {
    let mut out = String::with_capacity(sql.len());
    let mut copied = 0;
    for SqlParameter { name, range } in find_parameters(sql, engine) {
        let Some(value) = values.get(name) else {
            continue;
        };
        out.push_str(&sql[copied..range.start]);
        // `LIMIT:n` or `:a'x'` are valid, but the literal must not merge with its neighbours.
        if out.ends_with(joins_literal) {
            out.push(' ');
        }
        out.push_str(&value.literal(engine));
        if sql[range.end..].starts_with(joins_literal) {
            out.push(' ');
        }
        copied = range.end;
    }
    out.push_str(&sql[copied..]);
    out
}

fn joins_literal(c: char) -> bool {
    c.is_alphanumeric() || matches!(c, '_' | '$' | '\'' | '"' | '.' | '&') || !c.is_ascii()
}

fn is_cast_colon(sql: &str, previous: Option<&Token>, colon: &Token, next: Option<&Token>) -> bool {
    previous.is_some_and(|t| t.is_symbol(sql, ":") && t.end == colon.start)
        || next.is_some_and(|t| t.is_symbol(sql, ":") && t.start == colon.end)
}

fn is_name(sql: &str, token: &Token) -> bool {
    token.kind == TokenKind::Word && !token.text(sql).starts_with(|c: char| c.is_ascii_digit())
}

/// True when a value can end here, so a colon after it separates a JSON key from its value.
fn ends_value(sql: &str, token: &Token) -> bool {
    match token.kind {
        TokenKind::Symbol => token.is_symbol(sql, ")") || token.is_symbol(sql, "]"),
        TokenKind::Word => !token.is_word(sql, "VALUE") && !token.is_word(sql, "KEY"),
        _ => true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use EngineKind::{Postgres, Sqlite};

    fn names(sql: &str) -> Vec<&str> {
        find_parameters(sql, Postgres)
            .iter()
            .map(|p| p.name)
            .collect()
    }

    fn replace(sql: &str, value: ParameterValue) -> String {
        let values = HashMap::from([("a".to_string(), value)]);
        substitute_parameters(sql, &values, Postgres)
    }

    #[test]
    fn finds_parameters_wherever_a_value_fits() {
        assert_eq!(
            names("SELECT * FROM t WHERE id=:id AND d>=:desde LIMIT:n"),
            ["id", "desde", "n"]
        );
        assert_eq!(names("SELECT :a::int, :a :: text"), ["a", "a"]);
        assert_eq!(names("SELECT ARRAY[:a, :b], ARRAY[[:c]]"), ["a", "b", "c"]);
        assert_eq!(names("f(x := :a, y => :año_1)"), ["a", "año_1"]);
    }

    #[test]
    fn ignores_everything_that_only_looks_like_a_parameter() {
        for sql in [
            "SELECT x::text, 1::int, '{}'::text[]",
            "SELECT '10:30 :a', \"col:a\", E'\\':a'",
            "-- :a\n/* :b /* :c */ */ SELECT 1",
            "DO $$ BEGIN PERFORM :a; END $$",
            "SELECT $fn$ :a $fn$",
            "SELECT v[1:n], v[lo:hi], v[:hi], v[a:b][c:d], (f(x))[a:b]",
            "SELECT m := 1, 5:3",
            "SELECT JSON_OBJECT('k':v, 'x' : y)",
            ":",
        ] {
            assert!(names(sql).is_empty(), "{sql}: {:?}", names(sql));
        }
    }

    #[test]
    fn slices_and_json_objects_still_accept_parameters() {
        assert_eq!(names("SELECT v[1: :n], v[(:a):(:b)]"), ["n", "a", "b"]);
        assert_eq!(names("JSON_OBJECT(:k : :v, 'x': f(:z))"), ["k", "v", "z"]);
    }

    #[test]
    fn names_are_asked_once_across_statements() {
        assert_eq!(
            parameter_names([":b + :a", ":a :A"], Postgres),
            ["b", "a", "A"]
        );
    }

    #[test]
    fn values_become_literals_that_cannot_be_code() {
        assert_eq!(
            replace("x = :a", ParameterValue::text("'; DROP TABLE t; --")),
            "x = '''; DROP TABLE t; --'"
        );
        assert_eq!(
            replace("x = :a", ParameterValue::text(r"\'")),
            r"x = E'\\'''"
        );
        assert_eq!(replace("x = :a", ParameterValue::null()), "x = NULL");
        for bad in ["", "1 OR 1=1", "abc", "1;2"] {
            assert_eq!(ParameterValue::number(bad), None);
        }
    }

    #[test]
    fn literals_never_merge_with_the_text_around_them() {
        let number = |s| ParameterValue::number(s).unwrap();
        assert_eq!(replace("LIMIT:a", number("5")), "LIMIT 5");
        assert_eq!(replace("x -:a", number("-1")), "x -(-1)");
        assert_eq!(replace(":a::int", number("-1")), "(-1)::int");
        assert_eq!(replace(":a'x'", ParameterValue::text("v")), "'v' 'x'");
        assert_eq!(replace("e:a", ParameterValue::text("v")), "e 'v'");
    }

    #[test]
    fn a_value_with_the_shape_of_a_parameter_is_not_replaced_again() {
        let values = HashMap::from([
            ("a".to_string(), ParameterValue::text(":b")),
            ("b".to_string(), ParameterValue::text("x")),
        ]);
        assert_eq!(
            substitute_parameters("SELECT :a, :b, :c", &values, Sqlite),
            "SELECT ':b', 'x', :c"
        );
    }
}
