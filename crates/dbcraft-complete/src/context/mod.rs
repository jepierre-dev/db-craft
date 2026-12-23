//! What can be written at the cursor.
mod clause;
mod scope;
mod words;

pub(crate) use clause::{clause, Clause};
pub(crate) use scope::{frames, scope, Frame, Scope};

use words::after_word;

use crate::query::{is_from_clause, is_query, with_list};
use crate::resolve::is_operand_end;
use crate::text::{Span, Text};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Place {
    /// Nothing useful to say, or a new name.
    Nothing,
    Statement,
    /// The statement that uses a `WITH` list.
    AfterWith,
    /// `SELECT` and whatever else starts a query.
    Query,
    Table {
        /// The statement writes to it.
        is_target: bool,
        /// A subquery fits too.
        is_group: bool,
    },
    Operand(Clause),
    AfterOperand(Clause),
    /// List of columns of the table an `INSERT` writes to.
    InsertColumn,
    ConflictColumn,
    /// List of columns of the only table there is.
    TableColumn,
    /// Column to the left of the `=` in an `UPDATE`.
    SetColumn,
    UsingColumn,
    Procedure,
    Type,
    Keywords(&'static [&'static str]),
}

/// Position where the statement starts, after `EXPLAIN` and its options.
pub(crate) fn statement_start(text: &Text, hole: usize) -> usize {
    let mut start = 0;
    if text.keyword(0) == "EXPLAIN" {
        start = 1;
        while start < hole {
            let is_option = text.keyword(start) == "ANALYZE"
                || ["query", "plan", "verbose"]
                    .iter()
                    .any(|w| text.is_word(start, w));
            match text.group(start) {
                Some(options) if options.1 < hole => start = text.next(start),
                _ if is_option => start += 1,
                _ => break,
            }
        }
    }
    start
}

/// `anchor` is where the name under the cursor starts, with its qualifiers.
pub(crate) fn place(text: &Text, frames: &[Frame], anchor: usize) -> Place {
    let Some((frame, outer)) = frames.split_last() else {
        return Place::Nothing;
    };
    let span = frame.span;
    let is_first = anchor <= span.0;
    match frame.open {
        None if is_first => return Place::Statement,
        None => {}
        Some(_) if !is_first && is_query(text, span.0) => {}
        Some(open) => {
            let outer = outer.last().map_or((0, text.len()), |f| f.span);
            if let Some(place) = in_group(text, outer, open, span, anchor) {
                return place;
            }
            if is_first {
                return Place::Operand(Clause::Expression);
            }
        }
    }
    if text.keyword(span.0) == "WITH" {
        let (ctes, main) = with_list(text, span);
        let is_complete = ctes.last().is_some_and(|cte| cte.body.1 + 1 == anchor);
        let is_first = matches!(text.keyword(anchor - 1), "WITH" | "RECURSIVE");
        if anchor <= main && !is_first {
            return match text.symbol(anchor - 1) {
                _ if text.keyword(anchor - 1) == "AS" => {
                    Place::Keywords(&["MATERIALIZED", "NOT MATERIALIZED"])
                }
                "," => Place::Nothing,
                _ if is_complete => Place::AfterWith,
                _ => Place::Keywords(&["AS"]),
            };
        }
    }
    let clause = clause(text, span, anchor);
    after_word(text, span, anchor, clause).unwrap_or_else(|| in_clause(text, span, anchor, clause))
}

/// Lists that mean something because of what comes before the parenthesis.
fn in_group(text: &Text, outer: Span, open: usize, span: Span, anchor: usize) -> Option<Place> {
    let is_first = anchor <= span.0;
    let is_item = is_first || text.symbol(anchor - 1) == ",";
    let before = text.keyword(open.wrapping_sub(1));
    let item = |place| Some(if is_item { place } else { Place::Nothing });
    if before == "USING" {
        return item(Place::UsingColumn);
    }
    if before == "CONFLICT" {
        return item(Place::ConflictColumn);
    }
    let clause = clause(text, outer, open);
    let is_after_name = open > outer.0 && text.name(open - 1).is_some();
    match clause {
        Clause::With if is_after_name => return Some(Place::Nothing),
        Clause::Insert if is_after_name => return item(Place::InsertColumn),
        Clause::Definition if text.keyword(outer.0) == "CREATE" => {
            let is_index = (outer.0..open).any(|i| text.is_word(i, "index"));
            let is_reference = text.keyword(anchor.wrapping_sub(1)) == "REFERENCES";
            return match (is_index, is_reference) {
                (true, _) if is_item => Some(Place::TableColumn),
                (true, _) => None,
                (_, true) => None,
                _ if is_item => Some(Place::Nothing),
                // `name |`, and then whatever goes with the type.
                _ if text.name(anchor - 1).is_some()
                    && (anchor - 1 == span.0 || text.symbol(anchor - 2) == ",") =>
                {
                    Some(Place::Type)
                }
                _ => Some(Place::Keywords(COLUMN_CLAUSES)),
            };
        }
        // `FROM f() AS t (a, b)`.
        Clause::From | Clause::Join if is_after_name => {
            let named = text.keyword(open.wrapping_sub(2)) == "AS" || {
                let previous = text.raw(open.wrapping_sub(2));
                text.name(open.wrapping_sub(2)).is_some() || previous == ")"
            };
            if named {
                return Some(Place::Nothing);
            }
        }
        _ => {}
    }
    if !is_first {
        return None;
    }
    let is_table = match before {
        "FROM" => is_from_clause(text, open - 1),
        "JOIN" | "LATERAL" => true,
        _ => matches!(clause, Clause::From | Clause::Join) && text.symbol(open - 1) == ",",
    };
    match before {
        _ if is_table => Some(Place::Table {
            is_target: false,
            is_group: true,
        }),
        "AS" | "MATERIALIZED" | "EXISTS" => Some(Place::Query),
        "OVER" => Some(Place::Keywords(&["PARTITION BY", "ORDER BY"])),
        "FILTER" => Some(Place::Keywords(&["WHERE"])),
        _ => None,
    }
}

fn in_clause(text: &Text, span: Span, anchor: usize, clause: Clause) -> Place {
    let previous = anchor - 1;
    let symbol = text.symbol(previous);
    if symbol == ":" && text.symbol(previous.wrapping_sub(1)) == ":" {
        return Place::Type;
    }
    if symbol == "," {
        return match clause {
            Clause::From | Clause::Join => Place::Table {
                is_target: false,
                is_group: false,
            },
            Clause::Set => Place::SetColumn,
            Clause::GroupBy
            | Clause::OrderBy
            | Clause::Select
            | Clause::Returning
            | Clause::Expression => Place::Operand(clause),
            _ => Place::Nothing,
        };
    }
    // A `*` ends an expression when it stands for every column, and not when it multiplies.
    let is_star = symbol == "*" && {
        let before = previous.wrapping_sub(1);
        previous == span.0
            || matches!(
                text.keyword(before),
                "SELECT" | "DISTINCT" | "ALL" | "RETURNING"
            )
            || matches!(text.symbol(before), "," | "." | "(")
    };
    let is_literal =
        symbol.is_empty() && text.keyword(previous).is_empty() && text.name(previous).is_none();
    if !is_star && !is_literal && !is_operand_end(text, previous) {
        let is_order = matches!(text.keyword(previous), "ASC" | "DESC");
        return match clause {
            _ if is_order => Place::AfterOperand(clause),
            Clause::Limit
            | Clause::With
            | Clause::Definition
            | Clause::Alter
            | Clause::Insert
            | Clause::Values => Place::Nothing,
            _ => Place::Operand(clause),
        };
    }
    match clause {
        // A statement that this does not know.
        Clause::Expression if !matches!(text.symbol(span.0.wrapping_sub(1)), "(") => Place::Nothing,
        Clause::Set => {
            // Before the `=` there is only a name.
            let item = text.split((span.0, anchor), ",").pop().unwrap_or(span);
            let has_equals = text.level(item).any(|i| text.symbol(i) == "=");
            match has_equals {
                true => Place::AfterOperand(clause),
                false => Place::Nothing,
            }
        }
        Clause::Alter if text.keyword(previous.wrapping_sub(1)) == "COLUMN" => {
            match text.is_word(previous.wrapping_sub(2), "add") {
                true => Place::Type,
                false => Place::Keywords(&[
                    "TYPE",
                    "SET NOT NULL",
                    "DROP NOT NULL",
                    "SET DEFAULT",
                    "DROP DEFAULT",
                    "TO",
                ]),
            }
        }
        _ => Place::AfterOperand(clause),
    }
}

const COLUMN_CLAUSES: &[&str] = &[
    "NOT NULL",
    "PRIMARY KEY",
    "UNIQUE",
    "DEFAULT",
    "REFERENCES",
    "CHECK",
    "COLLATE",
    "GENERATED ALWAYS AS",
    "FOREIGN KEY",
    "CONSTRAINT",
];
