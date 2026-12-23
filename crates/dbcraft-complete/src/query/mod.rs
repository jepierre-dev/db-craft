//! The parts of a query that decide which names exist in it.
mod sources;

pub(crate) use sources::sources_at;

use crate::text::{Span, Text};

/// Nobody nests this much by hand, and it keeps broken text from exhausting the stack.
pub(crate) const MAX_DEPTH: usize = 40;

#[derive(Debug, Clone)]
pub(crate) struct Cte {
    /// Position of its name.
    pub(crate) at: usize,
    pub(crate) name: String,
    pub(crate) columns: Vec<String>,
    pub(crate) body: Span,
    pub(crate) recursive: bool,
}

/// Something with columns in a `FROM`, or the table a statement changes.
#[derive(Debug, Clone)]
pub(crate) struct Source {
    pub(crate) at: usize,
    /// Position of the alias.
    pub(crate) alias: Option<usize>,
    pub(crate) origin: Origin,
    /// `AS t(a, b)`, with the type if there is one.
    pub(crate) columns: Vec<(String, String)>,
    /// It is a name with a meaning of its own, such as `EXCLUDED`.
    pub(crate) fixed_name: Option<&'static str>,
}

#[derive(Debug, Clone)]
pub(crate) enum Origin {
    Named(Vec<String>),
    Function(String),
    Query(Span),
}

/// The `WITH` list of a level, and where what comes after it starts.
pub(crate) fn with_list(text: &Text, (start, end): Span) -> (Vec<Cte>, usize) {
    let mut ctes = Vec::new();
    if text.keyword(start) != "WITH" {
        return (ctes, start);
    }
    let recursive = text.keyword(start + 1) == "RECURSIVE";
    let mut i = start + 1 + usize::from(recursive);
    while let Some(name) = text.name(i).filter(|_| i < end) {
        let at = i;
        i += 1;
        let mut columns = Vec::new();
        if let Some(list) = text.group(i) {
            columns = text
                .split(list, ",")
                .iter()
                .filter_map(|p| text.name(p.0))
                .collect();
            i = text.next(i);
        }
        while matches!(text.keyword(i), "AS" | "NOT" | "MATERIALIZED") {
            i += 1;
        }
        let Some(body) = text.group(i) else {
            break;
        };
        ctes.push(Cte {
            at,
            name,
            columns,
            body,
            recursive,
        });
        i = text.next(i);
        if text.symbol(i) != "," {
            break;
        }
        i += 1;
    }
    (ctes, i.min(end))
}

/// Whether what starts there has names of its own, instead of being part of an expression.
pub(crate) fn is_query(text: &Text, start: usize) -> bool {
    matches!(
        text.keyword(start),
        "SELECT" | "WITH" | "VALUES" | "INSERT" | "UPDATE" | "DELETE" | "MERGE"
    ) || (text.keyword(start) == "REPLACE" && text.keyword(start + 1) == "INTO")
}

/// The branch of a `UNION` and the like that contains `position`.
pub(crate) fn branch(text: &Text, (mut start, end): Span, position: usize) -> Span {
    let is_union = |i: &usize| matches!(text.keyword(*i), "UNION" | "INTERSECT" | "EXCEPT");
    for i in text.level((start, end)).filter(is_union) {
        if i >= position {
            return (start, i);
        }
        start = i + 1;
        if matches!(text.keyword(start), "ALL" | "DISTINCT") {
            start += 1;
        }
    }
    (start, end)
}

/// Length of `IF [NOT] EXISTS`.
pub(crate) fn exists_clause(text: &Text, i: usize) -> usize {
    match (text.keyword(i), text.keyword(i + 1), text.keyword(i + 2)) {
        ("IF", "EXISTS", _) => 2,
        ("IF", "NOT", "EXISTS") => 3,
        _ => 0,
    }
}

/// `a IS DISTINCT FROM b` and `extract(year FROM a)` have nothing to do with tables.
pub(crate) fn is_from_clause(text: &Text, i: usize) -> bool {
    let is_comparison = text.keyword(i.wrapping_sub(1)) == "DISTINCT"
        && matches!(text.keyword(i.wrapping_sub(2)), "IS" | "NOT");
    text.keyword(i) == "FROM" && !is_comparison
}
