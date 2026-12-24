mod change;
mod columns;
mod keys;
mod matching;
mod objects;
mod renames;
mod type_risk;

use std::collections::HashMap;

use dbcraft_core::domain::schema::{ObjectId, QualifiedName, SchemaModel, Table};
use dbcraft_core::EngineKind;

use crate::convert::convert;
use crate::sql_text::{default_schema, normalized};
pub(crate) use change::opaque_label;
pub use change::{Action, Change, ColumnAspect};
pub use dbcraft_core::domain::schema::Risk;
pub(crate) use matching::Ids;
use matching::{match_tables, Candidate, Match};
use renames::Renames;
pub(crate) use type_risk::type_change_risk;

/// Steps from one schema to another. The order of the columns is not compared, since no engine
/// can change it in an existing table.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SchemaDiff {
    pub changes: Vec<Change>,
    /// What could not be compared, in Spanish and ready to be shown.
    pub warnings: Vec<String>,
}

impl SchemaDiff {
    pub fn is_empty(&self) -> bool {
        self.changes.is_empty()
    }

    /// The worst risk among all the changes.
    pub fn risk(&self) -> Risk {
        let risks = self.changes.iter().map(|c| c.risk);
        risks.max().unwrap_or(Risk::Safe)
    }
}

/// What has to change in `from` to make it like `to`. If their engines differ, `from` is
/// converted first.
pub fn diff(from: &SchemaModel, to: &SchemaModel) -> SchemaDiff {
    compare(from, to, Ids::MayRepeat).0
}

/// Original object of each one that is in both models, by its id in the target model.
pub(crate) type Links = HashMap<ObjectId, ObjectId>;

pub(crate) fn compare(from: &SchemaModel, to: &SchemaModel, ids: Ids) -> (SchemaDiff, Links) {
    let conversion = convert(from, to.engine);
    let mut comparison = Comparison {
        engine: to.engine,
        same_engine: from.engine == to.engine,
        renames: Renames::new(default_schema(to.engine)),
        links: Links::new(),
        ids,
        diff: SchemaDiff {
            changes: Vec::new(),
            warnings: conversion.warnings,
        },
    };
    comparison.run(&conversion.model, to);
    (comparison.diff, comparison.links)
}

struct Comparison {
    engine: EngineKind,
    same_engine: bool,
    renames: Renames,
    links: Links,
    ids: Ids,
    diff: SchemaDiff,
}

impl Comparison {
    fn push(&mut self, object: &ObjectId, action: Action, risk: Risk) {
        self.diff.changes.push(Change {
            object: object.clone(),
            action,
            risk,
        });
    }

    fn link(&mut self, from: &ObjectId, to: &ObjectId) {
        self.links.insert(to.clone(), from.clone());
    }

    fn key(&self, name: &str) -> String {
        match self.engine {
            EngineKind::Sqlite => name.to_ascii_lowercase(),
            EngineKind::Postgres => name.to_string(),
        }
    }

    fn object_key(&self, name: &QualifiedName) -> Option<String> {
        // Separated by a character that no engine accepts in a name.
        let (schema, name) = (self.key(&name.schema), self.key(&name.name));
        Some(format!("{schema}\0{name}"))
    }

    fn run(&mut self, from: &SchemaModel, to: &SchemaModel) {
        self.enums(&from.enums, &to.enums);

        let tables = {
            let side = |model: &SchemaModel| -> Vec<(Option<String>, String)> {
                let all = model.tables.iter();
                all.map(|t| (self.object_key(&t.name), self.table_shape(t)))
                    .collect()
            };
            let (from_keys, to_keys) = (side(from), side(to));
            match_tables(
                &candidates(from.tables.iter().map(|t| &t.id), from_keys),
                &candidates(to.tables.iter().map(|t| &t.id), to_keys),
                self.ids,
            )
        };
        // Every rename has to be known before comparing anything that may mention it.
        let mut columns = Vec::new();
        for pair in &tables.pairs {
            let (old, new) = (&from.tables[pair.from], &to.tables[pair.to]);
            self.link(&old.id, &new.id);
            self.renames.add_object(&old.name, &new.name);
            let matches = self.match_columns(old, new);
            for Match { from, to, .. } in &matches.pairs {
                let (from, to) = (&old.columns[*from].name, &new.columns[*to].name);
                self.renames.add_column(&old.name, from, to);
            }
            columns.push(matches);
        }

        for &i in &tables.added {
            let table = &to.tables[i];
            let action = Action::CreateTable(table.name.clone());
            self.push(&table.id, action, Risk::Safe);
        }
        for (pair, columns) in tables.pairs.iter().zip(&columns) {
            let (old, new) = (&from.tables[pair.from], &to.tables[pair.to]);
            self.table(old, new, pair.inferred);
            self.columns(old, new, columns);
            self.constraints(old, new);
            self.indexes(old, new);
        }
        let mut dropped = Vec::new();
        for &i in &tables.removed {
            let table = &from.tables[i];
            dropped.push(&table.name);
            let action = Action::DropTable(table.name.clone());
            self.push(&table.id, action, Risk::Destructive);
        }
        self.opaque(&from.opaque, &to.opaque, &dropped);
    }

    fn table(&mut self, old: &Table, new: &Table, inferred: bool) {
        if old.name != new.name {
            let action = Action::RenameTable {
                from: old.name.clone(),
                to: new.name.clone(),
                inferred,
            };
            self.push(&new.id, action, Risk::Caution);
        }
        if self.same_engine && old.options != new.options {
            let action = Action::AlterTableOptions(new.name.clone());
            self.push(&new.id, action, Risk::Caution);
        }
        if old.comment != new.comment {
            let action = Action::CommentTable(new.name.clone());
            self.push(&new.id, action, Risk::Safe);
        }
    }

    fn table_shape(&self, table: &Table) -> String {
        let columns = table.columns.iter();
        let shape: Vec<String> = columns
            .map(|c| {
                format!(
                    "{} {}",
                    self.key(&c.name),
                    normalized(&c.column_type.native)
                )
            })
            .collect();
        shape.join("\0")
    }
}

fn candidates<'a>(
    ids: impl Iterator<Item = &'a ObjectId>,
    keys: Vec<(Option<String>, String)>,
) -> Vec<Candidate<'a>> {
    let all = ids.zip(keys);
    all.map(|(id, (name, shape))| Candidate { id, name, shape })
        .collect()
}
