use dbcraft_core::domain::schema::{OpaqueKind, QualifiedName, Risk};

use super::planner::Planner;
use super::postgres::place;
use super::postgres_statements::{drop_statement, rename_statement};
use crate::diff::Action;

/// Objects kept as text, together with the views that depend on `seeds`.
pub(crate) fn plan(planner: &mut Planner, seeds: &[&QualifiedName]) {
    let work = planner.opaque_work(seeds);
    let is_dropped = |name: &QualifiedName| {
        let mut dropped = work.drop.iter();
        dropped.any(|o| o.kind.is_table_like() && &o.name == name)
            && !work.create.iter().any(|o| &o.name == name)
    };
    for object in &work.drop {
        // It goes away together with its table.
        if object.parent.as_ref().is_some_and(is_dropped) {
            continue;
        }
        let kind = &object.kind;
        let place = match kind {
            // Without them, the objects they describe can be dropped or replaced.
            OpaqueKind::Setting | OpaqueKind::Comment => place::DROP_DEPENDENTS,
            OpaqueKind::ForeignKey => place::DROP_FOREIGN_KEYS,
            kind if kind.is_table_like() => place::DROP_TABLES,
            kind if *kind < OpaqueKind::Table => place::DROP_UNUSED,
            _ => place::DROP_DEPENDENTS,
        };
        let risk = if kind.holds_data() {
            Risk::Destructive
        } else {
            Risk::Caution
        };
        let returns = work
            .create
            .iter()
            .any(|o| o.kind == *kind && o.name == object.name);
        if kind.is_table_like() && returns {
            planner.unsupported.push(format!(
                "«{}» se guarda como texto y no se puede cambiar sin perder sus filas",
                object.name
            ));
            continue;
        }
        // Recreating what is stored as a comment or a setting replaces the previous value.
        if matches!(kind, OpaqueKind::Setting | OpaqueKind::Comment) && returns {
            continue;
        }
        match drop_statement(object) {
            Some(sql) => planner.step(place, risk, work.explain_drop(object), sql),
            None => planner.unsupported.push(format!(
                "{}: no se sabe cómo deshacerlo",
                work.explain_drop(object)
            )),
        }
    }
    for object in &work.create {
        let Some(sql) = &object.definition else {
            continue;
        };
        let place = match &object.kind {
            // Those have their place among the tables that use them.
            kind if *kind < OpaqueKind::View => continue,
            OpaqueKind::View | OpaqueKind::MaterializedView => place::VIEWS,
            OpaqueKind::Constraint | OpaqueKind::PartitionAttachment | OpaqueKind::Index => {
                place::KEYS
            }
            OpaqueKind::Comment => place::COMMENTS,
            _ => place::REST,
        };
        let replaced = work
            .drop
            .iter()
            .find(|old| place == place::VIEWS && (old.id == object.id || old.name == object.name));
        if let Some(old) = replaced {
            planner
                .recreated
                .push((object.id.clone(), old.name.clone()));
        }
        let explanation = work.explain_create(object);
        planner.step(place, Risk::Safe, explanation, sql.clone());
    }
    for change in planner.changes.clone() {
        if let Action::RenameOpaque { kind, from, to } = &change.action {
            // It has already been created with its new name.
            if work.create.iter().any(|o| o.id == change.object) {
                continue;
            }
            match rename_statement(kind, from, to) {
                Some(sql) => {
                    planner.step(place::RENAME, change.risk, change.action.to_string(), sql)
                }
                None => planner.refuse(&change.action, "no se puede cambiar de nombre"),
            }
        }
    }
}
