use dbcraft_core::domain::schema::{ColumnType, LogicalType, SchemaModel};
use dbcraft_core::services::sql_lexer::tokenize_for;
use dbcraft_core::EngineKind;

use crate::edit::EditError;

/// Types worth offering, as the engine writes them.
pub fn common_types(engine: EngineKind) -> &'static [&'static str] {
    match engine {
        EngineKind::Postgres => &[
            "bigint",
            "integer",
            "smallint",
            "text",
            "character varying(255)",
            "boolean",
            "numeric(12,2)",
            "double precision",
            "date",
            "timestamp with time zone",
            "timestamp without time zone",
            "uuid",
            "jsonb",
            "bytea",
        ],
        EngineKind::Sqlite => &[
            "INTEGER", "TEXT", "REAL", "NUMERIC", "BLOB", "BOOLEAN", "DATE", "DATETIME",
        ],
    }
}

/// The type as PostgreSQL will show it once it is created, so that `int` and `integer` are not
/// taken for a change. Anything unknown stays as it was written.
pub fn canonical_type(engine: EngineKind, written: &str) -> String {
    let written = written.split_whitespace().collect::<Vec<_>>().join(" ");
    if engine == EngineKind::Sqlite {
        return written;
    }
    let (item, array) = match written.strip_suffix("[]") {
        Some(item) => (item.trim_end(), "[]"),
        None => (written.as_str(), ""),
    };
    let (base, arguments) = match item.split_once('(') {
        Some((base, rest)) if rest.ends_with(')') => (base.trim_end(), format!("({rest}")),
        _ => (item, String::new()),
    };
    let name = match base.to_ascii_lowercase().as_str() {
        "int" | "int4" => "integer",
        "int2" => "smallint",
        "int8" => "bigint",
        "bool" => "boolean",
        "float4" => "real",
        "float8" | "float" => "double precision",
        "decimal" => "numeric",
        "varchar" => "character varying",
        "char" => "character",
        "timestamptz" if arguments.is_empty() => "timestamp with time zone",
        "timestamp" if arguments.is_empty() => "timestamp without time zone",
        "time" if arguments.is_empty() => "time without time zone",
        "timetz" if arguments.is_empty() => "time with time zone",
        lower @ ("integer" | "smallint" | "bigint" | "boolean" | "real" | "double precision"
        | "numeric" | "text" | "character varying" | "character" | "date" | "uuid"
        | "json" | "jsonb" | "bytea" | "interval") => {
            return format!("{lower}{}{array}", arguments.replace(' ', ""));
        }
        _ => return written,
    };
    format!("{name}{}{array}", arguments.replace(' ', ""))
}

pub(crate) fn column_type(model: &SchemaModel, written: &str) -> Result<ColumnType, EditError> {
    let native = canonical_type(model.engine, written);
    check_fragment(&native, "El tipo", model.engine)?;
    if model.engine == EngineKind::Postgres {
        if native.is_empty() {
            return Err(EditError::refused("Falta el tipo de la columna."));
        }
        if native.to_ascii_lowercase().contains("serial") {
            return Err(EditError::refused(
                "«serial» no es un tipo de verdad: usa integer o bigint. La clave de una tabla \
                 nueva ya se numera sola.",
            ));
        }
    }
    let is_enum = model
        .enums
        .iter()
        .any(|e| crate::edits::is_type(&native, e));
    Ok(ColumnType {
        logical: match is_enum {
            true => LogicalType::Enum,
            false => LogicalType::from_native(model.engine, &native),
        },
        native,
    })
}

/// Text that goes into the middle of a statement: it cannot end it and start another one.
pub(crate) fn check_fragment(sql: &str, what: &str, engine: EngineKind) -> Result<(), EditError> {
    let tokens = tokenize_for(sql, engine);
    let mut depth = 0_i32;
    for token in &tokens {
        match token.text(sql) {
            "(" => depth += 1,
            ")" => depth -= 1,
            _ => {}
        }
        if token.is_symbol(sql, ";") || depth < 0 {
            return Err(EditError::refused(format!("{what} no es válido: {sql}")));
        }
    }
    // Comments are not tokens, and one at the end would swallow the rest of the statement.
    let end = tokens.last().map_or(0, |t| t.end);
    let has_rest = !sql[end..].trim().is_empty();
    let is_open = tokens.last().is_some_and(|t| {
        let text = t.text(sql);
        text.starts_with(['\'', '"']) && (text.len() < 2 || !text.ends_with(['\'', '"']))
    });
    if depth != 0 || has_rest || is_open {
        return Err(EditError::refused(format!("{what} está incompleto: {sql}")));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn aliases_become_the_name_postgres_shows() {
        for (written, shown) in [
            ("INT", "integer"),
            ("varchar( 20 )", "character varying(20)"),
            ("decimal(10, 2)", "numeric(10,2)"),
            ("int4[]", "integer[]"),
            ("timestamptz", "timestamp with time zone"),
            ("timestamp(3) with time zone", "timestamp(3) with time zone"),
            ("ventas.\"Estado\"", "ventas.\"Estado\""),
        ] {
            assert_eq!(canonical_type(EngineKind::Postgres, written), shown);
        }
        assert_eq!(
            canonical_type(EngineKind::Sqlite, "varchar(20)"),
            "varchar(20)"
        );
    }

    #[test]
    fn a_fragment_cannot_escape_its_statement() {
        for good in [
            "0",
            "'a;b'",
            "now()",
            "nextval('a_seq'::regclass)",
            "'it''s'",
        ] {
            assert!(
                check_fragment(good, "x", EngineKind::Postgres).is_ok(),
                "{good}"
            );
        }
        for (hidden, engine) in [
            ("0 -- \r); DROP TABLE a\n + 1", EngineKind::Postgres),
            ("0 /* /* */ ); DROP TABLE a -- */\n + 1", EngineKind::Sqlite),
        ] {
            assert!(check_fragment(hidden, "x", engine).is_err(), "{hidden}");
        }
        for bad in ["0; DROP TABLE a", "1)", "(1", "0 -- x", "'abc", "0 /* "] {
            assert!(
                check_fragment(bad, "x", EngineKind::Postgres).is_err(),
                "{bad}"
            );
        }
    }
}
