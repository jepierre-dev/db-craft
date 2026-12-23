use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;

use dbcraft_core::domain::schema::{
    ConstraintKind, IndexKey, ObjectId, OpaqueKind, SchemaModel, Table as ModelTable, TableOption,
};
use dbcraft_core::EngineKind;
use dbcraft_design::{Design, Status};
use dbcraft_diagram::{Column, DiagramGraph, Mark, Relation, Table};

/// How to recognize a table later on: by identity and, if that fails, by name.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TableKey {
    pub id: String,
    pub schema: String,
    pub name: String,
}

impl TableKey {
    /// It is not in the database yet, so its identity is not worth remembering.
    pub fn is_new(&self) -> bool {
        self.id.starts_with("g:")
    }

    /// The same table, even if it has been renamed.
    pub fn is_same(&self, other: &Self) -> bool {
        self == other || (!self.id.is_empty() && self.id == other.id)
    }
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

/// What comes back when a database is asked for its diagram.
pub enum DiagramRead {
    /// What was already known of it, and since when. The real answer comes later.
    Kept {
        source: DiagramSource,
        age: Duration,
    },
    /// It is still as the diagram knows it.
    Unchanged,
    Changed(DiagramSource),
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
    /// Where the graph comes from. `None` for the example.
    pub model: Option<Arc<SchemaModel>>,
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

    /// A design with what it adds, changes and removes.
    pub fn from_design(design: &Design) -> Self {
        let mut source = Self::from_model(design.with_removed());
        let Some(model) = &source.model else {
            return source;
        };
        let mark = |id: &ObjectId| match design.status(id) {
            None => Mark::Same,
            Some(Status::New) => Mark::New,
            Some(Status::Changed) => Mark::Changed,
            Some(Status::Removed) => Mark::Removed,
        };
        for (drawn, table) in source.graph.tables.iter_mut().zip(&model.tables) {
            drawn.mark = mark(&table.id);
            for (drawn, column) in drawn.columns.iter_mut().zip(&table.columns) {
                drawn.mark = mark(&column.id);
            }
        }
        // In the same order in which they were drawn.
        let drawn = model.tables.iter().flat_map(|t| {
            let keys = t.foreign_keys();
            keys.filter(|(_, key)| model.tables.iter().any(|o| o.name == key.referenced_table))
                .map(|(constraint, _)| match design.status(&t.id) {
                    Some(Status::Removed) => Mark::Removed,
                    _ => mark(&constraint.id),
                })
        });
        for (relation, mark) in source.graph.relations.iter_mut().zip(drawn) {
            relation.mark = mark;
        }
        source
    }

    pub fn from_model(model: impl Into<Arc<SchemaModel>>) -> Self {
        let model = model.into();
        let mut places: HashMap<_, usize> = HashMap::new();
        for (i, table) in model.tables.iter().enumerate() {
            // While editing, one that is removed may share its name with a new one. It goes last.
            places.entry(&table.name).or_insert(i);
        }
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
                    mark: Mark::Same,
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

        let keys: Vec<TableKey> = model.tables.iter().map(|t| key_of(&t.id, t)).collect();
        let graph = DiagramGraph {
            tables: model
                .tables
                .iter()
                .map(|t| table(model.engine, t))
                .collect(),
            relations,
        };
        Self {
            model: Some(model),
            ..Self::new(keys, graph, undrawn)
        }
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
            model: None,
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
    let find = |name: &String| table.columns.iter().rposition(|c| c.name == *name);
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
            mark: Mark::Same,
        }
    });
    Table {
        schema: table.name.schema.clone(),
        name: table.name.name.clone(),
        columns: columns.collect(),
        mark: Mark::Same,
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
