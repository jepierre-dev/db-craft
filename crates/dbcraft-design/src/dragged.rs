use std::collections::{HashMap, HashSet};

use dbcraft_core::domain::schema::{ConstraintKind, ObjectId, OpaqueKind, SchemaModel, Table};

use crate::edits::{constraint_uses, describe, describe_lost_key, index_uses};

/// See `Design::dragged`.
pub fn dragged(base: &SchemaModel, current: &SchemaModel) -> Vec<String> {
    let gone = Gone::new(base, current);
    let mut found = Vec::new();
    for old in &base.tables {
        let own = &old.name.name;
        let Some(new) = gone.now.get(&old.id) else {
            continue;
        };
        let kept: HashSet<&ObjectId> = new.constraints.iter().map(|c| &c.id).collect();
        let columns = gone.columns_of(old);
        for lost in old.constraints.iter().filter(|c| !kept.contains(&c.id)) {
            match &lost.kind {
                ConstraintKind::ForeignKey(key)
                    if gone.lacks(&key.referenced_table, &key.referenced_columns) =>
                {
                    found.push(describe_lost_key(own, lost, key));
                }
                _ if columns.iter().any(|c| constraint_uses(lost, c)) => {
                    found.push(format!("«{own}» pierde {}", describe(lost)));
                }
                _ => {}
            }
        }
        let kept: HashSet<&ObjectId> = new.indexes.iter().map(|i| &i.id).collect();
        for lost in old.indexes.iter().filter(|i| !kept.contains(&i.id)) {
            if columns.iter().any(|c| index_uses(lost, c)) {
                found.push(format!("«{own}» pierde el índice «{}»", lost.name));
            }
        }
    }
    let triggers = base.opaque.iter().filter(|o| o.kind == OpaqueKind::Trigger);
    for trigger in triggers {
        let owner = base
            .tables
            .iter()
            .find(|t| Some(&t.name) == trigger.parent.as_ref());
        if let Some(owner) = owner.filter(|t| !gone.now.contains_key(&t.id)) {
            let (name, owner) = (&trigger.name.name, &owner.name.name);
            found.push(format!("Se elimina el trigger «{name}» de «{owner}»"));
        }
    }
    found
}

struct Gone<'a> {
    base: &'a SchemaModel,
    now: HashMap<&'a ObjectId, &'a Table>,
}

impl<'a> Gone<'a> {
    fn new(base: &'a SchemaModel, current: &'a SchemaModel) -> Self {
        let now = current.tables.iter().map(|t| (&t.id, t)).collect();
        Self { base, now }
    }

    /// Columns that a table of the database no longer has.
    fn columns_of(&self, old: &'a Table) -> Vec<&'a String> {
        let kept = self.now.get(&old.id).into_iter().flat_map(|t| &t.columns);
        let kept: HashSet<&ObjectId> = kept.map(|c| &c.id).collect();
        let gone = old.columns.iter().filter(|c| !kept.contains(&c.id));
        gone.map(|c| &c.name).collect()
    }

    /// Whether the table, or one of those columns, goes away.
    fn lacks(
        &self,
        table: &dbcraft_core::domain::schema::QualifiedName,
        columns: &[String],
    ) -> bool {
        let old = self.base.tables.iter().find(|t| &t.name == table);
        old.is_some_and(|old| {
            let gone = self.columns_of(old);
            !self.now.contains_key(&old.id) || columns.iter().any(|c| gone.contains(&c))
        })
    }
}
