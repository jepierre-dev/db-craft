use dbcraft_core::domain::schema::{
    Column, Constraint, ConstraintKind, DataCheck, Index, IndexKey, ObjectId, Table, TableOption,
};
use dbcraft_core::EngineKind;

use super::conversions::conversion_failure;
use super::lookup::Object;
use super::planner::Planner;
use super::postgres_enums::uses_enum;
use crate::diff::{Action, ColumnAspect};
use crate::sql_text::{identifiers, quote, quote_qualified, replace_names, string_literal};

/// Questions whose answer has to be zero, in the terms of the current schema. What they cannot
/// foresee, because it combines several changes, still fails when the plan runs and undoes it.
pub(crate) fn data_checks(planner: &Planner) -> Vec<DataCheck> {
    let mut checks = Checks {
        planner,
        found: Vec::new(),
    };
    for change in &planner.changes {
        checks.change(&change.object, &change.action);
    }
    for (object, name) in &planner.recreated {
        let name_text = string_literal(&quote_qualified(name), EngineKind::Postgres);
        let sql = format!(
            "SELECT count(*) FROM pg_catalog.pg_class WHERE oid = {name_text}::regclass \
             AND (relacl IS NOT NULL OR relowner <> current_user::regrole)"
        );
        let message = format!(
            "«{name}» tiene que volver a crearse y perdería sus permisos o su propietario: \
             elimínala antes por separado, y créala y dale sus permisos después"
        );
        checks.add(object, sql, message);
    }
    checks.found
}

struct Checks<'p, 'a> {
    planner: &'p Planner<'a>,
    found: Vec<DataCheck>,
}

impl<'a> Checks<'_, 'a> {
    fn add(&mut self, object: &ObjectId, sql: String, message: String) {
        // Two changes of a column may lead to the same question.
        if self.found.iter().any(|check| check.sql == sql) {
            return;
        }
        self.found.push(DataCheck {
            object: object.clone(),
            sql,
            message,
        });
    }

    fn change(&mut self, id: &ObjectId, action: &Action) {
        let Some(object) = self.planner.to.get(id) else {
            return;
        };
        if let (Action::DropEnumValue { value, .. }, Object::Enum(_)) = (action, object) {
            self.removed_enum_value(id, value);
            return;
        }
        // Whatever belongs to a new table starts out empty.
        let Some(new) = object.table() else { return };
        let Some(old) = self.planner.old_table(new) else {
            return;
        };
        let name = quote_qualified(&old.name);
        match (action, object) {
            (Action::AlterColumn { aspect, .. }, Object::Column(_, column)) => {
                self.column(id, (old, new), column, aspect);
            }
            (Action::AddColumn { .. }, Object::Column(_, column)) => {
                let is_required = !column.nullable && column.generated.is_none();
                if is_required && column.default.is_none() && column.identity.is_none() {
                    let message = format!(
                        "«{}» no puede quedar vacía y no tiene valor por defecto; filas que ya \
                         hay en «{}»: {{n}}",
                        column.name, old.name
                    );
                    self.add(id, format!("SELECT count(*) FROM {name}"), message);
                }
            }
            (Action::AlterTableOptions(_), _) => self.options(id, old, new),
            (
                Action::AddConstraint { .. } | Action::AlterConstraint { .. },
                Object::Constraint(_, item),
            ) => self.constraint(id, old, new, item),
            (Action::CreateIndex { .. } | Action::AlterIndex { .. }, Object::Index(_, index))
                if index.unique =>
            {
                self.unique_index(id, old, new, index);
            }
            _ => {}
        }
    }

    fn column(
        &mut self,
        id: &ObjectId,
        (old_table, new_table): (&Table, &Table),
        new: &Column,
        aspect: &ColumnAspect,
    ) {
        let Some(old) = self.planner.old_column(new) else {
            return;
        };
        if new.generated.is_some() {
            return;
        }
        let table = quote_qualified(&old_table.name);
        let target = format!("«{}.{}»", old_table.name, old.name);
        match aspect {
            ColumnAspect::Nullable(false) => {
                let sql = format!(
                    "SELECT count(*) FROM {table} WHERE {} IS NULL",
                    quote(&old.name)
                );
                self.add(id, sql, format!("filas con NULL en {target}: {{n}}"));
            }
            ColumnAspect::Type { .. } => self.conversion(id, old_table, new_table, new),
            _ => {}
        }
    }

    fn conversion(&mut self, id: &ObjectId, old_table: &Table, new_table: &Table, new: &Column) {
        let Some(old) = self.planner.old_column(new) else {
            return;
        };
        let engine = self.planner.to.model.engine;
        if let Some(failure) = conversion_failure((old_table, old), (new_table, new), engine) {
            let table = quote_qualified(&old_table.name);
            let message = format!(
                "filas con valores de «{}.{}» que no se pueden convertir a «{}»: {{n}}",
                old_table.name, old.name, new.column_type.native
            );
            let sql = format!("SELECT count(*) FROM {table} WHERE {failure}");
            self.add(id, sql, message);
        }
    }

    /// A table that becomes `STRICT` has to accept every value it already has.
    fn options(&mut self, id: &ObjectId, old: &Table, new: &Table) {
        let starts = |option| new.options.contains(&option) && !old.options.contains(&option);
        if starts(TableOption::Strict) {
            for column in new.columns.iter().filter(|c| c.generated.is_none()) {
                self.conversion(id, old, new, column);
            }
        }
        if starts(TableOption::WithoutRowid) {
            let key = new.primary_key().unwrap_or_default();
            if let Some(columns) = self.old_columns(old, new, key) {
                let any: Vec<_> = columns.iter().map(|c| format!("{c} IS NULL")).collect();
                let table = quote_qualified(&old.name);
                let sql = format!("SELECT count(*) FROM {table} WHERE {}", any.join(" OR "));
                let message = format!("filas con NULL en la clave de «{}»: {{n}}", old.name);
                self.add(id, sql, message);
            }
        }
    }

    fn constraint(&mut self, id: &ObjectId, old: &Table, new: &Table, item: &Constraint) {
        let native = item.native.as_deref().unwrap_or_default();
        // The rows it already has are accepted as they are.
        if native.ends_with("NOT VALID") {
            return;
        }
        let table = quote_qualified(&old.name);
        match &item.kind {
            ConstraintKind::PrimaryKey { columns } | ConstraintKind::Unique { columns } => {
                if let Some(keys) = self.old_columns(old, new, columns) {
                    let label = columns.join(", ");
                    let nulls_repeat = has_words(native, "nulls not distinct");
                    self.duplicates(id, old, &keys, &label, None, nulls_repeat);
                }
            }
            ConstraintKind::Check { expression } => {
                if let Some(condition) = self.old_expression(old, new, expression) {
                    let sql = format!("SELECT count(*) FROM {table} WHERE NOT ({condition})");
                    let message =
                        format!("filas de «{}» que no cumplen {expression}: {{n}}", old.name);
                    self.add(id, sql, message);
                }
            }
            ConstraintKind::ForeignKey(fk) => {
                let Some(columns) = self.old_columns(old, new, &fk.columns) else {
                    return;
                };
                let Some(parent) = self.planner.to.model.table(&fk.referenced_table) else {
                    return;
                };
                let present: Vec<String> = columns
                    .iter()
                    .map(|c| format!("child.{c} IS NOT NULL"))
                    .collect();
                let present = present.join(" AND ");
                let mut sql = format!("SELECT count(*) FROM {table} AS child WHERE {present}");
                // A new parent has no rows, so every reference is an orphan.
                if let Some(old_parent) = self.planner.old_table(parent) {
                    let keys = self.old_columns(old_parent, parent, &fk.referenced_columns);
                    let Some(keys) = keys.filter(|k| k.len() == columns.len()) else {
                        return;
                    };
                    let pairs = keys.iter().zip(&columns);
                    let same: Vec<_> = pairs
                        .map(|(key, column)| format!("parent.{key} = child.{column}"))
                        .collect();
                    sql.push_str(&format!(
                        " AND NOT EXISTS (SELECT 1 FROM {} AS parent WHERE {})",
                        quote_qualified(&old_parent.name),
                        same.join(" AND ")
                    ));
                }
                let message = format!(
                    "filas de «{}» cuyo {} no existe en «{}»: {{n}}",
                    old.name,
                    fk.columns.join(", "),
                    fk.referenced_table
                );
                self.add(id, sql, message);
            }
        }
    }

    fn unique_index(&mut self, id: &ObjectId, old: &Table, new: &Table, index: &Index) {
        let keys: Option<Vec<String>> = index
            .parts
            .iter()
            .map(|part| match &part.key {
                IndexKey::Column(name) => {
                    let found = self.old_columns(old, new, std::slice::from_ref(name))?;
                    found.into_iter().next()
                }
                IndexKey::Expression(sql) => {
                    let sql = self.old_expression(old, new, sql)?;
                    Some(format!("({sql})"))
                }
            })
            .collect();
        let predicate = match &index.predicate {
            Some(sql) => match self.old_expression(old, new, sql) {
                Some(sql) => Some(sql),
                None => return,
            },
            None => None,
        };
        if let Some(keys) = keys {
            let native = index.native.as_deref().unwrap_or_default();
            let nulls_repeat = has_words(native, "nulls not distinct");
            self.duplicates(id, old, &keys, &index.name, predicate, nulls_repeat);
        }
    }

    fn duplicates(
        &mut self,
        id: &ObjectId,
        table: &Table,
        keys: &[String],
        label: &str,
        predicate: Option<String>,
        nulls_repeat: bool,
    ) {
        let mut conditions: Vec<String> = Vec::new();
        conditions.extend(predicate.map(|sql| format!("({sql})")));
        if !nulls_repeat {
            conditions.extend(keys.iter().map(|key| format!("{key} IS NOT NULL")));
        }
        let filter = match conditions.is_empty() {
            true => String::new(),
            false => format!(" WHERE {}", conditions.join(" AND ")),
        };
        // The parentheses keep a constant expression from being taken for a column position.
        let sql = format!(
            "SELECT CAST(coalesce(sum(n), 0) AS bigint) FROM (SELECT count(*) AS n FROM {}{filter} \
             GROUP BY {} HAVING count(*) > 1) AS repeated",
            quote_qualified(&table.name),
            keys.join(", ")
        );
        let message = format!(
            "filas de «{}» con valores repetidos en «{label}»: {{n}}",
            table.name
        );
        self.add(id, sql, message);
    }

    fn removed_enum_value(&mut self, id: &ObjectId, value: &str) {
        let old = self.planner.old_id(id);
        let Some(Object::Enum(old)) = old.and_then(|id| self.planner.from.get(id)) else {
            return;
        };
        let literal = string_literal(value, EngineKind::Postgres);
        for (table, new_table) in self.planner.table_pairs() {
            for column in &table.columns {
                let Some(array) = uses_enum(column, old) else {
                    continue;
                };
                let mut kept = new_table.columns.iter();
                if !kept.any(|c| self.planner.old_id(&c.id) == Some(&column.id)) {
                    continue;
                }
                let name = quote(&column.name);
                let condition = match array {
                    "" => format!("{name}::text = {literal}"),
                    _ => format!("{literal} = ANY({name}::text[])"),
                };
                let table_name = quote_qualified(&table.name);
                let sql = format!("SELECT count(*) FROM {table_name} WHERE {condition}");
                let message = format!(
                    "filas de «{}.{}» que usan el valor «{value}»: {{n}}",
                    table.name, column.name
                );
                self.add(id, sql, message);
            }
        }
    }

    /// Current names of some columns, already quoted. `None` if any of them does not exist yet
    /// or will hold different values.
    fn old_columns(&self, old: &Table, new: &Table, names: &[String]) -> Option<Vec<String>> {
        let current = names.iter().map(|name| self.old_name(old, new, name));
        let current: Option<Vec<_>> = current.map(|c| Some(quote(&c?))).collect();
        current.filter(|names| !names.is_empty())
    }

    fn old_name(&self, old: &Table, new: &Table, name: &str) -> Option<String> {
        let same = |c: &&Column| c.name.eq_ignore_ascii_case(name);
        let exact = new.column(name);
        let column = exact.or_else(|| new.columns.iter().find(same))?;
        let previous = self.planner.old_column(column)?;
        let same_values = previous.column_type.native == column.column_type.native
            && previous.collation == column.collation
            && previous.generated.is_some() == column.generated.is_some();
        let is_there = old.columns.iter().any(|c| c.id == previous.id);
        (same_values && is_there).then(|| previous.name.clone())
    }

    fn old_expression(&self, old: &Table, new: &Table, sql: &str) -> Option<String> {
        let is_column = |name: &str| new.column(name).is_some();
        let mut names = identifiers(sql).filter(|name| is_column(name));
        if names.any(|name| self.old_name(old, new, &name).is_none()) {
            return None;
        }
        Some(replace_names(sql, |_, name| {
            let current = is_column(name).then(|| self.old_name(old, new, name))??;
            (current != name).then_some(current)
        }))
    }
}

fn has_words(sql: &str, words: &str) -> bool {
    crate::sql_text::normalized(sql).contains(words)
}
