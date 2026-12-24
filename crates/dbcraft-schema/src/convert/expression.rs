use dbcraft_core::services::sql_lexer::{tokenize, Token, TokenKind};
use dbcraft_core::EngineKind;

/// Functions and keywords followed by `(` that mean the same in both engines.
const PORTABLE_CALLS: [&str; 22] = [
    "abs", "all", "and", "between", "case", "coalesce", "else", "in", "is", "length", "like",
    "lower", "not", "nullif", "on", "or", "replace", "round", "then", "trim", "upper", "when",
];

/// Rewrites an expression for the other engine, or returns `None` rather than guessing.
pub(crate) fn translate(sql: &str, target: EngineKind) -> Option<String> {
    let text = match target {
        EngineKind::Sqlite => lists_to_in(&without_casts(sql)),
        EngineKind::Postgres => sql.to_string(),
    };
    let text = replace_now(&text);
    is_portable(&text).then_some(text)
}

fn is_portable(sql: &str) -> bool {
    let tokens = tokenize(sql);
    tokens.iter().enumerate().all(|(i, token)| {
        let text = token.text(sql);
        match token.kind {
            TokenKind::StringLiteral => text.starts_with('\''),
            TokenKind::QuotedIdent => true,
            TokenKind::Symbol => "()+-*/%<>=!|,.".contains(text),
            TokenKind::Word => {
                let is_call = tokens.get(i + 1).is_some_and(|t| t.is_symbol(sql, "("));
                !is_call || PORTABLE_CALLS.contains(&text.to_ascii_lowercase().as_str())
            }
        }
    })
}

/// `now()` -> `CURRENT_TIMESTAMP`
fn replace_now(sql: &str) -> String {
    let tokens = tokenize(sql);
    let mut out = Vec::new();
    for (i, token) in tokens.iter().enumerate() {
        let next = |n: usize, s: &str| tokens.get(i + n).is_some_and(|t| t.is_symbol(sql, s));
        if token.is_word(sql, "now") && next(1, "(") && next(2, ")") {
            out.push((token.start, tokens[i + 2].end, "CURRENT_TIMESTAMP"));
        }
    }
    splice(sql, &out)
}

/// PostgreSQL adds casts everywhere when it prints an expression: `'a'::character varying(10)`.
pub(crate) fn without_casts(sql: &str) -> String {
    let tokens = tokenize(sql);
    let mut cuts = Vec::new();
    let mut i = 0;
    while i + 1 < tokens.len() {
        if tokens[i].is_symbol(sql, ":") && tokens[i + 1].is_symbol(sql, ":") {
            let end = skip_type(sql, &tokens, i + 2);
            cuts.push((tokens[i].start, tokens[end - 1].end, ""));
            i = end;
        } else {
            i += 1;
        }
    }
    splice(sql, &cuts)
}

/// Index of the first token after the type name that starts at `i`.
fn skip_type(sql: &str, tokens: &[Token], mut i: usize) -> usize {
    let word = |i: usize, w: &str| tokens.get(i).is_some_and(|t| t.is_word(sql, w));
    let symbol = |i: usize, s: &str| tokens.get(i).is_some_and(|t| t.is_symbol(sql, s));
    i += 1;
    while symbol(i, ".") {
        i += 2;
    }
    if word(i, "varying") || word(i, "precision") {
        i += 1;
    }
    if symbol(i, "(") {
        while i < tokens.len() && !symbol(i, ")") {
            i += 1;
        }
        i += 1;
    }
    if (word(i, "with") || word(i, "without")) && word(i + 1, "time") {
        i += 3;
    }
    while symbol(i, "[") && symbol(i + 1, "]") {
        i += 2;
    }
    i.min(tokens.len())
}

/// `= ANY (ARRAY['a', 'b'])`, which is how PostgreSQL prints `IN ('a', 'b')`.
fn lists_to_in(sql: &str) -> String {
    let tokens = tokenize(sql);
    let symbol = |i: usize, s: &str| tokens.get(i).is_some_and(|t| t.is_symbol(sql, s));
    let mut edits = Vec::new();
    for i in 0..tokens.len() {
        if !(symbol(i, "=") && tokens.get(i + 1).is_some_and(|t| t.is_word(sql, "ANY"))) {
            continue;
        }
        let mut open = i + 2;
        while symbol(open, "(") {
            open += 1;
        }
        let depth = open - (i + 2);
        if depth == 0 || !tokens.get(open).is_some_and(|t| t.is_word(sql, "ARRAY")) {
            continue;
        }
        let Some(close) = (open..tokens.len()).find(|&j| symbol(j, "]")) else {
            continue;
        };
        if !symbol(open + 1, "[") || !(1..=depth).all(|n| symbol(close + n, ")")) {
            continue;
        }
        edits.push((tokens[i].start, tokens[open + 1].end, "IN ("));
        edits.push((tokens[close].start, tokens[close + depth].end, ")"));
    }
    splice(sql, &edits)
}

fn splice(sql: &str, edits: &[(usize, usize, &str)]) -> String {
    let mut out = String::with_capacity(sql.len());
    let mut copied = 0;
    for (start, end, text) in edits {
        out.push_str(&sql[copied..*start]);
        out.push_str(text);
        copied = *end;
    }
    out.push_str(&sql[copied..]);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn removes_what_only_postgres_understands() {
        for (postgres, sqlite) in [
            ("'draft'::character varying(10)", Some("'draft'")),
            ("(price > (0)::numeric)", Some("(price > (0))")),
            (
                "((s)::text = ANY ((ARRAY['a'::character varying, 'b'::text])::text[]))",
                Some("((s) IN ('a', 'b'))"),
            ),
            ("now()", Some("CURRENT_TIMESTAMP")),
            (
                "'2020-01-01'::timestamp(3) without time zone",
                Some("'2020-01-01'"),
            ),
            ("gen_random_uuid()", None),
            ("(email ~ '@'::text)", None),
        ] {
            let translated = translate(postgres, EngineKind::Sqlite);
            assert_eq!(translated.as_deref(), sqlite, "{postgres}");
        }
    }

    #[test]
    fn refuses_functions_postgres_does_not_have() {
        assert_eq!(translate("strftime('%s', x)", EngineKind::Postgres), None);
        let check = "length(name) > 0";
        assert_eq!(
            translate(check, EngineKind::Postgres).as_deref(),
            Some(check)
        );
    }
}
