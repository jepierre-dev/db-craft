use std::collections::HashMap;

use dbcraft_core::domain::schema::{ObjectId, SchemaModel, Table};

/// How an object is compared to the database. The ones that are the same have none.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    New,
    Changed,
    Removed,
}

pub(crate) type Statuses = HashMap<ObjectId, Status>;

/// Every object with something to apply. A table counts as changed if anything in it is.
pub(crate) fn statuses(base: &SchemaModel, current: &SchemaModel) -> Statuses {
    let mut found = Statuses::new();
    let same = compare(&base.tables, &current.tables, |t| &t.id, &mut found);
    for (old, new) in same {
        parts(old, new, &mut found);
    }
    for table in &current.tables {
        if found.get(&table.id) == Some(&Status::New) {
            let columns = table.columns.iter().map(|c| &c.id);
            let keys = table.constraints.iter().map(|c| &c.id);
            let all = columns
                .chain(keys)
                .chain(table.indexes.iter().map(|i| &i.id));
            found.extend(all.map(|id| (id.clone(), Status::New)));
        }
    }
    compare(&base.enums, &current.enums, |e| &e.id, &mut found);
    compare(&base.opaque, &current.opaque, |o| &o.id, &mut found);
    found
}

fn parts(old: &Table, new: &Table, found: &mut Statuses) {
    compare(&old.columns, &new.columns, |c| &c.id, found);
    compare(&old.constraints, &new.constraints, |c| &c.id, found);
    compare(&old.indexes, &new.indexes, |i| &i.id, found);
}

/// Writes down the differences, and returns the pairs that are on both sides and changed.
fn compare<'a, T: PartialEq>(
    old: &'a [T],
    new: &'a [T],
    id: impl Fn(&T) -> &ObjectId,
    found: &mut Statuses,
) -> Vec<(&'a T, &'a T)> {
    let before: HashMap<&ObjectId, &T> = old.iter().map(|item| (id(item), item)).collect();
    let mut changed = Vec::new();
    let mut kept = 0;
    for item in new {
        match before.get(id(item)) {
            None => {
                found.insert(id(item).clone(), Status::New);
            }
            Some(&other) => {
                kept += 1;
                if other != item {
                    found.insert(id(item).clone(), Status::Changed);
                    changed.push((other, item));
                }
            }
        }
    }
    if kept < old.len() {
        let after: std::collections::HashSet<&ObjectId> = new.iter().map(&id).collect();
        let gone = old.iter().filter(|item| !after.contains(id(item)));
        found.extend(gone.map(|item| (id(item).clone(), Status::Removed)));
    }
    changed
}
