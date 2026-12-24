use std::collections::HashSet;

use dbcraft_core::domain::schema::{OpaqueKind, OpaqueObject, QualifiedName, SchemaModel};
use dbcraft_core::EngineKind;

use crate::sql_text::references;

pub(crate) struct Dependent<'a> {
    pub(crate) object: &'a OpaqueObject,
    /// What it may be using, if its text does not say which one of several it is.
    pub(crate) guessed: Option<QualifiedName>,
}

/// Objects that stop working, or prevent the change, if `seeds` are replaced: the views that
/// mention them, directly or through other views, and whatever belongs to those views.
/// In SQLite also the triggers and unusual indexes of the replaced tables.
///
/// A name without a schema is looked for in `search_path`. If that is not known, any object with
/// that name could be the one: recreating a view for nothing is better than a plan that fails.
pub(crate) fn dependents<'a>(
    model: &'a SchemaModel,
    seeds: &[&QualifiedName],
    search_path: &[String],
) -> Vec<Dependent<'a>> {
    let is_sqlite = model.engine == EngineKind::Sqlite;
    let mut found: Vec<Dependent> = Vec::new();
    if seeds.is_empty() {
        return found;
    }
    let scope = Scope::new(model, search_path);
    let mut names: HashSet<QualifiedName> = seeds.iter().map(|n| lowercase(n)).collect();
    let mut views: HashSet<QualifiedName> = HashSet::new();
    loop {
        let before = found.len();
        for object in &model.opaque {
            if found.iter().any(|f| f.object.id == object.id) {
                continue;
            }
            let is_view = matches!(object.kind, OpaqueKind::View | OpaqueKind::MaterializedView);
            let belongs_to = |names: &HashSet<QualifiedName>| {
                let parent = object.parent.as_ref();
                parent.is_some_and(|p| names.contains(&lowercase(p)))
            };
            let use_found = if is_view {
                scope.find_use(object, &names)
            } else if is_sqlite {
                if !matches!(object.kind, OpaqueKind::Trigger | OpaqueKind::Index) {
                    None
                } else if belongs_to(&names) {
                    Some(Use::Certain)
                } else {
                    scope.find_use(object, &names)
                }
            } else if belongs_to(&views) {
                Some(Use::Certain)
            } else if object.kind == OpaqueKind::Comment {
                scope.find_use(object, &views)
            } else {
                None
            };
            let Some(use_found) = use_found else {
                continue;
            };
            if is_view {
                names.insert(lowercase(&object.name));
                views.insert(lowercase(&object.name));
            }
            let guessed = match use_found {
                Use::Certain => None,
                Use::Guessed(name) => Some(name),
            };
            found.push(Dependent { object, guessed });
        }
        if found.len() == before {
            return found;
        }
    }
}

enum Use {
    Certain,
    Guessed(QualifiedName),
}

/// What the names written in a text stand for.
struct Scope<'a> {
    engine: EngineKind,
    /// Tables, views and the like, in lower case.
    relations: HashSet<QualifiedName>,
    search_path: &'a [String],
}

impl<'a> Scope<'a> {
    fn new(model: &SchemaModel, search_path: &'a [String]) -> Self {
        let opaque = model.opaque.iter().filter(|o| {
            o.kind.is_table_like()
                || matches!(o.kind, OpaqueKind::View | OpaqueKind::MaterializedView)
        });
        let tables = model.tables.iter().map(|t| &t.name);
        Self {
            engine: model.engine,
            relations: tables
                .chain(opaque.map(|o| &o.name))
                .map(lowercase)
                .collect(),
            search_path,
        }
    }

    /// Whether the text of `object` uses any of `names`.
    fn find_use(&self, object: &OpaqueObject, names: &HashSet<QualifiedName>) -> Option<Use> {
        let sql = object.definition.as_deref().unwrap_or_default();
        let mut guessed = None;
        for (qualifier, name) in references(sql) {
            let name = name.to_ascii_lowercase();
            // If the qualifier is a table or an alias, the name is a column and matches nothing.
            let schema = match (qualifier, self.engine) {
                (Some(schema), _) => Some(schema.to_ascii_lowercase()),
                // It cannot use another database.
                (None, EngineKind::Sqlite) => Some(object.name.schema.to_ascii_lowercase()),
                (None, _) if self.search_path.is_empty() => None,
                (None, _) => match self.first_in_path(&name) {
                    Some(schema) => Some(schema),
                    None => continue,
                },
            };
            if let Some(schema) = schema {
                if names.contains(&QualifiedName { schema, name }) {
                    return Some(Use::Certain);
                }
                continue;
            }
            let mut candidates: Vec<_> = names.iter().filter(|n| n.name == name).collect();
            candidates.sort();
            let Some(candidate) = candidates.first() else {
                continue;
            };
            if self.relations.iter().filter(|r| r.name == name).count() < 2 {
                return Some(Use::Certain);
            }
            guessed.get_or_insert_with(|| Use::Guessed((*candidate).clone()));
        }
        guessed
    }

    fn first_in_path(&self, name: &str) -> Option<String> {
        let schemas = self.search_path.iter().map(|s| s.to_ascii_lowercase());
        let mut found = schemas.map(|schema| QualifiedName::new(schema, name));
        found
            .find(|n| self.relations.contains(n))
            .map(|found| found.schema)
    }
}

fn lowercase(name: &QualifiedName) -> QualifiedName {
    QualifiedName::new(
        name.schema.to_ascii_lowercase(),
        name.name.to_ascii_lowercase(),
    )
}
