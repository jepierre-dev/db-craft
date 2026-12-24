use std::collections::HashSet;

use dbcraft_core::domain::schema::{
    Column, Constraint, ConstraintKind, Index, IndexKey, ObjectId, SchemaModel, Table,
};

use super::lookup::{Lookup, Object};
use crate::diff::{compare, Change, Ids, Links};
use crate::sql_text::identifiers;

/// Adds to `design` whatever changed in the database since `base`, the version the design comes
/// from. If those changes and the designed ones touch the same objects, or use what the others
/// change, nobody but the user can decide, so it returns the external changes that collide.
pub fn reconcile(
    base: &SchemaModel,
    design: &SchemaModel,
    current: &SchemaModel,
) -> Result<SchemaModel, Vec<String>> {
    let (drift, drift_links) = compare(base, current, Ids::Exact);
    if drift.is_empty() {
        return Ok(design.clone());
    }
    let (planned, planned_links) = compare(base, design, Ids::Exact);
    let (base, wanted, found) = (Lookup::new(base), Lookup::new(design), Lookup::new(current));

    let mut written = HashSet::new();
    let mut read = HashSet::new();
    for change in &planned.changes {
        let touched = Touched::by(change, &base, &wanted, &planned_links);
        written.extend(touched.written);
        read.extend(touched.read);
    }
    let conflicts: Vec<String> = drift
        .changes
        .iter()
        .filter(|change| {
            let touched = Touched::by(change, &base, &found, &drift_links);
            !touched.written.is_disjoint(&written)
                || !touched.written.is_disjoint(&read)
                || !touched.read.is_disjoint(&written)
        })
        .map(|change| change.action.to_string())
        .collect();
    if !conflicts.is_empty() {
        return Err(conflicts);
    }
    Ok(merged(
        &drift.changes,
        design,
        &planned_links,
        &found,
        &drift_links,
    ))
}

/// Names of tables, types and other objects, in lower case. Letter case and schemas are ignored
/// because the SQL text may omit them: at worst it finds a conflict that is not one.
#[derive(Default)]
struct Touched {
    written: HashSet<String>,
    read: HashSet<String>,
}

impl Touched {
    fn by(change: &Change, before: &Lookup, after: &Lookup, links: &Links) -> Self {
        let mut touched = Self::default();
        let old = links.get(&change.object).unwrap_or(&change.object);
        let versions = [before.get(old), after.get(&change.object)];
        for object in versions.into_iter().flatten() {
            touched.add(object);
        }
        touched
    }

    fn write(&mut self, name: &str) {
        // Functions are named with their arguments.
        let name = name.split('(').next().unwrap_or(name);
        self.written.insert(name.to_ascii_lowercase());
    }

    fn mention(&mut self, sql: &str) {
        self.read
            .extend(identifiers(sql).map(|name| name.to_ascii_lowercase()));
    }

    fn add(&mut self, object: Object) {
        match object {
            Object::Enum(e) => self.write(&e.name.name),
            Object::Opaque(o) => {
                self.write(&o.name.name);
                if let Some(parent) = &o.parent {
                    self.write(&parent.name);
                }
                self.mention(o.definition.as_deref().unwrap_or_default());
            }
            Object::Table(t) => {
                self.write(&t.name.name);
                t.columns.iter().for_each(|c| self.column(c));
                t.constraints.iter().for_each(|c| self.constraint(c));
                t.indexes.iter().for_each(|i| self.index(i));
            }
            Object::Column(t, c) => {
                self.write(&t.name.name);
                self.column(c);
            }
            Object::Constraint(t, c) => {
                self.write(&t.name.name);
                self.constraint(c);
            }
            Object::Index(t, i) => {
                self.write(&t.name.name);
                self.index(i);
            }
        }
    }

    fn column(&mut self, column: &Column) {
        self.mention(&column.column_type.native);
        self.mention(column.default.as_deref().unwrap_or_default());
        let generated = column.generated.as_ref();
        self.mention(generated.map_or("", |g| &g.expression));
    }

    fn constraint(&mut self, constraint: &Constraint) {
        match &constraint.kind {
            ConstraintKind::ForeignKey(fk) => {
                let name = fk.referenced_table.name.to_ascii_lowercase();
                self.read.insert(name);
            }
            ConstraintKind::Check { expression } => self.mention(expression),
            ConstraintKind::PrimaryKey { .. } | ConstraintKind::Unique { .. } => {}
        }
    }

    fn index(&mut self, index: &Index) {
        for part in &index.parts {
            if let IndexKey::Expression(sql) = &part.key {
                self.mention(sql);
            }
        }
        self.mention(index.predicate.as_deref().unwrap_or_default());
    }
}

/// The design with the current version of whatever changed on its own.
fn merged(
    drift: &[Change],
    design: &SchemaModel,
    planned_links: &Links,
    found: &Lookup,
    drift_links: &Links,
) -> SchemaModel {
    // By the id each object had in the common version.
    let original = |links: &Links, id: &ObjectId| links.get(id).unwrap_or(id).clone();
    let mut drifted = HashSet::new();
    for change in drift {
        let owner = match found.get(&change.object) {
            Some(object) => object.owner_id(),
            // Something that is gone, whose table may still be there.
            None => &change.object,
        };
        drifted.insert(original(drift_links, owner));
    }
    let base_table = |table: &Table| original(drift_links, &table.id);
    for table in &found.model.tables {
        // A dropped column, constraint or index only shows in the table that lost it.
        let mut parts = design.tables.iter();
        let same = parts.find(|t| original(planned_links, &t.id) == base_table(table));
        let lost_something = same.is_some_and(|t| {
            let ids = t.columns.iter().map(|c| &c.id);
            let ids = ids.chain(t.constraints.iter().map(|c| &c.id));
            let mut ids = ids.chain(t.indexes.iter().map(|i| &i.id));
            ids.any(|id| drifted.contains(&original(planned_links, id)))
        });
        if lost_something {
            drifted.insert(base_table(table));
        }
    }

    let mut result = design.clone();
    let from_design = |id: &ObjectId| original(planned_links, id);
    let from_current = |id: &ObjectId| original(drift_links, id);
    let current = found.model;
    let ids = (&from_design as &OriginalId, &from_current as &OriginalId);
    replace(
        &mut result.tables,
        &current.tables,
        &drifted,
        |t| &t.id,
        ids,
    );
    replace(&mut result.enums, &current.enums, &drifted, |e| &e.id, ids);
    replace(
        &mut result.opaque,
        &current.opaque,
        &drifted,
        |o| &o.id,
        ids,
    );
    result
}

/// Gives an object the id it had in the common version, or its own if it was not there.
type OriginalId<'a> = dyn Fn(&ObjectId) -> ObjectId + 'a;

fn replace<T: Clone>(
    objects: &mut Vec<T>,
    current: &[T],
    drifted: &HashSet<ObjectId>,
    id: impl Fn(&T) -> &ObjectId,
    (from_design, from_current): (&OriginalId, &OriginalId),
) {
    let mut pending: Vec<&T> = current.iter().collect();
    pending.retain(|o| drifted.contains(&from_current(id(o))));
    objects.retain_mut(|object| {
        let original = from_design(id(object));
        if !drifted.contains(&original) {
            return true;
        }
        let same = pending.iter().position(|o| from_current(id(o)) == original);
        same.map(|i| *object = pending.remove(i).clone()).is_some()
    });
    objects.extend(pending.into_iter().cloned());
}
