use dbcraft_core::domain::schema::{Column, LogicalType, Risk, Table, TableOption};
use dbcraft_core::EngineKind;

use crate::diff::type_change_risk;
use crate::sql_text::{quote, string_literal};

/// Condition met by the values that cannot take their new type. `None` if they all can, or if
/// there is no way to know beforehand. Values that are merely shortened are not counted here:
/// that is a loss, and it needs a confirmation of its own.
pub(crate) fn conversion_failure(
    (old_table, old): (&Table, &Column),
    (new_table, new): (&Table, &Column),
    engine: EngineKind,
) -> Option<String> {
    let name = quote(&old.name);
    match engine {
        EngineKind::Postgres => postgres_failure(&name, old, new),
        EngineKind::Sqlite => sqlite_failure(&name, (old_table, old), (new_table, new)),
    }
}

fn postgres_failure(name: &str, old: &Column, new: &Column) -> Option<String> {
    use LogicalType::*;
    let (from, to) = (&old.column_type.logical, &new.column_type.logical);
    let is_text = |t: &LogicalType| matches!(t, Text | Varchar(_) | Char(_));
    let is_whole = |t: &LogicalType| matches!(t, SmallInt | Integer | BigInt);
    let is_number = |t: &LogicalType| is_whole(t) || matches!(t, Decimal { .. } | Real | Double);
    let value = if is_text(to) {
        return None;
    } else if is_text(from) || matches!(from, Enum) {
        format!("{name}::text")
    } else if is_number(from) && is_number(to) && type_change_risk(from, to) != Risk::Safe {
        match (from, is_whole(to)) {
            // The conversion rounds, but the text of a decimal is not a valid integer.
            (Decimal { .. }, true) => format!("round({name})::text"),
            (Real | Double, true) => format!("round({name}::double precision)::numeric::text"),
            _ => format!("{name}::text"),
        }
    } else {
        return None;
    };
    let native = string_literal(&new.column_type.native, EngineKind::Postgres);
    Some(format!(
        "{name} IS NOT NULL AND NOT pg_input_is_valid({value}, {native})"
    ))
}

fn sqlite_failure(
    name: &str,
    (old_table, old): (&Table, &Column),
    (new_table, new): (&Table, &Column),
) -> Option<String> {
    let is_strict = |table: &Table| table.options.contains(&TableOption::Strict);
    let (from, to) = (affinity(old), affinity(new));
    let becomes_strict = is_strict(new_table) && !is_strict(old_table);
    let was_key = is_rowid_alias(old_table, old);
    let becomes_key = is_rowid_alias(new_table, new) && !was_key;
    if was_key || from == to && !becomes_strict && !becomes_key {
        return None;
    }
    // Comparing with a number makes SQLite try to convert the value, without rounding it.
    let not_a_number = format!("{name} IS NOT CAST({name} AS NUMERIC)");
    let not_whole = format!("CAST({name} AS NUMERIC) <> CAST({name} AS INTEGER)");
    let failure = match to {
        Affinity::Integer if is_strict(new_table) || becomes_key => {
            format!("({not_a_number} OR {not_whole})")
        }
        Affinity::Integer | Affinity::Real | Affinity::Numeric => not_a_number,
        Affinity::Text if is_strict(new_table) => format!("typeof({name}) = 'blob'"),
        Affinity::Blob if is_strict(new_table) => format!("typeof({name}) <> 'blob'"),
        Affinity::Text | Affinity::Blob | Affinity::Any => return None,
    };
    Some(format!("{name} IS NOT NULL AND {failure}"))
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Affinity {
    Integer,
    Text,
    Blob,
    Real,
    Numeric,
    /// The `ANY` of a `STRICT` table.
    Any,
}

/// The rules of the SQLite documentation, in the same order.
fn affinity(column: &Column) -> Affinity {
    let native = column.column_type.native.to_ascii_uppercase();
    let has = |words: &[&str]| words.iter().any(|word| native.contains(word));
    if has(&["INT"]) {
        Affinity::Integer
    } else if has(&["CHAR", "CLOB", "TEXT"]) {
        Affinity::Text
    } else if has(&["BLOB"]) || native.is_empty() {
        Affinity::Blob
    } else if has(&["REAL", "FLOA", "DOUB"]) {
        Affinity::Real
    } else if native == "ANY" {
        Affinity::Any
    } else {
        Affinity::Numeric
    }
}

/// An `INTEGER PRIMARY KEY` is another name for the row number, and only accepts integers.
pub(crate) fn is_rowid_alias(table: &Table, column: &Column) -> bool {
    let native = &column.column_type.native;
    let is_key = column.identity.is_some()
        || table
            .primary_key()
            .is_some_and(|key| key.len() == 1 && key[0].eq_ignore_ascii_case(&column.name));
    is_key
        && native.eq_ignore_ascii_case("INTEGER")
        && !table.options.contains(&TableOption::WithoutRowid)
}
