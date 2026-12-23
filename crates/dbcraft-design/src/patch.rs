use std::collections::HashMap;

use dbcraft_core::domain::schema::{EnumType, ObjectId, OpaqueObject, SchemaModel, Table};

/// What an edit changed, to go back and forth without keeping a whole schema per step.
#[derive(Debug, Clone, Default)]
pub struct Patch {
    tables: ListPatch<Table>,
    enums: ListPatch<EnumType>,
    opaque: ListPatch<OpaqueObject>,
}

impl Patch {
    pub fn between(old: &SchemaModel, new: &SchemaModel) -> Self {
        Self {
            tables: ListPatch::between(&old.tables, &new.tables),
            enums: ListPatch::between(&old.enums, &new.enums),
            opaque: ListPatch::between(&old.opaque, &new.opaque),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.tables.is_empty() && self.enums.is_empty() && self.opaque.is_empty()
    }

    pub fn redo(&self, model: &mut SchemaModel) {
        self.tables
            .swap(&mut model.tables, |p| (&p.before, &p.after));
        self.enums.swap(&mut model.enums, |p| (&p.before, &p.after));
        self.opaque
            .swap(&mut model.opaque, |p| (&p.before, &p.after));
    }

    pub fn undo(&self, model: &mut SchemaModel) {
        self.tables
            .swap(&mut model.tables, |p| (&p.after, &p.before));
        self.enums.swap(&mut model.enums, |p| (&p.after, &p.before));
        self.opaque
            .swap(&mut model.opaque, |p| (&p.after, &p.before));
    }
}

/// The items that are not the same on both sides, with their place in each one. Edits never
/// change the order of the others.
#[derive(Debug, Clone)]
struct ListPatch<T> {
    before: Vec<(usize, T)>,
    after: Vec<(usize, T)>,
}

impl<T> Default for ListPatch<T> {
    fn default() -> Self {
        Self {
            before: Vec::new(),
            after: Vec::new(),
        }
    }
}

type Side<T> = Vec<(usize, T)>;

impl<T: Identified + Clone + PartialEq> ListPatch<T> {
    fn between(old: &[T], new: &[T]) -> Self {
        Self {
            before: missing_from(old, new),
            after: missing_from(new, old),
        }
    }

    fn is_empty(&self) -> bool {
        self.before.is_empty() && self.after.is_empty()
    }

    fn swap(&self, items: &mut Vec<T>, sides: impl Fn(&Self) -> (&Side<T>, &Side<T>)) {
        let (remove, insert) = sides(self);
        for (place, _) in remove.iter().rev() {
            items.remove(*place);
        }
        for (place, item) in insert {
            items.insert(*place, item.clone());
        }
    }
}

fn missing_from<T: Identified + Clone + PartialEq>(items: &[T], others: &[T]) -> Side<T> {
    let others: HashMap<&ObjectId, &T> = others.iter().map(|item| (item.id(), item)).collect();
    let items = items.iter().enumerate();
    items
        .filter(|(_, item)| others.get(item.id()) != Some(item))
        .map(|(place, item)| (place, item.clone()))
        .collect()
}

trait Identified {
    fn id(&self) -> &ObjectId;
}

impl Identified for Table {
    fn id(&self) -> &ObjectId {
        &self.id
    }
}

impl Identified for EnumType {
    fn id(&self) -> &ObjectId {
        &self.id
    }
}

impl Identified for OpaqueObject {
    fn id(&self) -> &ObjectId {
        &self.id
    }
}
