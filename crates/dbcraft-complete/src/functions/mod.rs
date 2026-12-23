//! The functions each engine brings. Those of the user are in the schema.
mod postgres;
mod sqlite;

use dbcraft_core::EngineKind;

#[derive(Debug, Clone, Copy)]
pub(crate) struct Builtin {
    pub(crate) name: &'static str,
    /// Arguments, in Spanish. `None` if it is written without parentheses.
    pub(crate) arguments: Option<&'static str>,
    pub(crate) returns: &'static str,
    /// It belongs in a `FROM`.
    pub(crate) returns_rows: bool,
}

/// Each line is `name|arguments|result`. `*` at the start means that it returns rows, and `-` as
/// arguments, that it is written without parentheses.
pub(crate) fn builtins(engine: EngineKind) -> impl Iterator<Item = Builtin> {
    let lines = match engine {
        EngineKind::Postgres => postgres::FUNCTIONS,
        EngineKind::Sqlite => sqlite::FUNCTIONS,
    };
    lines.lines().filter_map(|line| {
        let mut parts = line.split('|');
        let name = parts.next()?;
        let arguments = parts.next()?;
        Some(Builtin {
            name: name.trim_start_matches('*'),
            arguments: Some(arguments).filter(|a| *a != "-"),
            returns: parts.next()?,
            returns_rows: name.starts_with('*'),
        })
    })
}

/// What a call without arguments still needs. The cursor goes before its last parenthesis.
pub(crate) fn rest_of_call(name: &str) -> &'static str {
    match name {
        "row_number" | "rank" | "dense_rank" | "percent_rank" | "cume_dist" => " OVER ()",
        "mode" => " WITHIN GROUP (ORDER BY )",
        _ => "",
    }
}

pub(crate) fn types(engine: EngineKind) -> impl Iterator<Item = &'static str> {
    let names = match engine {
        EngineKind::Postgres => postgres::TYPES,
        EngineKind::Sqlite => sqlite::TYPES,
    };
    names.split(',').map(str::trim)
}
