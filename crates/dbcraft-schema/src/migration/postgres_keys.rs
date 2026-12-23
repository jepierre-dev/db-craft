use dbcraft_core::domain::schema::{ConstraintKind, ObjectId, QualifiedName, StepPhase};
use dbcraft_core::EngineKind::Postgres;

use super::lookup::Object;
use super::planner::Planner;
use super::postgres::place;
use crate::ddl::table::{add_constraint, create_index};
use crate::diff::{Action, Change};
use crate::sql_text::{quote, quote_qualified};

pub(crate) fn drop_constraint(table: &QualifiedName, name: &str) -> String {
    let table = quote_qualified(table);
    format!("ALTER TABLE {table} DROP CONSTRAINT {}", quote(name))
}

/// Constraints and indexes. A change is a drop followed by a creation.
pub(crate) fn plan(planner: &mut Planner, change: &Change) {
    let explanation = change.action.to_string();
    let old = planner.old_id(&change.object).unwrap_or(&change.object);
    let (old, new) = (planner.from.get(old), planner.to.get(&change.object));
    let is_drop = matches!(
        change.action,
        Action::DropConstraint { .. }
            | Action::AlterConstraint { .. }
            | Action::DropIndex { .. }
            | Action::AlterIndex { .. }
    );
    let is_creation = matches!(
        change.action,
        Action::AddConstraint { .. }
            | Action::AlterConstraint { .. }
            | Action::CreateIndex { .. }
            | Action::AlterIndex { .. }
    );
    match old {
        Some(Object::Constraint(table, item)) if is_drop => {
            let place = match item.kind {
                ConstraintKind::ForeignKey(_) => place::DROP_FOREIGN_KEYS,
                _ => place::DROP_KEYS,
            };
            let sql = drop_constraint(&table.name, item.name.as_deref().unwrap_or_default());
            planner.step(place, change.risk, explanation.clone(), sql);
        }
        Some(Object::Index(table, index)) if is_drop => {
            let name = QualifiedName::new(table.name.schema.clone(), index.name.clone());
            let sql = format!("DROP INDEX {}", quote_qualified(&name));
            planner.step(place::DROP_KEYS, change.risk, explanation.clone(), sql);
        }
        _ => {}
    }
    match new {
        Some(Object::Constraint(table, item)) if is_creation => {
            let place = match item.kind {
                ConstraintKind::ForeignKey(_) => place::FOREIGN_KEYS,
                ConstraintKind::Check { .. } => place::CHECKS,
                _ => place::KEYS,
            };
            let sql = add_constraint(table, item);
            planner.step(place, change.risk, explanation, sql);
        }
        Some(Object::Index(table, index)) if is_creation => {
            let sql = create_index(table, index, Postgres);
            // A foreign key of this same plan may need a unique index.
            if planner.options.concurrent_indexes && !index.unique {
                let explanation = format!(
                    "{explanation} sin bloquear las escrituras. Va después de la transacción: \
                     si falla, lo demás ya está aplicado y queda un índice inválido que hay que \
                     eliminar"
                );
                let sql = sql.replacen("INDEX ", "INDEX CONCURRENTLY ", 1);
                let phase = StepPhase::AfterTransaction;
                planner.step_in(phase, place::KEYS, change.risk, explanation, sql);
            } else {
                planner.step(place::KEYS, change.risk, explanation, sql);
            }
        }
        _ => {}
    }
    let sql = match &change.action {
        Action::RenameConstraint { table, from, to } => format!(
            "ALTER TABLE {} RENAME CONSTRAINT {} TO {}",
            quote_qualified(table),
            quote(from),
            quote(to)
        ),
        // A changed index has already been created with its new name.
        Action::RenameIndex { table, from, to } if !is_recreated(planner, &change.object) => {
            let name = QualifiedName::new(table.schema.clone(), from.clone());
            let name = quote_qualified(&name);
            format!("ALTER INDEX {name} RENAME TO {}", quote(to))
        }
        _ => return,
    };
    let explanation = change.action.to_string();
    planner.step(place::RENAME, change.risk, explanation, sql);
}

fn is_recreated(planner: &Planner, index: &ObjectId) -> bool {
    let mut changes = planner.changes.iter();
    changes.any(|c| &c.object == index && matches!(c.action, Action::AlterIndex { .. }))
}
