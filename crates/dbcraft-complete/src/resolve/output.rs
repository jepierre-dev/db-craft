//! The columns a query returns.
use std::cell::OnceCell;

use dbcraft_core::EngineKind;

use super::{Col, Resolver};
use crate::names::same;
use crate::query::{sources_at, with_list, Cte, MAX_DEPTH};
use crate::text::{Span, Text};

impl Resolver<'_> {
    /// The columns a query returns.
    pub(crate) fn output(&self, text: &Text, span: Span, ctes: &[Cte], depth: usize) -> Vec<Col> {
        if depth > MAX_DEPTH || !self.spend(1) {
            return Vec::new();
        }
        let (own, main) = with_list(text, span);
        let ctes: Vec<Cte> = ctes.iter().cloned().chain(own).collect();
        let list = match text.keyword(main) {
            "VALUES" => {
                let count = text
                    .group(main + 1)
                    .map_or(0, |row| text.split(row, ",").len());
                let columns = (1..=count).map(|i| Col {
                    name: format!("column{i}"),
                    ..Col::default()
                });
                return columns.collect();
            }
            "SELECT" => main,
            "INSERT" | "UPDATE" | "DELETE" | "REPLACE" => {
                let mut level = text.level((main, span.1));
                match level.find(|&i| text.keyword(i) == "RETURNING") {
                    Some(returning) => returning,
                    None => return Vec::new(),
                }
            }
            _ => {
                return match text.group(main) {
                    Some(inner) if main < span.1 => self.output(text, inner, &ctes, depth + 1),
                    _ => Vec::new(),
                }
            }
        };
        let sources = sources_at(text, (main, span.1), list + 1);
        let columns: Vec<OnceCell<Vec<Col>>> = sources.iter().map(|_| OnceCell::new()).collect();
        let columns_of = |i: usize| {
            columns[i].get_or_init(|| self.source_columns(text, &sources[i], &ctes, depth + 1))
        };
        let of_qualifier = |name: &str| {
            sources.iter().position(|s| {
                let qualifier = self.qualifier(text, s);
                qualifier.is_some_and(|q| same(text.engine, &q, name))
            })
        };
        let mut found = Vec::new();
        for item in text.split(select_list(text, (list, span.1)), ",") {
            let expanded = match star(text, item) {
                Some(None) => (0..sources.len()).flat_map(columns_of).cloned().collect(),
                Some(Some(name)) => {
                    of_qualifier(&name).map_or(Vec::new(), |i| columns_of(i).clone())
                }
                None => {
                    let find = |path: &[String]| {
                        let (name, qualifier) = path.split_last()?;
                        let of = qualifier.last().map(|q| of_qualifier(q));
                        let all = match of {
                            Some(found) => found?..found? + 1,
                            None => 0..sources.len(),
                        };
                        let mut all = all.flat_map(columns_of);
                        all.find(|c| same(text.engine, &c.name, name))
                    };
                    item_column(text, item, find).into_iter().collect()
                }
            };
            if !self.spend(expanded.len()) {
                break;
            }
            found.extend(expanded);
        }
        found
    }

    fn spend(&self, amount: usize) -> bool {
        let left = self.budget.get().checked_sub(amount);
        self.budget.set(left.unwrap_or(0));
        left.is_some()
    }
}

/// What a query returns, without `SELECT DISTINCT ON (...)`.
fn select_list(text: &Text, (keyword, end): Span) -> Span {
    let mut start = keyword + 1;
    if matches!(text.keyword(start), "DISTINCT" | "ALL") {
        start += 1;
        if text.keyword(start) == "ON" {
            start = text.next(start + 1);
        }
    }
    let ends = |&i: &usize| {
        matches!(
            text.keyword(i),
            "WHERE"
                | "GROUP"
                | "HAVING"
                | "ORDER"
                | "LIMIT"
                | "OFFSET"
                | "FETCH"
                | "WINDOW"
                | "UNION"
                | "INTERSECT"
                | "EXCEPT"
                | "INTO"
        ) || crate::query::is_from_clause(text, i)
    };
    let end = text.level((start, end)).find(ends).unwrap_or(end);
    (start, end)
}

/// `*` is `Some(None)`, and `a.*` is `Some(Some(a))`.
fn star(text: &Text, (start, end): Span) -> Option<Option<String>> {
    if end <= start || text.symbol(end - 1) != "*" {
        return None;
    }
    match end - start {
        1 => Some(None),
        _ if text.symbol(end - 2) == "." => Some(text.name(end - 3)),
        _ => None,
    }
}

/// Name and type of one of the expressions a query returns.
fn item_column<'c>(
    text: &Text,
    (start, end): Span,
    find: impl Fn(&[String]) -> Option<&'c Col>,
) -> Option<Col> {
    let last = end.checked_sub(1).filter(|&i| i >= start)?;
    let alias = text.name(last).filter(|_| {
        let before = last.wrapping_sub(1);
        last > start && text.symbol(before) != "." && is_operand_end(text, before)
            || text.keyword(before) == "AS"
    });
    let mut expression = (start, end);
    if alias.is_some() {
        expression.1 = last - usize::from(text.keyword(last - 1) == "AS");
    }
    let cast = text
        .level(expression)
        .filter(|&i| text.symbol(i) == ":" && text.symbol(i + 1) == ":");
    let cast = cast.last().map(|i| text.raw_span((i + 2, expression.1)));
    let path = text.path(start).filter(|(_, next)| *next <= expression.1);
    let whole = path.as_ref().filter(|(_, next)| *next == expression.1);
    let column = whole.and_then(|(path, _)| find(path));
    let name = alias.or_else(|| match (column, &path) {
        (Some(column), _) => Some(column.name.clone()),
        // PostgreSQL names the rest after the function or the column that is converted.
        (None, Some((path, next)))
            if text.engine == EngineKind::Postgres || *next == expression.1 =>
        {
            let is_simple = ["(", ":", ""].contains(&text.symbol(*next));
            path.last().filter(|_| is_simple).cloned()
        }
        _ => None,
    })?;
    let native = column.map(|c| c.native.clone());
    Some(Col {
        name,
        native: native.or(cast.map(str::to_string)).unwrap_or_default(),
        generated: false,
    })
}

/// Whether an expression could end there.
pub(crate) fn is_operand_end(text: &Text, i: usize) -> bool {
    match text.keyword(i) {
        "" => matches!(text.symbol(i), "" | ")" | "]"),
        "END" | "NULL" | "DEFAULT" => true,
        _ => text.name(i).is_some(),
    }
}
