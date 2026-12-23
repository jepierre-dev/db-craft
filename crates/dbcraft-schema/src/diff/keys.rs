use dbcraft_core::domain::schema::{Constraint, ConstraintKind, Index, IndexKey, Table};

use super::matching::match_objects;
use super::renames::Renames;
use super::{candidates, Action, Comparison, Risk};
use crate::sql_text::{normalized, quote_all};

impl Comparison {
    pub(super) fn constraints(&mut self, old: &Table, new: &Table) {
        let same = Renames::new("");
        let before = self.constraint_keys(old, &self.renames);
        let after = self.constraint_keys(new, &same);
        let matches = match_objects(
            &candidates(old.constraints.iter().map(|c| &c.id), before.clone()),
            &candidates(new.constraints.iter().map(|c| &c.id), after.clone()),
            self.ids,
        );
        let table = || new.name.clone();
        for pair in &matches.pairs {
            let (from, to) = (&old.constraints[pair.from], &new.constraints[pair.to]);
            self.link(&from.id, &to.id);
            if before[pair.from].1 != after[pair.to].1 {
                let action = Action::AlterConstraint {
                    table: table(),
                    constraint: label(to),
                };
                self.push(&to.id, action, Risk::Caution);
            } else if self.same_engine && from.name != to.name {
                let action = Action::RenameConstraint {
                    table: table(),
                    from: label(from),
                    to: label(to),
                };
                self.push(&to.id, action, Risk::Safe);
            }
        }
        for &i in &matches.added {
            let action = Action::AddConstraint {
                table: table(),
                constraint: label(&new.constraints[i]),
            };
            self.push(&new.constraints[i].id, action, Risk::Caution);
        }
        for &i in &matches.removed {
            let action = Action::DropConstraint {
                table: table(),
                constraint: label(&old.constraints[i]),
            };
            self.push(&old.constraints[i].id, action, Risk::Caution);
        }
    }

    pub(super) fn indexes(&mut self, old: &Table, new: &Table) {
        let same = Renames::new("");
        let before = self.index_keys(old, &self.renames);
        let after = self.index_keys(new, &same);
        let matches = match_objects(
            &candidates(old.indexes.iter().map(|i| &i.id), before.clone()),
            &candidates(new.indexes.iter().map(|i| &i.id), after.clone()),
            self.ids,
        );
        let table = || new.name.clone();
        // Existing duplicates make a unique index fail, and dropping it lets them in.
        let risk = |index: &Index| {
            if index.unique {
                Risk::Caution
            } else {
                Risk::Safe
            }
        };
        for pair in &matches.pairs {
            let (from, to) = (&old.indexes[pair.from], &new.indexes[pair.to]);
            self.link(&from.id, &to.id);
            if before[pair.from].1 != after[pair.to].1 {
                let action = Action::AlterIndex {
                    table: table(),
                    index: to.name.clone(),
                };
                self.push(&to.id, action, risk(from).max(risk(to)));
            }
            if from.name != to.name {
                let action = Action::RenameIndex {
                    table: table(),
                    from: from.name.clone(),
                    to: to.name.clone(),
                };
                self.push(&to.id, action, Risk::Safe);
            }
        }
        for &i in &matches.added {
            let index = &new.indexes[i];
            let action = Action::CreateIndex {
                table: table(),
                index: index.name.clone(),
            };
            self.push(&index.id, action, risk(index));
        }
        for &i in &matches.removed {
            let index = &old.indexes[i];
            let action = Action::DropIndex {
                table: table(),
                index: index.name.clone(),
            };
            self.push(&index.id, action, risk(index));
        }
    }

    fn constraint_keys(&self, table: &Table, renames: &Renames) -> Vec<(Option<String>, String)> {
        let constraints = table.constraints.iter();
        constraints
            .map(|c| {
                let name = c.name.as_ref().map(|name| self.key(name));
                (name, self.constraint_shape(c, table, renames))
            })
            .collect()
    }

    fn constraint_shape(&self, item: &Constraint, table: &Table, renames: &Renames) -> String {
        let columns = |names: &[String]| {
            let renamed = renames.columns(&table.name, names);
            self.key(&quote_all(&renamed))
        };
        let shape = match &item.kind {
            ConstraintKind::PrimaryKey { columns: key } => format!("primary {}", columns(key)),
            ConstraintKind::Unique { columns: key } => format!("unique {}", columns(key)),
            ConstraintKind::Check { expression } => {
                format!("check {}", renames.expression(expression, &table.name))
            }
            ConstraintKind::ForeignKey(fk) => {
                let target = renames.object(&fk.referenced_table);
                let referenced = renames.columns(&fk.referenced_table, &fk.referenced_columns);
                format!(
                    "foreign {} {} {} {:?} {:?}",
                    columns(&fk.columns),
                    self.key(&target.to_string()),
                    self.key(&quote_all(&referenced)),
                    fk.on_delete,
                    fk.on_update
                )
            }
        };
        match (&item.native, &item.kind) {
            (None, _) => shape,
            // Its columns belong to two tables and are already in `shape`.
            (Some(native), ConstraintKind::ForeignKey(_)) => {
                format!("{shape} {}", foreign_key_options(native))
            }
            (Some(native), _) => renames.expression(native, &table.name),
        }
    }

    fn index_keys(&self, table: &Table, renames: &Renames) -> Vec<(Option<String>, String)> {
        let text = |sql: &str| renames.expression(sql, &table.name);
        let indexes = table.indexes.iter();
        indexes
            .map(|index| {
                let parts = index.parts.iter().map(|part| {
                    let key = match &part.key {
                        IndexKey::Column(name) => {
                            let column = std::slice::from_ref(name);
                            self.key(&quote_all(&renames.columns(&table.name, column)))
                        }
                        IndexKey::Expression(sql) => text(sql),
                    };
                    format!("{key} {}", part.descending)
                });
                let shape = [
                    index.unique.to_string(),
                    index.method.clone().unwrap_or_default(),
                    parts.collect::<Vec<_>>().join(", "),
                    index.predicate.as_deref().map(text).unwrap_or_default(),
                    index
                        .native
                        .as_deref()
                        .map(|sql| text(index_body(sql)))
                        .unwrap_or_default(),
                ];
                (Some(self.key(&index.name)), shape.join("\0"))
            })
            .collect()
    }
}

/// What follows the referenced columns: `DEFERRABLE`, `NOT VALID`, `ON DELETE SET NULL (a)`...
fn foreign_key_options(native: &str) -> String {
    let text = normalized(native);
    let target = text.find(" references ").unwrap_or(0);
    let end = text[target..].find(')').map_or(target, |i| target + i + 1);
    text[end..].trim().to_string()
}

/// `CREATE INDEX name ON table (...)` without the name, which is compared on its own.
fn index_body(native: &str) -> &str {
    native.find('(').map_or(native, |start| &native[start..])
}

fn label(constraint: &Constraint) -> String {
    if let Some(name) = &constraint.name {
        return name.clone();
    }
    match &constraint.kind {
        ConstraintKind::PrimaryKey { columns } => format!("PRIMARY KEY ({})", columns.join(", ")),
        ConstraintKind::Unique { columns } => format!("UNIQUE ({})", columns.join(", ")),
        ConstraintKind::Check { expression } => format!("CHECK ({expression})"),
        ConstraintKind::ForeignKey(fk) => format!(
            "FOREIGN KEY ({}) → {}",
            fk.columns.join(", "),
            fk.referenced_table
        ),
    }
}
