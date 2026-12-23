use std::collections::HashSet;

use dbcraft_core::domain::schema::{OpaqueKind, OpaqueObject, QualifiedName, SchemaModel};
use dbcraft_core::EngineKind;

use crate::sql_text::identifiers;

/// Objects that stop working, or prevent the change, if `seeds` are replaced: the views that
/// mention them, directly or through other views, and whatever belongs to those views.
/// In SQLite also the triggers and unusual indexes of the replaced tables.
pub(crate) fn dependents<'a>(
    model: &'a SchemaModel,
    seeds: &[&QualifiedName],
) -> Vec<&'a OpaqueObject> {
    let is_sqlite = model.engine == EngineKind::Sqlite;
    let mut names: HashSet<String> = seeds.iter().map(|n| n.name.to_ascii_lowercase()).collect();
    let mut views: HashSet<String> = HashSet::new();
    let mut found: Vec<&OpaqueObject> = Vec::new();
    if names.is_empty() {
        return found;
    }
    loop {
        let before = found.len();
        for object in &model.opaque {
            if found.iter().any(|f| f.id == object.id) {
                continue;
            }
            let is_view = matches!(object.kind, OpaqueKind::View | OpaqueKind::MaterializedView);
            let mentions = |names: &HashSet<String>| {
                let sql = object.definition.as_deref().unwrap_or_default();
                identifiers(sql).any(|name| names.contains(&name.to_ascii_lowercase()))
            };
            let belongs_to = |names: &HashSet<String>| {
                let parent = object.parent.as_ref();
                parent.is_some_and(|p| names.contains(&p.name.to_ascii_lowercase()))
            };
            let is_affected = if is_view {
                mentions(&names)
            } else if is_sqlite {
                matches!(object.kind, OpaqueKind::Trigger | OpaqueKind::Index)
                    && (belongs_to(&names) || mentions(&names))
            } else {
                belongs_to(&views) || object.kind == OpaqueKind::Comment && mentions(&views)
            };
            if is_affected {
                found.push(object);
                if is_view {
                    let name = object.name.name.to_ascii_lowercase();
                    names.insert(name.clone());
                    views.insert(name);
                }
            }
        }
        if found.len() == before {
            return found;
        }
    }
}
