use std::collections::{HashMap, HashSet};

use dbcraft_core::domain::schema::{ConstraintKind, SchemaModel, Table as ModelTable};
use dbcraft_diagram::{Column, DiagramGraph, Relation, Table};

/// The tables and foreign keys of a database. The second value counts the keys that refer to
/// something that is not a table of the model, which cannot be drawn.
pub(super) fn graph_of(model: &SchemaModel) -> (DiagramGraph, usize) {
    let tables = model.tables.iter().enumerate();
    let places: HashMap<_, usize> = tables.map(|(i, t)| (&t.name, i)).collect();
    let mut relations = Vec::new();
    let mut undrawn = 0;
    for (source, table) in model.tables.iter().enumerate() {
        for (constraint, key) in table.foreign_keys() {
            let Some(&target) = places.get(&key.referenced_table) else {
                undrawn += 1;
                continue;
            };
            let referenced = &model.tables[target];
            // Without a list of columns it refers to the primary key.
            let target_columns = if key.referenced_columns.is_empty() {
                referenced.primary_key().unwrap_or_default()
            } else {
                &key.referenced_columns
            };
            relations.push(Relation {
                name: constraint.name.clone().unwrap_or_default(),
                source,
                source_columns: positions(table, &key.columns),
                target,
                target_columns: positions(referenced, target_columns),
            });
        }
    }
    let graph = DiagramGraph {
        tables: model.tables.iter().map(table_of).collect(),
        relations,
    };
    (graph, undrawn)
}

fn positions(table: &ModelTable, columns: &[String]) -> Vec<usize> {
    let find = |name: &String| table.columns.iter().position(|c| c.name == *name);
    columns.iter().filter_map(find).collect()
}

fn table_of(table: &ModelTable) -> Table {
    let primary = table.primary_key().unwrap_or_default();
    let foreign: HashSet<&String> = table.foreign_keys().flat_map(|(_, k)| &k.columns).collect();
    let is_unique = |name: &String| {
        let mut constraints = table.constraints.iter();
        constraints.any(|c| {
            matches!(&c.kind, ConstraintKind::Unique { columns } if columns.as_slice() == [name.as_str()])
        })
    };
    let columns = table.columns.iter().map(|column| Column {
        name: column.name.clone(),
        data_type: column.column_type.native.clone(),
        primary_key: primary.contains(&column.name),
        foreign_key: foreign.contains(&column.name),
        nullable: column.nullable && !primary.contains(&column.name),
        unique: is_unique(&column.name),
    });
    Table {
        schema: table.name.schema.clone(),
        name: table.name.name.clone(),
        columns: columns.collect(),
    }
}

/// Leaves only the columns of the keys, which are all that the relations need.
pub(super) fn only_keys(graph: &mut DiagramGraph) {
    let mut moved = Vec::new();
    for table in &mut graph.tables {
        let mut places = HashMap::new();
        let mut kept = Vec::new();
        for (old, column) in std::mem::take(&mut table.columns).into_iter().enumerate() {
            if column.primary_key || column.foreign_key || column.unique {
                places.insert(old, kept.len());
                kept.push(column);
            }
        }
        table.columns = kept;
        moved.push(places);
    }
    for relation in &mut graph.relations {
        let find = |table: usize, columns: &[usize]| {
            let places = &moved[table];
            columns
                .iter()
                .filter_map(|c| places.get(c).copied())
                .collect()
        };
        relation.source_columns = find(relation.source, &relation.source_columns);
        relation.target_columns = find(relation.target, &relation.target_columns);
    }
}
