//! Which object each name refers to, and which columns each source has.
use std::cell::Cell;

use dbcraft_core::EngineKind;

use crate::names::same;
use crate::query::{Cte, Origin, Source};
use crate::text::Text;
use crate::SchemaIndex;

mod output;
mod relation;

pub(crate) use output::is_operand_end;

/// Work allowed for a request, so that views on top of views cannot make it endless.
const BUDGET: usize = 20_000;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Col {
    pub(crate) name: String,
    /// Empty if it is not known.
    pub(crate) native: String,
    /// Nobody can write to it.
    pub(crate) generated: bool,
}

/// The schema as seen with a `search_path`.
pub(crate) struct Resolver<'a> {
    pub(crate) index: &'a SchemaIndex,
    /// Position of each schema in the path, if it is there.
    ranks: Vec<Option<usize>>,
    budget: Cell<usize>,
}

impl<'a> Resolver<'a> {
    pub(crate) fn new(index: &'a SchemaIndex, search_path: &[String]) -> Self {
        let position = |schema: &String| match search_path {
            [] => (schema == "public").then_some(0),
            path => path.iter().position(|p| p == schema),
        };
        let schemas = index.schemas.iter().enumerate();
        let ranks = schemas.map(|(i, schema)| match index.engine() {
            EngineKind::Postgres => position(schema),
            EngineKind::Sqlite => Some(i),
        });
        Self {
            index,
            ranks: ranks.collect(),
            budget: Cell::new(BUDGET),
        }
    }

    pub(crate) fn rank(&self, schema: u32) -> Option<usize> {
        self.ranks.get(schema as usize).copied().flatten()
    }

    /// The relation a name refers to. Without a schema, the first one in the path.
    pub(crate) fn relation(&self, path: &[String]) -> Option<u32> {
        let (name, schema) = path.split_last()?;
        let found = self.index.named(name).iter().copied();
        match schema.last() {
            Some(schema) => {
                let is_there = |&i: &u32| self.is_schema(&self.index.name(i).schema, schema);
                { found }.find(is_there)
            }
            None => {
                let ranked = found.filter_map(|i| {
                    let schema = self.index.relations[i as usize].schema;
                    Some((self.rank(schema)?, i))
                });
                ranked.min().map(|(_, i)| i)
            }
        }
    }

    pub(crate) fn is_schema(&self, real: &str, written: &str) -> bool {
        same(self.index.engine(), real, written)
    }

    /// Whether the relation can be used without its schema.
    pub(crate) fn is_visible(&self, relation: u32) -> bool {
        let name = &self.index.name(relation).name;
        let found = self.index.relations[relation as usize];
        // The system catalog always goes first.
        let is_hidden = self.index.engine() == EngineKind::Postgres && name.starts_with("pg_");
        !is_hidden
            && self.rank(found.schema).is_some()
            && (!found.is_repeated || self.relation(std::slice::from_ref(name)) == Some(relation))
    }

    /// The name by which its columns can be qualified.
    pub(crate) fn qualifier(&self, text: &Text, source: &Source) -> Option<String> {
        if let Some(name) = source.fixed_name {
            return Some(name.to_string());
        }
        match (&source.origin, source.alias) {
            (_, Some(alias)) => text.name(alias),
            (Origin::Named(path), None) => path.last().cloned(),
            (Origin::Function(name), None) => Some(name.clone()),
            (Origin::Query(_), None) => None,
        }
    }

    /// The relation behind a source, unless it is a CTE, a function or a subquery.
    pub(crate) fn source_relation(&self, source: &Source, ctes: &[Cte]) -> Option<u32> {
        match &source.origin {
            Origin::Named(path) if self.cte(path, ctes).is_none() => self.relation(path),
            _ => None,
        }
    }

    pub(crate) fn columns(&self, text: &Text, source: &Source, ctes: &[Cte]) -> Vec<Col> {
        self.source_columns(text, source, ctes, 0)
    }

    fn cte(&self, path: &[String], ctes: &[Cte]) -> Option<usize> {
        let [name] = path else {
            return None;
        };
        ctes.iter()
            .rposition(|cte| same(self.index.engine(), &cte.name, name))
    }

    fn source_columns(&self, text: &Text, source: &Source, ctes: &[Cte], depth: usize) -> Vec<Col> {
        let mut columns = match &source.origin {
            Origin::Query(span) => self.output(text, *span, ctes, depth + 1),
            Origin::Function(name) => self.function_columns(text, name, source),
            Origin::Named(path) => match self.cte(path, ctes) {
                Some(i) => {
                    let mut columns = self.output(text, ctes[i].body, &ctes[..i], depth + 1);
                    rename(&mut columns, ctes[i].columns.iter().map(|name| (name, "")));
                    columns
                }
                None => match self.relation(path) {
                    Some(relation) => self.relation_columns(relation, depth),
                    None => Vec::new(),
                },
            },
        };
        let names = source.columns.iter();
        rename(
            &mut columns,
            names.map(|(name, native)| (name, native.as_str())),
        );
        columns
    }
}

fn rename<'n>(columns: &mut Vec<Col>, names: impl Iterator<Item = (&'n String, &'n str)>) {
    for (i, (name, native)) in names.enumerate() {
        if i >= columns.len() {
            columns.push(Col::default());
        }
        columns[i].name.clone_from(name);
        if !native.is_empty() {
            columns[i].native = native.to_string();
        }
    }
}
