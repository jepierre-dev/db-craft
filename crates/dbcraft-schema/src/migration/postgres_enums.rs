use std::collections::BTreeSet;

use dbcraft_core::domain::schema::{Column, EnumType, ObjectId, Risk, StepPhase, Table};
use dbcraft_core::EngineKind::Postgres;

use super::lookup::Object;
use super::planner::Planner;
use super::postgres::{comment, place};
use crate::ddl::create_enum;
use crate::diff::Action;
use crate::sql_text::{normalized, quote, quote_qualified, string_literal};

pub(crate) fn plan(planner: &mut Planner) {
    let rebuilt = rebuilt_enums(planner);
    for (old, new) in &rebuilt {
        rebuild(planner, old, new);
    }
    for change in planner.changes.clone() {
        let explanation = change.action.to_string();
        let Some(Object::Enum(new)) = planner.to.get(&change.object) else {
            if let Action::DropEnum(name) = &change.action {
                let sql = format!("DROP TYPE {}", quote_qualified(name));
                planner.step(place::DROP_UNUSED, change.risk, explanation, sql);
            }
            continue;
        };
        match &change.action {
            Action::CommentEnum(name) => {
                let sql = comment("TYPE", &quote_qualified(name), new.comment.as_ref());
                planner.step(place::COMMENTS, change.risk, explanation, sql);
            }
            Action::CreateEnum(name) if new.comment.is_some() => {
                let sql = comment("TYPE", &quote_qualified(name), new.comment.as_ref());
                let explanation = format!("Comentar «{name}»");
                planner.step(place::COMMENTS, Risk::Safe, explanation, sql);
            }
            Action::AddEnumValue { value, .. } if !rebuilt.iter().any(|(_, e)| e.id == new.id) => {
                add_value(planner, new, value, explanation);
            }
            _ => {}
        }
    }
}

fn add_value(planner: &mut Planner, new: &EnumType, value: &str, explanation: String) {
    let Some(Object::Enum(old)) = planner.old_id(&new.id).and_then(|id| planner.from.get(id))
    else {
        return;
    };
    let literal = string_literal(value, Postgres);
    let position = new.values.iter().position(|v| v == value).unwrap_or(0);
    // Values are added from first to last, so the previous one always exists by now.
    let place_in_list = match position.checked_sub(1).map(|i| &new.values[i]) {
        Some(previous) => format!(" AFTER {}", string_literal(previous, Postgres)),
        None => {
            let first = old.values.first();
            let first = first.map(|v| format!(" BEFORE {}", string_literal(v, Postgres)));
            first.unwrap_or_default()
        }
    };
    let sql = format!(
        "ALTER TYPE {} ADD VALUE {literal}{place_in_list}",
        quote_qualified(&old.name)
    );
    // PostgreSQL does not let a transaction use a value it has just added.
    let is_used = planner.sql_so_far().any(|step| step.contains(&literal));
    let (phase, explanation) = if is_used {
        let explanation = format!(
            "{explanation}. Va antes de la transacción porque otros pasos lo usan: si algo falla \
             después, el valor queda añadido, sin efecto en los datos"
        );
        (StepPhase::BeforeTransaction, explanation)
    } else {
        (StepPhase::Transaction, explanation)
    };
    planner.step_in(phase, place::ENUM_VALUES, Risk::Safe, explanation, sql);
}

/// Enums that lose or reorder values, which PostgreSQL only allows by creating another type.
fn rebuilt_enums<'a>(planner: &Planner<'a>) -> Vec<(&'a EnumType, &'a EnumType)> {
    let ids: BTreeSet<&ObjectId> = planner
        .changes
        .iter()
        .filter(|c| {
            matches!(
                c.action,
                Action::DropEnumValue { .. } | Action::ReorderEnum(_)
            )
        })
        .map(|c| &c.object)
        .collect();
    let pair = |id: &ObjectId| {
        let old = planner.from.get(planner.old_id(id)?)?;
        match (old, planner.to.get(id)?) {
            (Object::Enum(old), Object::Enum(new)) => Some((old, new)),
            _ => None,
        }
    };
    ids.into_iter().filter_map(pair).collect()
}

/// Whether the column holds values of the enum, one by one or in an array.
pub(crate) fn uses_enum(column: &Column, enum_type: &EnumType) -> Option<&'static str> {
    let native = normalized(&column.column_type.native);
    let name = normalized(&quote_qualified(&enum_type.name));
    match native.strip_prefix(&name)?.trim() {
        "" => Some(""),
        "[ ]" => Some("[]"),
        _ => None,
    }
}

pub(crate) fn tables_with_rebuilt_enums<'a>(planner: &Planner<'a>) -> Vec<&'a Table> {
    let enums = rebuilt_enums(planner);
    let uses_any = |table: &&Table| {
        let mut columns = table.columns.iter();
        columns.any(|c| enums.iter().any(|(old, _)| uses_enum(c, old).is_some()))
    };
    planner.from.model.tables.iter().filter(uses_any).collect()
}

fn rebuild(planner: &mut Planner, old: &EnumType, new: &EnumType) {
    let name = quote_qualified(&new.name);
    let temporary = format!("dbcraft_old_{}", new.name.name);
    let step = |planner: &mut Planner, risk, explanation: String, sql: String| {
        planner.step(place::REBUILD_ENUMS, risk, explanation, sql);
    };
    let sql = format!("ALTER TYPE {name} RENAME TO {}", quote(&temporary));
    let explanation = format!("Apartar el tipo «{}» actual", new.name);
    step(planner, Risk::Safe, explanation, sql);
    let explanation = format!("Crear «{}» con los valores nuevos", new.name);
    step(planner, Risk::Safe, explanation, create_enum(new));

    for (old_table, new_table) in planner.table_pairs() {
        for old_column in &old_table.columns {
            let Some(array) = uses_enum(old_column, old) else {
                continue;
            };
            // A dropped column is already gone.
            let mut columns = new_table.columns.iter();
            let is_same = |c: &&Column| planner.old_id(&c.id) == Some(&old_column.id);
            let Some(column) = columns.find(is_same) else {
                continue;
            };
            let target = format!("«{}.{}»", new_table.name, column.name);
            let prefix = format!(
                "ALTER TABLE {} ALTER COLUMN {}",
                quote_qualified(&new_table.name),
                quote(&column.name)
            );
            let default = &old_column.default;
            if default.is_some() {
                let explanation = format!("Quitar el valor por defecto de {target}");
                let sql = format!("{prefix} DROP DEFAULT");
                step(planner, Risk::Safe, explanation, sql);
            }
            let sql = format!(
                "{prefix} TYPE {name}{array} USING {}::text{array}::{name}{array}",
                quote(&column.name)
            );
            let explanation = format!("Pasar {target} al tipo nuevo");
            step(planner, Risk::Caution, explanation, sql);
            if let Some(default) = default {
                let explanation = format!("Restaurar el valor por defecto de {target}");
                // Same value, now of the new type, whose name is the one it already had.
                let new_default = column.default.as_ref().unwrap_or(default);
                let sql = format!("{prefix} SET DEFAULT {new_default}");
                step(planner, Risk::Safe, explanation, sql);
            }
        }
    }
    let schema = quote(&new.name.schema);
    let sql = format!("DROP TYPE {schema}.{}", quote(&temporary));
    let explanation = format!("Eliminar la versión anterior de «{}»", new.name);
    step(planner, Risk::Safe, explanation, sql);
    if new.comment.is_some() {
        let sql = comment("TYPE", &name, new.comment.as_ref());
        let explanation = format!("Comentar «{}»", new.name);
        planner.step(place::COMMENTS, Risk::Safe, explanation, sql);
    }
}
