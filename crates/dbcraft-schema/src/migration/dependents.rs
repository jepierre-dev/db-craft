use std::collections::HashSet;

use dbcraft_core::domain::schema::{OpaqueKind, OpaqueObject, QualifiedName, SchemaModel};
use dbcraft_core::EngineKind;

use crate::scope::{is_view, key, Scope};

pub(crate) struct Dependent<'a> {
    pub(crate) object: &'a OpaqueObject,
    /// What it may be using, if its text does not say which one of several it is.
    pub(crate) guessed: Option<QualifiedName>,
}

/// Objects that stop working, or prevent the change, if `seeds` are replaced: the views that
/// mention them, directly or through other views, and whatever belongs to those views.
/// In SQLite also the triggers and unusual indexes of the replaced tables.
///
/// If it cannot be known which object a text uses, any that could be the one counts: recreating
/// a view for nothing is better than a plan that fails.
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
    let engine = model.engine;
    let relations = model.opaque.iter();
    let relations = relations.filter(|o| o.kind.is_table_like() || is_view(o));
    let tables = model.tables.iter().map(|t| &t.name);
    let known = tables.chain(relations.map(|o| &o.name));
    let known = known.chain(seeds.iter().copied()).cloned();
    let scope = Scope::new(engine, known, search_path);
    let mut names: HashSet<QualifiedName> = seeds.iter().map(|n| key(engine, n)).collect();
    let mut views: HashSet<QualifiedName> = HashSet::new();
    loop {
        let before = found.len();
        for object in &model.opaque {
            if found.iter().any(|f| f.object.id == object.id) {
                continue;
            }
            let is_view = is_view(object);
            let belongs_to = |names: &HashSet<QualifiedName>| {
                let parent = object.parent.as_ref();
                parent.is_some_and(|p| names.contains(&key(engine, p)))
            };
            let use_found = if is_view {
                find_use(&scope, object, &names)
            } else if is_sqlite {
                if !matches!(object.kind, OpaqueKind::Trigger | OpaqueKind::Index) {
                    None
                } else if belongs_to(&names) {
                    Some(Use::Certain)
                } else {
                    find_use(&scope, object, &names)
                }
            } else if belongs_to(&views) {
                Some(Use::Certain)
            } else if object.kind == OpaqueKind::Comment {
                find_use(&scope, object, &views)
            } else {
                None
            };
            let Some(use_found) = use_found else {
                continue;
            };
            if is_view {
                names.insert(key(engine, &object.name));
                views.insert(key(engine, &object.name));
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

/// Whether the text of `object` uses any of `names`.
fn find_use(scope: &Scope, object: &OpaqueObject, names: &HashSet<QualifiedName>) -> Option<Use> {
    let mut guessed = None;
    for candidates in scope.uses_of(object) {
        let used = candidates.iter().filter(|n| names.contains(**n)).min();
        let Some(used) = used else {
            continue;
        };
        if candidates.len() == 1 {
            return Some(Use::Certain);
        }
        guessed.get_or_insert_with(|| Use::Guessed((*used).clone()));
    }
    guessed
}
