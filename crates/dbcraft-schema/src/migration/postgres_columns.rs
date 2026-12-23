use dbcraft_core::domain::schema::{
    Column, ConstraintKind, IdentityKind, IndexKey, LogicalType, Risk, Table,
};
use dbcraft_core::EngineKind::Postgres;

use super::planner::Planner;
use super::postgres::{comment, place};
use crate::ddl::table::column as column_definition;
use crate::diff::{Action, Change, ColumnAspect};
use crate::sql_text::{identifiers, quote, quote_qualified, string_literal};

/// Tables whose views prevent the change. PostgreSQL does not alter a column a view uses.
pub(crate) fn tables_with_new_types<'a>(planner: &Planner<'a>) -> Vec<&'a Table> {
    let mut tables: Vec<&Table> = Vec::new();
    for change in &planner.changes {
        let is_retyped = matches!(
            &change.action,
            Action::AlterColumn {
                aspect: ColumnAspect::Type { .. }
                    | ColumnAspect::Collation
                    | ColumnAspect::Generated,
                ..
            }
        );
        if !is_retyped {
            continue;
        }
        let new = planner.to.table(&change.object);
        if let Some(old) = new.and_then(|t| planner.old_table(t)) {
            if !tables.iter().any(|t| t.id == old.id) {
                tables.push(old);
            }
        }
    }
    // Rebuilding an enum changes the type of every column that uses it.
    for old in super::postgres_enums::tables_with_rebuilt_enums(planner) {
        if !tables.iter().any(|t| t.id == old.id) {
            tables.push(old);
        }
    }
    tables
}

pub(crate) fn plan(planner: &mut Planner) {
    for change in planner.changes.clone() {
        let explanation = change.action.to_string();
        match &change.action {
            Action::AddColumn { table, .. } => {
                let Some((_, column)) = planner.to.column(&change.object) else {
                    continue;
                };
                let table_name = quote_qualified(table);
                let definition = column_definition(column, Postgres);
                let sql = format!("ALTER TABLE {table_name} ADD COLUMN {definition}");
                let place = match column.generated {
                    Some(_) => place::ADD_GENERATED,
                    None => place::ADD_COLUMNS,
                };
                planner.step(place, change.risk, explanation, sql);
                if let Some(text) = &column.comment {
                    let target = format!("{table_name}.{}", quote(&column.name));
                    let sql = comment("COLUMN", &target, Some(text));
                    let explanation = format!("Comentar «{table}.{}»", column.name);
                    planner.step(place::COMMENTS, Risk::Safe, explanation, sql);
                }
            }
            Action::DropColumn { .. } => {
                let Some((table, column)) = planner.from.column(&change.object) else {
                    continue;
                };
                let sql = format!(
                    "ALTER TABLE {} DROP COLUMN {}",
                    quote_qualified(&table.name),
                    quote(&column.name)
                );
                planner.step(place::DROP_COLUMNS, change.risk, explanation, sql);
            }
            Action::AlterColumn { aspect, .. } => alter(planner, &change, aspect),
            _ => {}
        }
    }
}

/// Aspects that depend on each other are handled together, at the first one that appears.
fn alter(planner: &mut Planner, change: &Change, aspect: &ColumnAspect) {
    let Some((table, new)) = planner.to.column(&change.object) else {
        return;
    };
    let Some(old) = planner.old_column(new) else {
        return;
    };
    let changes = planner.changes.clone();
    let aspects: Vec<&ColumnAspect> = changes
        .iter()
        .filter(|c| c.object == change.object)
        .filter_map(|c| match &c.action {
            Action::AlterColumn { aspect, .. } => Some(aspect),
            _ => None,
        })
        .collect();
    let has = |wanted: fn(&ColumnAspect) -> bool| aspects.iter().any(|a| wanted(a));
    let retyped = has(|a| matches!(a, ColumnAspect::Type { .. } | ColumnAspect::Collation));
    let is_first = aspects
        .iter()
        .find(|a| !matches!(a, ColumnAspect::Comment))
        .is_some_and(|first| *first == aspect);
    if !is_first {
        return;
    }
    let same_generated = old.generated.is_some() == new.generated.is_some();
    let same_storage =
        old.generated.as_ref().map(|g| g.stored) == new.generated.as_ref().map(|g| g.stored);
    if has(|a| matches!(a, ColumnAspect::Generated)) {
        let becomes_plain =
            old.generated.as_ref().is_some_and(|g| g.stored) && new.generated.is_none();
        if !becomes_plain && !(same_generated && same_storage && !retyped) {
            replace_column(planner, change, table, new);
            return;
        }
    }

    let risk = |planner: &Planner, wanted: fn(&ColumnAspect) -> bool| {
        let changes = planner.changes.iter().filter(|c| c.object == change.object);
        let risks = changes.filter_map(|c| match &c.action {
            Action::AlterColumn { aspect, .. } if wanted(aspect) => Some(c.risk),
            _ => None,
        });
        risks.max().unwrap_or(Risk::Safe)
    };
    let target = format!("«{}.{}»", table.name, new.name);
    let prefix = format!(
        "ALTER TABLE {} ALTER COLUMN {}",
        quote_qualified(&table.name),
        quote(&new.name)
    );
    let alter = |planner: &mut Planner, risk, what: String, sql: &str| {
        let sql = format!("{prefix} {sql}");
        planner.step(place::ALTER_COLUMNS, risk, what, sql);
    };

    if let (Some(_), None) = (&old.generated, &new.generated) {
        let what = format!("Dejar de calcular {target} y conservar sus valores");
        alter(planner, Risk::Caution, what, "DROP EXPRESSION");
    } else if let (true, Some(generated)) = (old.generated != new.generated, &new.generated) {
        let what = format!("Cambiar el cálculo de {target} y rehacer sus valores");
        let sql = format!("SET EXPRESSION AS ({})", generated.expression);
        alter(planner, Risk::Caution, what, &sql);
    }
    let identity_changes = has(|a| matches!(a, ColumnAspect::Identity));
    if identity_changes && old.identity.is_some() {
        let what = format!("Quitar la numeración automática de {target}");
        alter(planner, Risk::Caution, what, "DROP IDENTITY");
    }
    let default_changes = has(|a| matches!(a, ColumnAspect::Default { .. }));
    // The previous default may not be valid for the new type.
    let moves_default = retyped && old.default.is_some();
    if (default_changes || moves_default) && old.default.is_some() {
        let what = format!("Quitar el valor por defecto de {target}");
        alter(planner, Risk::Safe, what, "DROP DEFAULT");
    }
    if retyped {
        let native = &new.column_type.native;
        let mut sql = format!("TYPE {native}");
        if let Some(collation) = &new.collation {
            sql.push_str(&format!(" COLLATE {collation}"));
        }
        if new.generated.is_none() {
            // There is no direct conversion between two enums, nor from one to a number.
            let is_enum = old.column_type.logical == LogicalType::Enum;
            let text = if is_enum { "::text" } else { "" };
            sql.push_str(&format!(" USING {}{text}::{native}", quote(&new.name)));
        }
        let risk = risk(planner, |a| {
            matches!(a, ColumnAspect::Type { .. } | ColumnAspect::Collation)
        });
        let from = &old.column_type.native;
        let what = format!("Convertir {target} de «{from}» a «{native}»");
        alter(planner, risk, what, &sql);
    }
    if let (true, Some(default)) = (default_changes || moves_default, &new.default) {
        let what = format!("Fijar el valor por defecto de {target}");
        alter(planner, Risk::Safe, what, &format!("SET DEFAULT {default}"));
    }
    if has(|a| matches!(a, ColumnAspect::Nullable(_))) {
        let (what, sql, risk) = if new.nullable {
            ("Permitir NULL en", "DROP NOT NULL", Risk::Safe)
        } else {
            ("Exigir un valor en", "SET NOT NULL", Risk::Caution)
        };
        alter(planner, risk, format!("{what} {target}"), sql);
    }
    if let (true, Some(identity)) = (identity_changes, &new.identity) {
        let mode = match identity.kind {
            IdentityKind::Always => "ALWAYS",
            _ => "BY DEFAULT",
        };
        let options = identity.options.as_ref();
        let options = options.map(|o| format!(" ({o})")).unwrap_or_default();
        let sql = format!("ADD GENERATED {mode} AS IDENTITY{options}");
        let what = format!("Numerar {target} automáticamente");
        alter(planner, Risk::Caution, what, &sql);
        continue_numbering(planner, table, new);
    }
}

/// Without this, the new sequence would hand out numbers that are already taken.
fn continue_numbering(planner: &mut Planner, table: &Table, column: &Column) {
    let name = quote_qualified(&table.name);
    let id = quote(&column.name);
    let sql = format!(
        "SELECT setval(pg_get_serial_sequence({}, {}), max({id})) FROM {name} \
         HAVING max({id}) IS NOT NULL",
        string_literal(&name, Postgres),
        string_literal(&column.name, Postgres),
    );
    let explanation = format!("Seguir numerando «{}» después del último valor", table.name);
    planner.step(place::ALTER_COLUMNS, Risk::Safe, explanation, sql);
}

/// PostgreSQL cannot turn an existing column into a calculated one.
fn replace_column(planner: &mut Planner, change: &Change, table: &Table, new: &Column) {
    let uses = |sql: &str| identifiers(sql).any(|name| name == new.name);
    let in_constraint = table.constraints.iter().any(|c| match &c.kind {
        ConstraintKind::PrimaryKey { columns } | ConstraintKind::Unique { columns } => {
            columns.contains(&new.name)
        }
        ConstraintKind::ForeignKey(fk) => fk.columns.contains(&new.name),
        ConstraintKind::Check { expression } => uses(expression),
    });
    let in_index = table.indexes.iter().any(|index| {
        index.parts.iter().any(|part| match &part.key {
            IndexKey::Column(name) => *name == new.name,
            IndexKey::Expression(sql) => uses(sql),
        }) || index.predicate.as_deref().is_some_and(uses)
    });
    if in_constraint || in_index {
        let reason = "hay que volver a crear la columna, y la usan índices o restricciones: \
                      quítalos en un cambio anterior";
        planner.refuse(&change.action, reason);
        return;
    }
    let name = quote_qualified(&table.name);
    let target = format!("«{}.{}»", table.name, new.name);
    let sql = format!("ALTER TABLE {name} DROP COLUMN {}", quote(&new.name));
    let explanation = format!("Quitar {target} para crearla de nuevo");
    planner.step(place::ALTER_COLUMNS, change.risk, explanation, sql);
    let definition = column_definition(new, Postgres);
    let sql = format!("ALTER TABLE {name} ADD COLUMN {definition}");
    let explanation = format!("Crear {target} con su nuevo cálculo");
    planner.step(place::ALTER_COLUMNS, Risk::Caution, explanation, sql);
}
