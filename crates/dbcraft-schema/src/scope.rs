use std::collections::HashMap;

use dbcraft_core::domain::schema::{OpaqueKind, OpaqueObject, QualifiedName};
use dbcraft_core::EngineKind;

use crate::sql_text::references;

/// What the names written in a text can stand for, among some objects.
///
/// A name without a schema is looked for in `search_path`. If that is not known, it can be any
/// object with that name.
pub(crate) struct Scope<'a> {
    engine: EngineKind,
    by_name: HashMap<String, Vec<QualifiedName>>,
    search_path: &'a [String],
}

impl<'a> Scope<'a> {
    pub(crate) fn new(
        engine: EngineKind,
        names: impl IntoIterator<Item = QualifiedName>,
        search_path: &'a [String],
    ) -> Self {
        let mut by_name: HashMap<String, Vec<QualifiedName>> = HashMap::new();
        for name in names {
            let name = key(engine, &name);
            let same = by_name.entry(name.name.clone()).or_default();
            if !same.contains(&name) {
                same.push(name);
            }
        }
        Self {
            engine,
            by_name,
            search_path,
        }
    }

    /// The objects that each name of `sql` can be, as `key` writes them. There is only one when
    /// it is certain. `schema` is the one of the object that the text belongs to.
    pub(crate) fn uses<'s>(
        &'s self,
        sql: &'s str,
        schema: &'s str,
    ) -> impl Iterator<Item = Vec<&'s QualifiedName>> + 's {
        references(sql).filter_map(move |(qualifier, name)| {
            let named = QualifiedName::new(qualifier.as_deref().unwrap_or(schema), name);
            let wanted = key(self.engine, &named);
            let same = self.by_name.get(&wanted.name)?;
            // If the qualifier is a table or an alias, the name is a column and nothing matches.
            // Without one, SQLite cannot use another database.
            if qualifier.is_some() || self.engine == EngineKind::Sqlite {
                return same.iter().find(|n| **n == wanted).map(|n| vec![n]);
            }
            if self.search_path.is_empty() {
                return Some(same.iter().collect());
            }
            let path = self.search_path.iter().map(String::as_str);
            // Some objects are outside any schema.
            let mut path = path.chain([""]);
            let found = path.find_map(|schema| same.iter().find(|n| n.schema == schema));
            found.map(|n| vec![n])
        })
    }

    /// The same for an object kept as text.
    pub(crate) fn uses_of<'s>(
        &'s self,
        object: &'s OpaqueObject,
    ) -> impl Iterator<Item = Vec<&'s QualifiedName>> + 's {
        let sql = object.definition.as_deref().unwrap_or_default();
        self.uses(sql, &object.name.schema)
    }
}

/// The same for every way of writing a name. SQLite ignores the case, also between quotes.
pub(crate) fn key(engine: EngineKind, name: &QualifiedName) -> QualifiedName {
    match engine {
        EngineKind::Postgres => name.clone(),
        EngineKind::Sqlite => QualifiedName::new(
            name.schema.to_ascii_lowercase(),
            name.name.to_ascii_lowercase(),
        ),
    }
}

pub(crate) fn is_view(object: &OpaqueObject) -> bool {
    matches!(object.kind, OpaqueKind::View | OpaqueKind::MaterializedView)
}
