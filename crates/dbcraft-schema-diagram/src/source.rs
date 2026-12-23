use std::collections::{BTreeMap, HashMap, HashSet};

use dbcraft_core::domain::schema::{
    ConstraintKind, IndexKey, ObjectId, OpaqueKind, SchemaModel, Table as ModelTable, TableOption,
};
use dbcraft_core::EngineKind;
use dbcraft_diagram::{Column, DiagramGraph, Relation, Table};

/// How to recognize a table later on: by identity and, if that fails, by name.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TableKey {
    pub id: String,
    pub schema: String,
    pub name: String,
}

/// Which of `known` is each of `tables`. Nothing is given to two tables.
pub fn match_tables(known: &[TableKey], tables: &[TableKey]) -> Vec<Option<usize>> {
    let by_id: HashMap<&str, usize> = known
        .iter()
        .enumerate()
        .filter(|(_, k)| !k.id.is_empty())
        .map(|(i, k)| (k.id.as_str(), i))
        .collect();
    let mut found: Vec<Option<usize>> = tables
        .iter()
        .map(|t| by_id.get(t.id.as_str()).copied())
        .collect();
    let taken: HashSet<usize> = found.iter().flatten().copied().collect();
    let by_name: HashMap<(&str, &str), usize> = known
        .iter()
        .enumerate()
        .filter(|(i, _)| !taken.contains(i))
        .map(|(i, k)| ((k.schema.as_str(), k.name.as_str()), i))
        .collect();
    for (table, found) in tables.iter().zip(&mut found) {
        if found.is_none() {
            *found = by_name
                .get(&(table.schema.as_str(), table.name.as_str()))
                .copied();
        }
    }
    found
}

/// Something of the database that the diagram does not draw.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Undrawn {
    /// Empty for what belongs to the whole database.
    pub schema: String,
    pub name: String,
    pub kind: UndrawnKind,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum UndrawnKind {
    /// A foreign key whose other table is not drawn.
    Relation,
    Enum,
    Object(OpaqueKind),
}

/// A database as the diagram needs it. What cannot be drawn is written down, never dropped.
#[derive(Clone, Debug, Default)]
pub struct DiagramSource {
    pub graph: DiagramGraph,
    /// One per table of the graph.
    pub keys: Vec<TableKey>,
    /// Schemas with tables, by name, and how many each one has.
    pub schemas: Vec<(String, usize)>,
    pub undrawn: Vec<Undrawn>,
}

impl DiagramSource {
    /// A graph that comes from no database.
    pub fn from_graph(graph: DiagramGraph) -> Self {
        let keys = graph.tables.iter().map(|t| TableKey {
            id: String::new(),
            schema: t.schema.clone(),
            name: t.name.clone(),
        });
        Self::new(keys.collect(), graph, Vec::new())
    }

    pub fn from_model(model: &SchemaModel) -> Self {
        let places: HashMap<_, usize> = model
            .tables
            .iter()
            .enumerate()
            .map(|(i, t)| (&t.name, i))
            .collect();
        let mut undrawn = Vec::new();
        let mut relations = Vec::new();
        for (source, table) in model.tables.iter().enumerate() {
            for (constraint, key) in table.foreign_keys() {
                let name = constraint.name.clone().unwrap_or_default();
                let Some(&target) = places.get(&key.referenced_table) else {
                    undrawn.push(Undrawn {
                        schema: table.name.schema.clone(),
                        name: format!("{} → {}", table.name.name, key.referenced_table.name),
                        kind: UndrawnKind::Relation,
                    });
                    continue;
                };
                let referenced = &model.tables[target];
                // Without a list of columns it references the primary key.
                let target_columns = if key.referenced_columns.is_empty() {
                    referenced.primary_key().unwrap_or_default()
                } else {
                    &key.referenced_columns
                };
                relations.push(Relation {
                    name,
                    source,
                    source_columns: positions(table, &key.columns),
                    target,
                    target_columns: positions(referenced, target_columns),
                });
            }
        }

        undrawn.extend(model.enums.iter().map(|e| Undrawn {
            schema: e.name.schema.clone(),
            name: e.name.name.clone(),
            kind: UndrawnKind::Enum,
        }));
        let with_tables: HashSet<&str> = model
            .tables
            .iter()
            .map(|t| t.name.schema.as_str())
            .collect();
        for object in &model.opaque {
            // A schema is seen in the names of its tables.
            let is_schema = object.kind == OpaqueKind::Schema;
            if is_schema && with_tables.contains(object.name.name.as_str()) {
                continue;
            }
            undrawn.push(Undrawn {
                schema: object.name.schema.clone(),
                name: object.name.name.clone(),
                kind: UndrawnKind::Object(object.kind.clone()),
            });
        }

        let keys = model.tables.iter().map(|t| key_of(&t.id, t));
        let graph = DiagramGraph {
            tables: model
                .tables
                .iter()
                .map(|t| table(model.engine, t))
                .collect(),
            relations,
        };
        Self::new(keys.collect(), graph, undrawn)
    }

    fn new(keys: Vec<TableKey>, graph: DiagramGraph, undrawn: Vec<Undrawn>) -> Self {
        let mut schemas = BTreeMap::new();
        for key in &keys {
            *schemas.entry(key.schema.clone()).or_insert(0) += 1;
        }
        Self {
            graph,
            keys,
            schemas: schemas.into_iter().collect(),
            undrawn,
        }
    }
}

fn key_of(id: &ObjectId, table: &ModelTable) -> TableKey {
    TableKey {
        id: id.as_str().to_string(),
        schema: table.name.schema.clone(),
        name: table.name.name.clone(),
    }
}

fn positions(table: &ModelTable, columns: &[String]) -> Vec<usize> {
    let find = |name: &String| table.columns.iter().position(|c| c.name == *name);
    // A column that is not there still counts, so that the rest of the key stays paired.
    let positions = columns.iter().map(|name| find(name).unwrap_or(usize::MAX));
    positions.collect()
}

fn table(engine: EngineKind, table: &ModelTable) -> Table {
    let primary_key = table.primary_key().unwrap_or_default();
    let unique: HashSet<&str> = unique_columns(table).collect();
    let foreign: HashSet<&str> = table
        .foreign_keys()
        .flat_map(|(_, key)| &key.columns)
        .map(String::as_str)
        .collect();
    let columns = table.columns.iter().map(|column| {
        let primary = primary_key.contains(&column.name);
        // SQLite does accept NULL in a primary key, except in these cases.
        let key_refuses_null = engine != EngineKind::Sqlite
            || table.options.contains(&TableOption::WithoutRowid)
            || (primary_key.len() == 1
                && column.column_type.native.eq_ignore_ascii_case("integer"));
        Column {
            name: column.name.clone(),
            data_type: column.column_type.native.clone(),
            primary_key: primary,
            foreign_key: foreign.contains(column.name.as_str()),
            nullable: column.nullable && !(primary && key_refuses_null),
            unique: unique.contains(column.name.as_str()),
        }
    });
    Table {
        schema: table.name.schema.clone(),
        name: table.name.name.clone(),
        columns: columns.collect(),
    }
}

/// Columns that are unique by themselves, because of a constraint or of an index.
fn unique_columns(table: &ModelTable) -> impl Iterator<Item = &str> {
    let constraints = table.constraints.iter().filter_map(|c| match &c.kind {
        ConstraintKind::Unique { columns } if columns.len() == 1 => Some(columns[0].as_str()),
        _ => None,
    });
    let indexes = table.indexes.iter().filter_map(|index| {
        match (index.unique, &index.predicate, index.parts.as_slice()) {
            (true, None, [part]) => match &part.key {
                IndexKey::Column(name) => Some(name.as_str()),
                _ => None,
            },
            _ => None,
        }
    });
    constraints.chain(indexes)
}

#[cfg(test)]
#[path = "source_tests.rs"]
mod tests;
