use dbcraft_core::domain::schema::{Column, Table};

use super::matching::{match_objects, Matches};
use super::type_risk::type_change_risk;
use super::{candidates, Action, ColumnAspect, Comparison, Risk};
use crate::sql_text::normalized;

impl Comparison {
    pub(super) fn match_columns(&self, old: &Table, new: &Table) -> Matches {
        let side = |table: &Table| {
            let columns = table.columns.iter();
            columns
                .map(|c| (Some(self.key(&c.name)), column_shape(c)))
                .collect()
        };
        match_objects(
            &candidates(old.columns.iter().map(|c| &c.id), side(old)),
            &candidates(new.columns.iter().map(|c| &c.id), side(new)),
            self.ids,
        )
    }

    pub(super) fn columns(&mut self, old: &Table, new: &Table, matches: &Matches) {
        for pair in &matches.pairs {
            let (from, to) = (&old.columns[pair.from], &new.columns[pair.to]);
            self.link(&from.id, &to.id);
            if from.name != to.name {
                let action = Action::RenameColumn {
                    table: new.name.clone(),
                    from: from.name.clone(),
                    to: to.name.clone(),
                    inferred: pair.inferred,
                };
                self.push(&to.id, action, Risk::Caution);
            }
            for (aspect, risk) in self.column_changes(old, from, new, to) {
                let action = Action::AlterColumn {
                    table: new.name.clone(),
                    column: to.name.clone(),
                    aspect,
                };
                self.push(&to.id, action, risk);
            }
        }
        for &i in &matches.added {
            let column = &new.columns[i];
            let has_value = column.nullable
                || column.default.is_some()
                || column.identity.is_some()
                || column.generated.is_some();
            let action = Action::AddColumn {
                table: new.name.clone(),
                column: column.name.clone(),
            };
            // Existing rows would have nothing to put in a required column.
            let risk = if has_value { Risk::Safe } else { Risk::Caution };
            self.push(&column.id, action, risk);
        }
        for &i in &matches.removed {
            let column = &old.columns[i];
            let action = Action::DropColumn {
                table: new.name.clone(),
                column: column.name.clone(),
            };
            self.push(&column.id, action, Risk::Destructive);
        }
    }

    fn column_changes(
        &self,
        old: &Table,
        from: &Column,
        new: &Table,
        to: &Column,
    ) -> Vec<(ColumnAspect, Risk)> {
        let mut found = Vec::new();
        let text = |sql: &str| self.renames.expression(sql, &old.name);
        let (old_type, new_type) = (&from.column_type, &to.column_type);
        if self.renames.definition(&old_type.native, None) != normalized(&new_type.native) {
            let aspect = ColumnAspect::Type {
                from: old_type.native.clone(),
                to: new_type.native.clone(),
            };
            let risk = type_change_risk(&old_type.logical, &new_type.logical);
            found.push((aspect, risk));
        }
        let nullable = self.accepts_null(new, to);
        if self.accepts_null(old, from) != nullable {
            let risk = if nullable { Risk::Safe } else { Risk::Caution };
            found.push((ColumnAspect::Nullable(nullable), risk));
        }
        if from.default.as_deref().map(text) != to.default.as_deref().map(normalized) {
            let aspect = ColumnAspect::Default {
                from: from.default.clone(),
                to: to.default.clone(),
            };
            found.push((aspect, Risk::Safe));
        }
        if from.identity != to.identity {
            found.push((ColumnAspect::Identity, Risk::Caution));
        }
        let generated = |column: &Column, text: &dyn Fn(&str) -> String| {
            let generated = column.generated.as_ref();
            generated.map(|g| (text(&g.expression), g.stored))
        };
        let (before, after) = (generated(from, &text), generated(to, &normalized));
        if before != after {
            let risk = match (before, after) {
                (_, None) => Risk::Caution,
                // The stored values are replaced by the calculated ones.
                (None, Some(_)) => Risk::Destructive,
                (Some(_), Some(_)) => Risk::Caution,
            };
            found.push((ColumnAspect::Generated, risk));
        }
        if from.collation.as_deref().map(normalized) != to.collation.as_deref().map(normalized) {
            found.push((ColumnAspect::Collation, Risk::Caution));
        }
        if from.extra.as_deref().map(normalized) != to.extra.as_deref().map(normalized) {
            found.push((ColumnAspect::Extra, Risk::Caution));
        }
        if from.comment != to.comment {
            found.push((ColumnAspect::Comment, Risk::Safe));
        }
        found
    }

    /// A primary key implies `NOT NULL` everywhere except in SQLite, for historical reasons.
    fn accepts_null(&self, table: &Table, column: &Column) -> bool {
        let only_sqlite = self.same_engine && self.engine == dbcraft_core::EngineKind::Sqlite;
        let in_key = || {
            let key = table.primary_key().unwrap_or_default();
            key.contains(&column.name)
        };
        column.nullable && (only_sqlite || !in_key())
    }
}

/// Everything about a column except its name and comment.
fn column_shape(column: &Column) -> String {
    let generated = column.generated.as_ref();
    let parts = [
        Some(normalized(&column.column_type.native)),
        Some(column.nullable.to_string()),
        column.default.as_deref().map(normalized),
        generated.map(|g| normalized(&g.expression)),
        column.identity.as_ref().map(|i| format!("{:?}", i.kind)),
    ];
    let parts = parts.into_iter().map(Option::unwrap_or_default);
    parts.collect::<Vec<_>>().join("\0")
}
