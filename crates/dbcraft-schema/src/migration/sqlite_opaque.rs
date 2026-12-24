use dbcraft_core::domain::schema::{OpaqueKind, OpaqueObject, QualifiedName, Risk, Table};
use dbcraft_core::services::sql_lexer::{tokenize_for, TokenKind};
use dbcraft_core::EngineKind;

use super::planner::Planner;
use super::sqlite::place;
use crate::diff::{opaque_label, Action};
use crate::sql_text::{quote, quote_qualified};

/// Views, triggers and whatever else is kept as text, including those that depend on `seeds`.
pub(crate) fn plan(planner: &mut Planner, seeds: &[&QualifiedName]) {
    let work = planner.opaque_work(seeds);
    for object in &work.drop {
        let kind = &object.kind;
        let returns = work
            .create
            .iter()
            .any(|o| o.kind == *kind && o.name == object.name);
        // Refused already: it holds rows.
        if kind.holds_data() && returns {
            continue;
        }
        let (word, place, risk) = match kind {
            OpaqueKind::Trigger => ("TRIGGER", place::DROP_DEPENDENTS, Risk::Safe),
            OpaqueKind::View => ("VIEW", place::DROP_DEPENDENTS, Risk::Safe),
            OpaqueKind::Index => ("INDEX", place::DROP_DEPENDENTS, Risk::Safe),
            kind if kind.holds_data() => ("TABLE", place::DROP_TABLES, Risk::Destructive),
            _ => {
                let what = work.explain_drop(object);
                planner.unsupported.push(format!("{what}: no se sabe cómo"));
                continue;
            }
        };
        let risk = if returns {
            Risk::Safe
        } else {
            risk.max(Risk::Caution)
        };
        let sql = format!("DROP {word} {}", quote_qualified(&object.name));
        planner.step(place, risk, work.explain_drop(object), sql);
    }
    for object in &work.create {
        let Some(sql) = object.definition.clone() else {
            continue;
        };
        let place = match object.kind {
            OpaqueKind::View => place::VIEWS,
            OpaqueKind::Trigger => place::TRIGGERS,
            OpaqueKind::Index => place::INDEXES,
            // Virtual tables have their place among the others.
            _ => continue,
        };
        planner.step(place, Risk::Safe, work.explain_create(object), sql);
        verify(planner, object);
    }
    for change in planner.changes.clone() {
        if let Action::RenameOpaque { kind, from, to } = &change.action {
            if kind.holds_data() {
                let sql = format!(
                    "ALTER TABLE {} RENAME TO {}",
                    quote_qualified(from),
                    quote(&to.name)
                );
                let explanation = change.action.to_string();
                planner.step(place::RENAME_TABLES, change.risk, explanation, sql);
            }
        }
    }
}

/// SQLite accepts views and triggers over things that do not exist and only complains when they
/// are used, so that is what has to be tried.
fn verify(planner: &mut Planner, object: &OpaqueObject) {
    let label = opaque_label(&object.kind);
    let explanation = format!("Comprobar que {label} «{}» funciona", object.name);
    let sql = if object.kind == OpaqueKind::View {
        let name = quote_qualified(&object.name);
        Some(format!("SELECT 1 FROM {name} LIMIT 0"))
    } else {
        let mut tables = planner.to.model.tables.iter();
        let parent = object.parent.as_ref();
        let table = parent.and_then(|parent| {
            tables.find(|t| {
                t.name.schema == parent.schema && t.name.name.eq_ignore_ascii_case(&parent.name)
            })
        });
        table.and_then(|table| trigger_test(object, table))
    };
    if let Some(sql) = sql {
        planner.step(place::VERIFY, Risk::Safe, explanation, sql);
    }
}

/// `EXPLAIN` compiles the statement together with its triggers, and changes nothing.
fn trigger_test(trigger: &OpaqueObject, table: &Table) -> Option<String> {
    if trigger.kind != OpaqueKind::Trigger {
        return None;
    }
    let sql = trigger.definition.as_deref()?;
    let tokens = tokenize_for(sql, EngineKind::Sqlite);
    let words = tokens
        .iter()
        .take_while(|t| !t.is_word(sql, "ON"))
        .filter(|t| t.kind == TokenKind::Word)
        .map(|t| t.text(sql).to_ascii_uppercase());
    let event = words
        .filter(|w| ["INSERT", "UPDATE", "DELETE"].contains(&w.as_str()))
        .last()?;
    let name = quote_qualified(&table.name);
    Some(match event.as_str() {
        "INSERT" => format!("EXPLAIN INSERT INTO {name} DEFAULT VALUES"),
        "DELETE" => format!("EXPLAIN DELETE FROM {name}"),
        _ => {
            let columns = table.columns.iter().filter(|c| c.generated.is_none());
            let columns = columns.map(|c| format!("{0} = {0}", quote(&c.name)));
            let columns: Vec<_> = columns.collect();
            format!("EXPLAIN UPDATE {name} SET {}", columns.join(", "))
        }
    })
}
