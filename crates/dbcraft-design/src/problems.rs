use std::collections::{HashMap, HashSet};

use dbcraft_core::domain::schema::{
    Column, ConstraintKind, LogicalType, ObjectId, OpaqueKind, SchemaModel, Table,
};
use dbcraft_core::services::sql_lexer::{tokenize, TokenKind};
use dbcraft_core::EngineKind;
use dbcraft_schema::{validate, Problem, Severity};

pub fn problems(base: &SchemaModel, current: &SchemaModel) -> Vec<Problem> {
    let mut found = validate(current);
    if current.engine == EngineKind::Postgres {
        foreign_key_types(current, &mut found);
    }
    lost_by_views(base, current, &mut found);
    if found.is_empty() {
        return found;
    }
    let mut before = validate(base);
    if base.engine == EngineKind::Postgres {
        foreign_key_types(base, &mut before);
    }
    found.retain(|problem| !before.contains(problem));
    found
}

/// PostgreSQL has to be able to compare both ends of a foreign key.
fn foreign_key_types(model: &SchemaModel, found: &mut Vec<Problem>) {
    let tables: HashMap<_, &Table> = model.tables.iter().map(|t| (&t.name, t)).collect();
    for table in &model.tables {
        for (constraint, key) in table.foreign_keys() {
            let Some(target) = tables.get(&key.referenced_table) else {
                continue;
            };
            for (own, other) in key.columns.iter().zip(&key.referenced_columns) {
                let (Some(a), Some(b)) = (table.column(own), target.column(other)) else {
                    continue;
                };
                if !are_comparable(a, b) {
                    found.push(Problem {
                        object: constraint.id.clone(),
                        severity: Severity::Error,
                        message: format!(
                            "«{}.{own}» es {} y «{}.{other}» es {}: una clave foránea necesita \
                             tipos compatibles",
                            table.name.name,
                            a.column_type.native,
                            target.name.name,
                            b.column_type.native
                        ),
                    });
                }
            }
        }
    }
}

fn are_comparable(a: &Column, b: &Column) -> bool {
    use LogicalType::*;
    let family = |logical: &LogicalType| match logical {
        SmallInt | Integer | BigInt | Decimal { .. } | Real | Double => Some(0),
        Char(_) | Varchar(_) | Text => Some(1),
        Date | Timestamp | TimestampTz => Some(2),
        Boolean => Some(3),
        Uuid => Some(4),
        Binary => Some(5),
        // Nothing is known about the rest, so only the engine can tell.
        _ => None,
    };
    let (own, other) = (&a.column_type.logical, &b.column_type.logical);
    match (family(own), family(other)) {
        (Some(a), Some(b)) => a == b,
        _ => true,
    }
}

/// Views are kept as text, so the names in it are all there is to warn about.
fn lost_by_views(base: &SchemaModel, current: &SchemaModel, found: &mut Vec<Problem>) {
    let now: HashMap<&ObjectId, &Table> = current.tables.iter().map(|t| (&t.id, t)).collect();
    let mut lost: Vec<(&str, Option<&str>)> = Vec::new();
    for table in &base.tables {
        match now.get(&table.id) {
            None => lost.push((&table.name.name, None)),
            Some(new) if new.columns.len() < table.columns.len() || *new != table => {
                let kept: HashSet<&ObjectId> = new.columns.iter().map(|c| &c.id).collect();
                let gone = table.columns.iter().filter(|c| !kept.contains(&c.id));
                lost.extend(gone.map(|c| (new.name.name.as_str(), Some(c.name.as_str()))));
            }
            Some(_) => {}
        }
    }
    if lost.is_empty() {
        return;
    }
    let is_view =
        |kind: &OpaqueKind| matches!(kind, OpaqueKind::View | OpaqueKind::MaterializedView);
    for view in current.opaque.iter().filter(|o| is_view(&o.kind)) {
        let words = names_in(view.definition.as_deref().unwrap_or_default());
        let uses = |name: &str| words.contains(&name.to_ascii_lowercase());
        for (table, column) in &lost {
            if uses(table) && column.is_none_or(uses) {
                let what = column.map_or(format!("la tabla «{table}»"), |c| {
                    format!("la columna «{table}.{c}»")
                });
                found.push(Problem {
                    object: view.id.clone(),
                    severity: Severity::Warning,
                    message: format!(
                        "La vista «{}» parece usar {what}, que se elimina: puede impedir el cambio",
                        view.name
                    ),
                });
            }
        }
    }
}

pub(crate) fn names_in(sql: &str) -> HashSet<String> {
    let names = tokenize(sql).into_iter().filter_map(|token| {
        let text = token.text(sql);
        match token.kind {
            TokenKind::Word => Some(text.to_ascii_lowercase()),
            TokenKind::QuotedIdent => Some(
                text.trim_matches('"')
                    .replace("\"\"", "\"")
                    .to_ascii_lowercase(),
            ),
            _ => None,
        }
    });
    names.collect()
}

/// Whether a check mentions the column.
pub(crate) fn mentions(kind: &ConstraintKind, column: &str) -> bool {
    match kind {
        ConstraintKind::Check { expression } => {
            names_in(expression).contains(&column.to_ascii_lowercase())
        }
        _ => false,
    }
}
