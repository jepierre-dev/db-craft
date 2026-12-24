use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use dbcraft_core::domain::schema::{OpaqueKind, QualifiedName, SchemaModel};
use dbcraft_core::EngineKind;

use super::{relation_kind, ColumnName, Function, Place, Relation, SchemaIndex};

impl SchemaIndex {
    pub fn build(model: Arc<SchemaModel>) -> Self {
        let schemas = schemas(&model);
        let schema_of = |name: &QualifiedName| {
            let found = schemas.iter().position(|s| *s == name.schema);
            found.unwrap_or_default() as u32
        };
        let tables = model.tables.iter().enumerate().map(|(i, t)| Relation {
            place: Place::Table(i as u32),
            schema: schema_of(&t.name),
            is_repeated: false,
        });
        let others = model.opaque.iter().enumerate();
        let others = others.filter(|(_, o)| relation_kind(&o.kind).is_some());
        let others = others.map(|(i, o)| Relation {
            place: Place::Opaque(i as u32),
            schema: schema_of(&o.name),
            is_repeated: false,
        });
        let relations: Vec<_> = tables.chain(others).collect();
        let functions = functions(&model, schema_of);
        let mut index = Self {
            schemas,
            by_name: (0..relations.len() as u32).collect(),
            relations,
            names: String::new(),
            name_ends: Vec::new(),
            functions,
            links: Vec::new(),
            column_names: column_names(&model),
            model,
        };
        let mut by_name = std::mem::take(&mut index.by_name);
        by_name.sort_by(|&a, &b| {
            let order = index.order(&index.name(a).name, &index.name(b).name);
            let schema = |i: u32| index.relations[i as usize].schema;
            order.then(schema(a).cmp(&schema(b))).then(a.cmp(&b))
        });
        index.by_name = by_name;
        for &relation in &index.by_name {
            index.names += &match index.relations[relation as usize].place {
                Place::Table(i) => &index.model.tables[i as usize].name,
                Place::Opaque(i) => &index.model.opaque[i as usize].name,
            }
            .name;
            index.name_ends.push(index.names.len() as u32);
        }
        index.names.shrink_to_fit();
        index.name_ends.shrink_to_fit();
        for i in 0..index.relations.len() {
            let same = index.named(&index.name(i as u32).name).len();
            index.relations[i].is_repeated = same > 1;
        }
        index.links = index.read_links();
        index
    }
}

fn schemas(model: &SchemaModel) -> Vec<String> {
    let mut found = Vec::new();
    let mut seen = BTreeSet::new();
    let main = (model.engine == EngineKind::Sqlite).then_some("main");
    let own = model.opaque.iter().filter(|o| o.kind == OpaqueKind::Schema);
    let own = own.map(|o| o.name.name.as_str());
    let tables = model.tables.iter().map(|t| &t.name);
    let enums = model.enums.iter().map(|e| &e.name);
    let opaque = model.opaque.iter().map(|o| &o.name);
    let used = tables
        .chain(enums)
        .chain(opaque)
        .map(|name| name.schema.as_str());
    for name in main.into_iter().chain(used).chain(own) {
        if !name.is_empty() && seen.insert(name) {
            found.push(name.to_string());
        }
    }
    found
}

fn functions(model: &SchemaModel, schema_of: impl Fn(&QualifiedName) -> u32) -> Vec<Function> {
    let mut found: BTreeMap<(u32, &str), Function> = BTreeMap::new();
    for object in &model.opaque {
        if !matches!(object.kind, OpaqueKind::Function | OpaqueKind::Aggregate) {
            continue;
        }
        let sql = object.definition.as_deref().unwrap_or_default();
        let returns = sql.split_once("\n RETURNS ").map_or("", |(_, rest)| rest);
        let returns = returns.lines().next().unwrap_or_default();
        if matches!(returns, "trigger" | "event_trigger") {
            continue;
        }
        let full = object.name.name.as_str();
        let (name, arguments) = full.split_once('(').unwrap_or((full, ")"));
        let schema = schema_of(&object.name);
        let entry = found.entry((schema, name)).or_insert_with(|| Function {
            name: name.to_string(),
            arguments: arguments.trim_end_matches(')').to_string(),
            returns: returns.to_string(),
            schema,
            is_procedure: sql.starts_with("CREATE OR REPLACE PROCEDURE"),
            versions: 0,
        });
        entry.versions += 1;
    }
    found.into_values().collect()
}

fn column_names(model: &SchemaModel) -> Vec<ColumnName> {
    let tables = model.tables.iter().enumerate();
    let mut all: Vec<_> = tables
        .flat_map(|(i, t)| (0..t.columns.len()).map(move |j| (i as u32, j as u32)))
        .collect();
    let name = |&(i, j): &(u32, u32)| model.tables[i as usize].columns[j as usize].name.as_str();
    all.sort_by(|a, b| name(a).cmp(name(b)).then(a.cmp(b)));
    let groups = all.chunk_by(|a, b| name(a) == name(b));
    let names = groups.map(|group| ColumnName {
        table: group[0].0,
        column: group[0].1,
        tables: group.len() as u32,
    });
    let mut names: Vec<_> = names.collect();
    names.shrink_to_fit();
    names
}
