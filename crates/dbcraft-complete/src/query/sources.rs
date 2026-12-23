use super::{
    branch, exists_clause, is_from_clause, is_query, with_list, Origin, Source, MAX_DEPTH,
};
use crate::text::{Span, Text};

/// What the columns written at `position` may belong to. `main` is where the statement starts,
/// after its `WITH`.
pub(crate) fn sources_at(text: &Text, (main, end): Span, position: usize) -> Vec<Source> {
    let mut sources = Vec::new();
    match text.keyword(main) {
        "INSERT" | "REPLACE" => {
            let into = text.level((main, end)).find(|&i| text.keyword(i) == "INTO");
            let Some((target, next)) = into.and_then(|i| source(text, i + 1, end)) else {
                return sources;
            };
            let level = || text.level((next.min(end), end));
            let select = level().find(|&i| matches!(text.keyword(i), "SELECT" | "WITH"));
            let tail = level().find(|&i| {
                text.keyword(i) == "RETURNING"
                    || (text.keyword(i) == "ON" && text.keyword(i + 1) == "CONFLICT")
            });
            let in_tail = tail.is_some_and(|i| position > i);
            match select.filter(|&i| i < position && !in_tail) {
                Some(select) => {
                    let query = (select, tail.unwrap_or(end));
                    let query = (with_list(text, query).1, query.1);
                    collect(text, branch(text, query, position), false, 0, &mut sources);
                }
                None => {
                    let is_conflict = tail.is_some_and(|i| text.keyword(i) == "ON");
                    let excluded = Source {
                        alias: None,
                        columns: Vec::new(),
                        fixed_name: Some("excluded"),
                        ..target.clone()
                    };
                    sources.push(target);
                    if in_tail && is_conflict {
                        sources.push(excluded);
                    }
                }
            }
        }
        "ALTER" | "CREATE" | "TRUNCATE" => {
            let mut level = text.level((main, end));
            let is_target = |&i: &usize| {
                let is_index = text.is_word(main + 1, "index") || text.is_word(main + 2, "index");
                match text.keyword(i) {
                    "TABLE" => text.keyword(main) == "ALTER",
                    "ON" => is_index,
                    _ => false,
                }
            };
            if let Some(i) = level.find(is_target) {
                let i = i + 1 + exists_clause(text, i + 1);
                sources.extend(source(text, i, end).map(|(source, _)| source));
            }
        }
        _ => collect(
            text,
            branch(text, (main, end), position),
            false,
            0,
            &mut sources,
        ),
    }
    sources
}

/// Walks a level collecting every table of its `FROM`, wherever it is.
fn collect(text: &Text, span: Span, mut expects: bool, depth: usize, found: &mut Vec<Source>) {
    if depth > MAX_DEPTH {
        return;
    }
    let is_delete = text.keyword(span.0) == "DELETE";
    let mut in_from = expects;
    let mut i = span.0;
    while i < span.1 {
        match text.keyword(i) {
            "FROM" if is_from_clause(text, i) => (in_from, expects) = (true, true),
            "UPDATE" if i == span.0 => (in_from, expects) = (true, true),
            "JOIN" => (in_from, expects) = (true, true),
            "USING" if is_delete && text.symbol(i + 1) != "(" => (in_from, expects) = (true, true),
            "WHERE" | "GROUP" | "ORDER" | "HAVING" | "LIMIT" | "OFFSET" | "WINDOW"
            | "RETURNING" | "SET" | "SELECT" | "FETCH" | "FOR" | "VALUES" => {
                (in_from, expects) = (false, false)
            }
            "ONLY" | "LATERAL" => {}
            _ if in_from && text.symbol(i) == "," => expects = true,
            _ if expects => {
                expects = false;
                if let Some(inner) = text.group(i).filter(|g| !is_query(text, g.0)) {
                    // `FROM (a JOIN b ON ...)`.
                    collect(text, inner, true, depth + 1, found);
                } else if let Some((source, next)) = source(text, i, span.1) {
                    found.push(source);
                    i = next;
                    continue;
                }
            }
            _ => {}
        }
        i = text.next(i);
    }
}

/// Reads a table, function or subquery with its alias, and says where it ends.
fn source(text: &Text, at: usize, end: usize) -> Option<(Source, usize)> {
    if at >= end {
        return None;
    }
    let (origin, mut i) = match text.group(at) {
        Some(inner) => (Origin::Query(inner), text.next(at)),
        None => {
            let (mut path, next) = text.path(at)?;
            // `INSERT INTO t (a, b)` is a list of columns, not a call.
            let is_call = text.symbol(next) == "(" && text.keyword(at.wrapping_sub(1)) != "INTO";
            if is_call && text.keyword(at.wrapping_sub(1)) != "ON" {
                (Origin::Function(path.pop()?), text.next(next))
            } else {
                (Origin::Named(path), next)
            }
        }
    };
    let has_as = text.keyword(i) == "AS";
    i += usize::from(has_as);
    let alias = text
        .name(i)
        .filter(|_| i < end && (has_as || is_alias(text, i)));
    let alias = alias.map(|_| i);
    i += usize::from(alias.is_some());
    let mut columns = Vec::new();
    let is_insert = text.keyword(at.wrapping_sub(1)) == "INTO";
    if let Some(list) = text.group(i).filter(|_| alias.is_some() && !is_insert) {
        for part in text.split(list, ",") {
            let Some(name) = text.name(part.0) else {
                continue;
            };
            columns.push((name, text.raw_span((part.0 + 1, part.1)).to_string()));
        }
        i = text.next(i);
    }
    let source = Source {
        at,
        alias,
        origin,
        columns,
        fixed_name: None,
    };
    Some((source, i.min(end)))
}

/// Words that may follow a table without being its alias, and are not in `KEYWORDS`.
fn is_alias(text: &Text, i: usize) -> bool {
    let soft = !text.keyword(i).is_empty();
    let other = [
        "tablesample",
        "indexed",
        "overriding",
        "with",
        "do",
        "matched",
    ];
    !soft && !other.iter().any(|word| text.is_word(i, word))
}

#[cfg(test)]
mod tests {
    use dbcraft_core::EngineKind;

    use super::*;

    fn names(sql: &str) -> Vec<String> {
        let text = Text::new(sql, EngineKind::Postgres);
        let (_, main) = with_list(&text, (0, text.len()));
        sources_at(&text, (main, text.len()), text.len())
            .iter()
            .map(|s| {
                let alias = s.alias.map_or("-", |i| text.raw(i));
                let origin = match &s.origin {
                    Origin::Named(path) => path.join("."),
                    Origin::Function(name) => format!("{name}()"),
                    Origin::Query(span) => format!("({})", text.raw_span(*span)),
                };
                format!("{origin} {}", s.fixed_name.unwrap_or(alias))
            })
            .collect()
    }

    #[test]
    fn finds_every_table_of_a_statement() {
        for (sql, expected) in [
            (
                "select * from a, s.b as x join c y on (y.i, 1) = (x.i, 2), d",
                "a -|s.b x|c y|d -",
            ),
            (
                "select 1 from (a join b k on true) left join only c",
                "a -|b k|c -",
            ),
            (
                "select 1 from (select 1 from z) q, f(1, 2) g",
                "(select 1 from z) q|f() g",
            ),
            (
                "select a is not distinct from b, (select 1 from z) from t",
                "t -",
            ),
            ("select 1 from a union all select 2 from b", "b -"),
            ("update t set a = 1 from u x where", "t -|u x"),
            ("delete from t using u where", "t -|u -"),
            (
                "insert into t (a, b) values (1, 2) on conflict (a) do update set",
                "t -|t excluded",
            ),
            ("insert into t (a) select b from u where", "u -"),
            ("insert into t as k (a) select b from u returning", "t k"),
            ("with x as (select 1) select * from x", "x -"),
            ("select from from from", ""),
        ] {
            assert_eq!(names(sql).join("|"), expected, "{sql}");
        }
    }

    #[test]
    fn absurd_nesting_does_not_exhaust_the_stack() {
        assert_eq!(
            names(&format!("select 1 from {}", "(".repeat(100_000))).len(),
            0
        );
    }
}
