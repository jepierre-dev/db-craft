use std::collections::{HashMap, HashSet};

use dbcraft_core::domain::schema::{
    Column, Constraint, EnumType, Index, ObjectId, OpaqueObject, SchemaModel, Table,
};

/// Finds any object of a model by its id, and the one it belongs to.
pub(crate) struct Lookup<'a> {
    pub(crate) model: &'a SchemaModel,
    objects: HashMap<&'a ObjectId, Object<'a>>,
}

#[derive(Clone, Copy)]
pub(crate) enum Object<'a> {
    Table(&'a Table),
    Column(&'a Table, &'a Column),
    Constraint(&'a Table, &'a Constraint),
    Index(&'a Table, &'a Index),
    Enum(&'a EnumType),
    Opaque(&'a OpaqueObject),
}

impl<'a> Lookup<'a> {
    pub(crate) fn new(model: &'a SchemaModel) -> Self {
        let mut objects = HashMap::new();
        for t in &model.tables {
            objects.insert(&t.id, Object::Table(t));
            objects.extend(t.columns.iter().map(|c| (&c.id, Object::Column(t, c))));
            let constraints = t.constraints.iter();
            objects.extend(constraints.map(|c| (&c.id, Object::Constraint(t, c))));
            objects.extend(t.indexes.iter().map(|i| (&i.id, Object::Index(t, i))));
        }
        objects.extend(model.enums.iter().map(|e| (&e.id, Object::Enum(e))));
        objects.extend(model.opaque.iter().map(|o| (&o.id, Object::Opaque(o))));
        Self { model, objects }
    }

    pub(crate) fn get(&self, id: &ObjectId) -> Option<Object<'a>> {
        self.objects.get(id).copied()
    }

    pub(crate) fn column(&self, id: &ObjectId) -> Option<(&'a Table, &'a Column)> {
        match self.get(id)? {
            Object::Column(table, column) => Some((table, column)),
            _ => None,
        }
    }

    pub(crate) fn table(&self, id: &ObjectId) -> Option<&'a Table> {
        self.get(id)?.table()
    }

    pub(crate) fn opaque(&self, id: &ObjectId) -> Option<&'a OpaqueObject> {
        match self.get(id)? {
            Object::Opaque(object) => Some(object),
            _ => None,
        }
    }
}

impl<'a> Object<'a> {
    /// The table it is or belongs to.
    pub(crate) fn table(self) -> Option<&'a Table> {
        match self {
            Self::Table(t) | Self::Column(t, _) | Self::Constraint(t, _) | Self::Index(t, _) => {
                Some(t)
            }
            Self::Enum(_) | Self::Opaque(_) => None,
        }
    }

    /// Id of the table, type or object kept as text it is or belongs to.
    pub(crate) fn owner_id(self) -> &'a ObjectId {
        match self {
            Self::Enum(e) => &e.id,
            Self::Opaque(o) => &o.id,
            Self::Table(t) | Self::Column(t, _) | Self::Constraint(t, _) | Self::Index(t, _) => {
                &t.id
            }
        }
    }
}

/// A name nobody uses, for things that only exist while the plan runs.
pub(crate) fn unused_name(wanted: &str, used: &HashSet<String>) -> String {
    let is_free = |name: &String| !used.contains(&name.to_ascii_lowercase());
    let mut candidates = (1..).map(|n| format!("{wanted}_{n}"));
    Some(wanted.to_string())
        .filter(is_free)
        .or_else(|| candidates.find(is_free))
        .unwrap_or_default()
}
