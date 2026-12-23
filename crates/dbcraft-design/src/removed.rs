use std::collections::{HashMap, HashSet};

use dbcraft_core::domain::schema::{
    Constraint, ConstraintKind, ObjectId, QualifiedName, SchemaModel, Table,
};

/// See `Design::with_removed`.
pub fn with_removed(base: &SchemaModel, current: &SchemaModel) -> SchemaModel {
    let mut merged = current.clone();
    let places: HashMap<ObjectId, usize> = current
        .tables
        .iter()
        .enumerate()
        .map(|(place, t)| (t.id.clone(), place))
        .collect();
    for old in &base.tables {
        match places.get(&old.id) {
            Some(&place) => put_columns_back(old, &mut merged.tables[place]),
            None => merged.tables.push(Table {
                constraints: without_foreign_keys(&old.constraints),
                ..old.clone()
            }),
        }
    }
    let names = Names::new(base, &merged);
    let mut gone: HashMap<&ObjectId, Vec<Constraint>> = HashMap::new();
    for old in &base.tables {
        let kept: HashSet<&ObjectId> = match places.get(&old.id) {
            Some(&place) => current.tables[place]
                .constraints
                .iter()
                .map(|c| &c.id)
                .collect(),
            None => HashSet::new(),
        };
        let lost = old.constraints.iter().filter(|c| !kept.contains(&c.id));
        let keys = lost.filter_map(|c| names.foreign_key(old, c)).collect();
        gone.insert(&old.id, keys);
    }
    drop(names);
    for table in &mut merged.tables {
        table
            .constraints
            .extend(gone.remove(&table.id).unwrap_or_default());
    }
    merged
}

fn without_foreign_keys(constraints: &[Constraint]) -> Vec<Constraint> {
    let own = |c: &&Constraint| !matches!(c.kind, ConstraintKind::ForeignKey(_));
    constraints.iter().filter(own).cloned().collect()
}

/// Each one goes after the column it used to follow.
fn put_columns_back(old: &Table, table: &mut Table) {
    let mut place = 0;
    for column in &old.columns {
        match table.columns.iter().position(|c| c.id == column.id) {
            Some(found) => place = found + 1,
            None => {
                table.columns.insert(place, column.clone());
                place += 1;
            }
        }
    }
}

/// Current names of what the foreign keys of the database mention.
struct Names<'a> {
    tables: HashMap<&'a QualifiedName, (&'a Table, QualifiedName)>,
    columns: HashMap<&'a ObjectId, String>,
}

impl<'a> Names<'a> {
    fn new(base: &'a SchemaModel, merged: &'a SchemaModel) -> Self {
        let now: HashMap<&ObjectId, &Table> = merged.tables.iter().map(|t| (&t.id, t)).collect();
        let tables = base.tables.iter().map(|t| {
            let name = now.get(&t.id).map_or(&t.name, |found| &found.name);
            (&t.name, (t, name.clone()))
        });
        let columns = merged.tables.iter().flat_map(|t| &t.columns);
        Self {
            tables: tables.collect(),
            columns: columns.map(|c| (&c.id, c.name.clone())).collect(),
        }
    }

    fn column(&self, table: &Table, name: &String) -> String {
        let found = table.column(name).and_then(|c| self.columns.get(&c.id));
        found.unwrap_or(name).clone()
    }

    fn foreign_key(&self, owner: &Table, constraint: &Constraint) -> Option<Constraint> {
        let ConstraintKind::ForeignKey(key) = &constraint.kind else {
            return None;
        };
        let mut key = key.clone();
        key.columns = key.columns.iter().map(|c| self.column(owner, c)).collect();
        if let Some((target, name)) = self.tables.get(&key.referenced_table) {
            let columns = key.referenced_columns.iter();
            key.referenced_columns = columns.map(|c| self.column(target, c)).collect();
            key.referenced_table = name.clone();
        }
        Some(Constraint {
            kind: ConstraintKind::ForeignKey(key),
            ..constraint.clone()
        })
    }
}
