use dbcraft_core::domain::schema::QualifiedName;
use dbcraft_core::services::sql_lexer::{tokenize, Token, TokenKind};
use dbcraft_core::services::sql_literal::{quote_identifier, sql_literal};
use dbcraft_core::{DbValue, EngineKind};

pub(crate) fn quote(name: &str) -> String {
    quote_identifier(name, '"')
}

pub(crate) fn quote_all(names: &[String]) -> String {
    let quoted: Vec<_> = names.iter().map(|n| quote(n)).collect();
    quoted.join(", ")
}

pub(crate) fn quote_qualified(name: &QualifiedName) -> String {
    if name.schema.is_empty() {
        quote(&name.name)
    } else {
        format!("{}.{}", quote(&name.schema), quote(&name.name))
    }
}

pub(crate) fn string_literal(text: &str, engine: EngineKind) -> String {
    sql_literal(&DbValue::Text(text.to_string()), engine)
}

pub(crate) fn default_schema(engine: EngineKind) -> &'static str {
    match engine {
        EngineKind::Postgres => "public",
        EngineKind::Sqlite => "main",
    }
}

/// The name an identifier token stands for. Unquoted names are the same in any case.
pub(crate) fn identifier(token: &Token, sql: &str) -> Option<String> {
    let text = token.text(sql);
    match token.kind {
        TokenKind::Word => Some(text.to_ascii_lowercase()),
        TokenKind::QuotedIdent if text.len() >= 2 => {
            Some(text[1..text.len() - 1].replace("\"\"", "\""))
        }
        _ => None,
    }
}

/// Every name written in `sql`, ignoring strings and comments.
pub(crate) fn identifiers(sql: &str) -> impl Iterator<Item = String> + '_ {
    tokenize(sql)
        .into_iter()
        .filter_map(move |token| identifier(&token, sql))
}

/// Every name written in `sql` with its qualifier, if any, ignoring strings and comments. In
/// `users.mail`, `users` is not one by itself: it is a schema, or what `FROM` calls a table that
/// is written there too.
pub(crate) fn references(sql: &str) -> impl Iterator<Item = (Option<String>, String)> + '_ {
    let tokens = tokenize(sql);
    (0..tokens.len()).filter_map(move |i| {
        let name = identifier(&tokens[i], sql)?;
        let qualifier = qualifier(&tokens, i, sql);
        let is_qualifier = tokens.get(i + 1).is_some_and(|t| t.is_symbol(sql, "."));
        (qualifier.is_some() || !is_qualifier).then_some((qualifier, name))
    })
}

/// The name before the dot that precedes a token.
fn qualifier(tokens: &[Token], i: usize, sql: &str) -> Option<String> {
    let before = i.checked_sub(2)?;
    if !tokens[i - 1].is_symbol(sql, ".") {
        return None;
    }
    identifier(&tokens[before], sql)
}

/// Replaces names, leaving everything else exactly as written. `rename` receives the qualifier,
/// if any, and the name.
pub(crate) fn replace_names(
    sql: &str,
    rename: impl Fn(Option<&str>, &str) -> Option<String>,
) -> String {
    let tokens = tokenize(sql);
    let mut out = String::with_capacity(sql.len());
    let mut copied = 0;
    for (i, token) in tokens.iter().enumerate() {
        let Some(name) = identifier(token, sql) else {
            continue;
        };
        let is_call = tokens.get(i + 1).is_some_and(|t| t.is_symbol(sql, "("));
        if is_call && token.kind == TokenKind::Word {
            continue;
        }
        let qualifier = qualifier(&tokens, i, sql);
        if let Some(new_name) = rename(qualifier.as_deref(), &name) {
            out.push_str(&sql[copied..token.start]);
            out.push_str(&quote(&new_name));
            copied = token.end;
        }
    }
    out.push_str(&sql[copied..]);
    out
}

/// Text to compare two fragments of SQL regardless of layout, letter case and optional quotes.
pub(crate) fn normalized(sql: &str) -> String {
    let mut out = String::with_capacity(sql.len());
    for token in tokenize(sql) {
        if !out.is_empty() {
            out.push(' ');
        }
        match identifier(&token, sql) {
            Some(name) if is_plain(&name) => out.push_str(&name),
            Some(name) => out.push_str(&quote(&name)),
            None => out.push_str(token.text(sql)),
        }
    }
    out
}

pub(crate) fn is_plain(name: &str) -> bool {
    name.bytes()
        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
        && !name.is_empty()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replaces_names_but_not_strings_functions_or_layout() {
        let sql = "lower( email ) <> 'email' AND \"email\" IS NOT NULL AND email(1)";
        let renamed = replace_names(sql, |_, name| (name == "email").then(|| "mail".into()));
        assert_eq!(
            renamed,
            "lower( \"mail\" ) <> 'email' AND \"mail\" IS NOT NULL AND email(1)"
        );
    }

    #[test]
    fn normalizing_ignores_only_what_does_not_matter() {
        assert_eq!(normalized("A  >\n0"), normalized("\"a\" > 0"));
        assert_ne!(normalized("\"A\" > 0"), normalized("a > 0"));
        assert_ne!(normalized("a = 'X'"), normalized("a = 'x'"));
    }
}
