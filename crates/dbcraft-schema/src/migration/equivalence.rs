use dbcraft_core::domain::schema::{ConstraintKind, ObjectId, OpaqueKind, SchemaModel};
use dbcraft_core::services::sql_lexer::tokenize;
use dbcraft_core::EngineKind;

use crate::convert::without_casts;
use crate::diff::{diff, Action, Change, ColumnAspect};
use crate::sql_text::normalized;

/// How the database ended up compared to its design, in Spanish and ready to be shown.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Differences {
    /// The structure is not the designed one.
    pub structural: Vec<String>,
    /// Same object, but the engine keeps its SQL written in another way. It cannot be proved that
    /// both texts mean the same, so somebody should have a look.
    pub rewritten: Vec<String>,
}

pub fn differences(design: &SchemaModel, actual: &SchemaModel) -> Differences {
    let (expected, found) = (comparable(design, "d"), comparable(actual, "a"));
    let mut result = Differences::default();
    for change in diff(&found, &expected).changes {
        let list = if is_only_text(&change, &found, &expected) {
            &mut result.rewritten
        } else {
            &mut result.structural
        };
        list.push(change.action.to_string());
    }
    result
}

/// Whether the object is there and only an expression or a definition is written differently.
fn is_only_text(change: &Change, found: &SchemaModel, expected: &SchemaModel) -> bool {
    match &change.action {
        Action::AlterOpaque(..) => true,
        Action::AlterColumn { aspect, .. } => match aspect {
            ColumnAspect::Default { from, to } => from.is_some() && to.is_some(),
            ColumnAspect::Generated => {
                let stored = |model: &SchemaModel, name: &str, column: &str| {
                    let mut tables = model.tables.iter().filter(|t| t.name.to_string() == name);
                    let found = tables.find_map(|t| t.column(column))?;
                    found.generated.as_ref().map(|g| g.stored)
                };
                let Action::AlterColumn { table, column, .. } = &change.action else {
                    return false;
                };
                let table = table.to_string();
                let before = stored(found, &table, column);
                before.is_some() && before == stored(expected, &table, column)
            }
            _ => false,
        },
        Action::AlterConstraint { table, constraint } => [found, expected].iter().all(|model| {
            let table = model.table(table);
            let mut items = table.into_iter().flat_map(|t| &t.constraints);
            items.any(|item| {
                item.name.as_ref() == Some(constraint)
                    && matches!(item.kind, ConstraintKind::Check { .. })
            })
        }),
        _ => false,
    }
}

/// The model without what the engine is free to change: identities, names it makes up, and the
/// way PostgreSQL prints types and expressions.
fn comparable(model: &SchemaModel, side: &str) -> SchemaModel {
    let mut model = model.clone();
    let mut count = 0;
    // Names decide what is the same: a new object has another identity once it is created.
    let mut next = || {
        count += 1;
        ObjectId::from_name(&format!("{side}{count}"))
    };
    let is_postgres = model.engine == EngineKind::Postgres;
    let text = |sql: &mut String| {
        if is_postgres {
            *sql = comparable_expression(sql);
        }
    };
    for table in &mut model.tables {
        table.id = next();
        for column in &mut table.columns {
            column.id = next();
            if is_postgres {
                column.column_type.native = comparable_type(&column.column_type.native);
            }
            column.default.iter_mut().for_each(text);
            if let Some(generated) = &mut column.generated {
                text(&mut generated.expression);
            }
        }
        for item in &mut table.constraints {
            item.id = next();
            if let ConstraintKind::Check { expression } = &mut item.kind {
                text(expression);
            }
        }
        for index in &mut table.indexes {
            index.id = next();
            index.predicate.iter_mut().for_each(text);
            for part in &mut index.parts {
                if let dbcraft_core::domain::schema::IndexKey::Expression(sql) = &mut part.key {
                    text(sql);
                }
            }
        }
    }
    model.enums.iter_mut().for_each(|e| e.id = next());
    for object in &mut model.opaque {
        object.id = next();
        if matches!(object.kind, OpaqueKind::View | OpaqueKind::MaterializedView) {
            object.definition.iter_mut().for_each(text);
        }
    }
    model
}

fn comparable_expression(sql: &str) -> String {
    let sql = without_casts(sql);
    let tokens = tokenize(&sql);
    let kept = tokens
        .iter()
        .filter(|t| !t.is_symbol(&sql, "(") && !t.is_symbol(&sql, ")"));
    let words: Vec<&str> = kept.map(|t| t.text(&sql)).collect();
    normalized(&words.join(" "))
}

/// PostgreSQL knows many types by several names and always prints the same one.
fn comparable_type(native: &str) -> String {
    normalized(&official_type(native))
}

fn official_type(native: &str) -> String {
    let text = native.trim().to_ascii_lowercase();
    if let Some(item) = text.strip_suffix("[]") {
        return format!("{}[]", official_type(item));
    }
    let (base, rest) = match text.find('(') {
        Some(start) => text.split_at(start),
        None => (text.as_str(), ""),
    };
    let arguments: String = rest.chars().filter(|c| !c.is_whitespace()).collect();
    let (precision, suffix) = match arguments.find(')') {
        Some(end) => arguments.split_at(end + 1),
        None => (arguments.as_str(), ""),
    };
    let with_zone = |name: &str| format!("{name}{precision} with time zone");
    let without_zone = |name: &str| format!("{name}{precision} without time zone");
    match base.trim() {
        "varchar" => format!("character varying{precision}"),
        "char" | "character" if precision.is_empty() => "character(1)".to_string(),
        "char" => format!("character{precision}"),
        "varbit" => format!("bit varying{precision}"),
        "int" | "int4" => "integer".to_string(),
        "int8" => "bigint".to_string(),
        "int2" => "smallint".to_string(),
        "bool" => "boolean".to_string(),
        "float4" => "real".to_string(),
        "float8" | "float" => "double precision".to_string(),
        "decimal" | "numeric" => {
            let precision = match precision.contains(',') || precision.is_empty() {
                true => precision.to_string(),
                false => precision.replace(')', ",0)"),
            };
            format!("numeric{precision}")
        }
        "timestamptz" => with_zone("timestamp"),
        "timetz" => with_zone("time"),
        name @ ("timestamp" | "time") => match suffix {
            "withtimezone" => with_zone(name),
            _ => without_zone(name),
        },
        // Quoted names keep their case.
        _ => native.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn types_have_one_name() {
        for (design, engine) in [
            ("VARCHAR(20)", "character varying(20)"),
            ("int4[]", "integer[]"),
            ("numeric(10)", "numeric(10,0)"),
            ("timestamptz(3)", "timestamp(3) with time zone"),
            ("timestamp", "timestamp without time zone"),
        ] {
            assert_eq!(comparable_type(design), comparable_type(engine));
        }
        for (a, b) in [
            ("timestamptz(3)", "timestamptz"),
            ("varchar(2)", "varchar(3)"),
            ("app.\"Mood\"", "app.mood"),
        ] {
            assert_ne!(comparable_type(a), comparable_type(b));
        }
    }

    #[test]
    fn expressions_ignore_what_postgres_adds() {
        let (design, engine) = (
            "price > 0 AND a = 'x'",
            "((price > 0::numeric) AND (a = 'x'::text))",
        );
        assert_eq!(comparable_expression(design), comparable_expression(engine));
        assert_ne!(
            comparable_expression("a > 0"),
            comparable_expression("a > 1")
        );
    }
}
