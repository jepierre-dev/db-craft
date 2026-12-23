use dbcraft_core::EngineKind;

use super::{Clause, Place};
use crate::query::{exists_clause, is_from_clause};
use crate::text::{Span, Text};

/// Cases that depend on the previous word more than on anything else.
pub(super) fn after_word(text: &Text, span: Span, anchor: usize, clause: Clause) -> Option<Place> {
    let previous = anchor - 1;
    let before = text.keyword(previous.wrapping_sub(1));
    let table = |is_target| {
        Some(Place::Table {
            is_target,
            is_group: false,
        })
    };
    let keywords = |words| Some(Place::Keywords(words));
    match text.keyword(previous) {
        "FROM" if !is_from_clause(text, previous) => Some(Place::Operand(clause)),
        "FROM" if clause == Clause::Expression && before != "DELETE" => {
            // `extract(year FROM |)`. With a query it would be another clause.
            Some(Place::Operand(clause))
        }
        "FROM" => table(before == "DELETE"),
        "JOIN" | "ONLY" | "LATERAL" | "REFERENCES" => table(false),
        "INTO" if matches!(text.keyword(span.0), "SELECT") => Some(Place::Nothing),
        "INTO" | "TRUNCATE" => table(true),
        "UPDATE" => match before {
            "DO" => keywords(&["SET"]),
            "FOR" => keywords(&["OF", "NOWAIT", "SKIP LOCKED"]),
            _ => table(true),
        },
        "USING" if clause == Clause::From => table(false),
        "TABLE" | "VIEW" if text.keyword(span.0) == "CREATE" => Some(Place::Nothing),
        "TABLE" | "VIEW" => table(true),
        "EXISTS" if previous >= 2 && exists_clause(text, previous - 1) == 2 => table(true),
        "EXISTS" if text.keyword(span.0) == "CREATE" => Some(Place::Nothing),
        "VACUUM" | "ANALYZE" if previous == span.0 => table(true),
        "ON" if clause == Clause::Definition => table(true),
        "ON" if clause == Clause::Values => keywords(&["CONFLICT"]),
        "ON" if clause == Clause::Select => Some(Place::Nothing),
        "WITH" if previous == span.0 => keywords(&["RECURSIVE"]),
        "RECURSIVE" | "VALUES" | "LIMIT" | "OFFSET" | "FETCH" | "OVER" | "FILTER" => {
            Some(Place::Nothing)
        }
        "AS" if text.keyword(span.0) == "CREATE" => Some(Place::Query),
        "AS" if clause == Clause::Expression => Some(Place::Type),
        "AS" => Some(Place::Nothing),
        "SET" if clause == Clause::Set => Some(Place::SetColumn),
        "SET" => Some(Place::Nothing),
        "GROUP" | "ORDER" | "PARTITION" => keywords(&["BY"]),
        "LEFT" | "RIGHT" | "FULL" => keywords(&["JOIN", "OUTER JOIN"]),
        "INNER" | "CROSS" | "OUTER" | "NATURAL" => keywords(&["JOIN"]),
        "INSERT" => keywords(&["INTO"]),
        "DELETE" => keywords(&["FROM"]),
        "REPLACE" if previous == span.0 => keywords(&["INTO"]),
        "PRIMARY" | "FOREIGN" => keywords(&["KEY"]),
        "IS" => keywords(&[
            "NULL",
            "NOT NULL",
            "TRUE",
            "FALSE",
            "DISTINCT FROM",
            "NOT DISTINCT FROM",
        ]),
        "NOT" if before == "IS" => keywords(&["NULL", "TRUE", "FALSE", "DISTINCT FROM"]),
        "UNION" | "INTERSECT" | "EXCEPT" => keywords(&["SELECT", "VALUES", "ALL"]),
        "ALL" if matches!(before, "UNION" | "INTERSECT" | "EXCEPT") => {
            keywords(&["SELECT", "VALUES"])
        }
        "CONFLICT" if text.engine == EngineKind::Sqlite => {
            keywords(&["DO NOTHING", "DO UPDATE SET"])
        }
        "CONFLICT" => keywords(&["DO NOTHING", "DO UPDATE SET", "ON CONSTRAINT"]),
        "DO" => keywords(&["NOTHING", "UPDATE SET"]),
        "CALL" => Some(Place::Procedure),
        "CREATE" => keywords(&[
            "TABLE",
            "INDEX",
            "UNIQUE INDEX",
            "VIEW",
            "MATERIALIZED VIEW",
            "SCHEMA",
            "TYPE",
            "FUNCTION",
            "TRIGGER",
            "TEMPORARY TABLE",
        ]),
        "DROP" if previous == span.0 => keywords(&[
            "TABLE",
            "INDEX",
            "VIEW",
            "MATERIALIZED VIEW",
            "SCHEMA",
            "TYPE",
            "FUNCTION",
            "TRIGGER",
        ]),
        "ALTER" if previous == span.0 => keywords(&["TABLE", "INDEX", "VIEW", "SCHEMA", "TYPE"]),
        "DROP" | "ALTER" | "RENAME" if clause == Clause::Alter => {
            keywords(&["COLUMN", "CONSTRAINT", "TO"])
        }
        "COLUMN" if matches!(before, "DROP" | "ALTER" | "RENAME") => Some(Place::TableColumn),
        "COLUMN" | "CONSTRAINT" | "INDEX" | "TO" => Some(Place::Nothing),
        "CASE" => Some(Place::Operand(clause)),
        _ => None,
    }
}
