use std::collections::HashSet;

use dbcraft_core::domain::schema::SchemaModel;
use dbcraft_core::AgentAccess;
use dbcraft_diagram::{to_mermaid, DiagramGraph};
use dbcraft_schema_diagram::{only_keys, DiagramSource, UndrawnKind};
use serde::Deserialize;
use serde_json::json;

use super::job::Job;
use crate::gate::CallError;
use crate::reply::{safe_json, Reply};

const DEFAULT_TABLES: usize = 40;
const MAX_TABLES: usize = 150;
const MAX_LEVELS: usize = 5;
/// Names of tables left out. The rest are only counted.
const MAX_LISTED: usize = 50;
/// For everything in the answer that is not the diagram.
const REST_BYTES: usize = 8 * 1024;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Arguments {
    connection: String,
    schema: Option<String>,
    table: Option<String>,
    levels: Option<usize>,
    #[serde(default)]
    columns: Columns,
    max_tables: Option<usize>,
}

#[derive(Deserialize, Default, Clone, Copy, PartialEq)]
#[serde(rename_all = "lowercase")]
enum Columns {
    #[default]
    Keys,
    All,
}

pub(super) async fn draw(job: &mut Job<'_>, arguments: Arguments) -> Result<Reply, CallError> {
    let max_bytes = job.limits().max_response_bytes;
    let granted = job
        .authorize(&arguments.connection, AgentAccess::Schema)
        .await?;
    let model = job.read_schema(&granted).await?;
    diagram(model, &arguments, max_bytes)
}

fn diagram(model: SchemaModel, asked: &Arguments, max_bytes: usize) -> Result<Reply, CallError> {
    let DiagramSource {
        mut graph, undrawn, ..
    } = DiagramSource::from_model(model);
    let relations = undrawn.iter().filter(|u| u.kind == UndrawnKind::Relation);
    let unknown_targets = relations.count();
    if asked.columns == Columns::Keys {
        only_keys(&mut graph);
    }
    let wanted = choose(&graph, asked)?;
    let max_tables = asked.max_tables.unwrap_or(DEFAULT_TABLES);
    let mut drawn = &wanted[..wanted.len().min(max_tables.clamp(1, MAX_TABLES))];
    let budget = max_bytes.saturating_sub(REST_BYTES);
    let (text, part) = loop {
        let part = graph.subset(drawn);
        let text = to_mermaid(&part);
        let size = safe_json(&json!(text)).len();
        if size <= budget || drawn.is_empty() {
            break (text, part);
        }
        // The least relevant ones are at the end. It gets there in a few steps.
        let fitting = drawn.len() * budget / size;
        drawn = &drawn[..fitting.min(drawn.len() - 1)];
    };
    if drawn.is_empty() && !wanted.is_empty() {
        return Err(CallError::Invalid(
            "El diagrama no cabe ni con una sola tabla: usa columns=\"keys\" o describe_schema."
                .to_string(),
        ));
    }

    let left_out = &wanted[drawn.len()..];
    let inside: HashSet<usize> = drawn.iter().copied().collect();
    // Relations with only one end in the drawing.
    let cut = graph.relations.iter().filter(|r| graph.is_valid(r));
    let cut = cut.filter(|r| inside.contains(&r.source) != inside.contains(&r.target));
    let cut = cut.count();

    let mut notes = vec![format!(
        "Diagrama con {} tablas y {} relaciones.",
        part.tables.len(),
        part.relations.len()
    )];
    if !left_out.is_empty() {
        notes.push(format!(
            "DIAGRAMA RECORTADO: quedan fuera {} tablas de las pedidas. Usa «schema» o «table» \
             para dibujar otra parte.",
            left_out.len()
        ));
    }
    let beyond = graph.tables.len() - wanted.len();
    if beyond > 0 {
        notes.push(format!(
            "Tablas de la base que no entran en lo pedido: {beyond}."
        ));
    }
    if cut > 0 {
        notes.push(format!(
            "Relaciones con tablas que no están en el dibujo: {cut}."
        ));
    }
    if unknown_targets > 0 {
        notes.push(format!(
            "Claves foráneas de la base hacia tablas que no se conocen: {unknown_targets}."
        ));
    }
    let others = undrawn.len() - unknown_targets;
    if others > 0 {
        notes.push(format!(
            "No se dibujan vistas, enumerados, funciones ni otros objetos: hay {others} en la \
             base. describe_schema los muestra."
        ));
    }
    if asked.columns == Columns::Keys {
        notes.push("Solo se dibujan las columnas de las claves.".to_string());
    }

    let mut bytes = 0;
    let names = left_out.iter().take(MAX_LISTED);
    let names = names.map(|&i| json!(graph.tables[i].qualified_name()));
    let names = names.take_while(|name| {
        bytes += safe_json(name).len() + 1;
        bytes < REST_BYTES - 512
    });
    let names: Vec<_> = names.collect();
    Ok(Reply {
        notes,
        data: Some(json!({
            "mermaid": text,
            "left_out": {
                "tables": left_out.len(),
                "first_names": names,
                "relations": cut,
            },
        })),
        rows: None,
        truncated: !left_out.is_empty(),
        ..Reply::default()
    })
}

/// The tables asked for, the most relevant first.
fn choose(graph: &DiagramGraph, asked: &Arguments) -> Result<Vec<usize>, CallError> {
    let invalid = |text: &str| Err(CallError::Invalid(text.to_string()));
    let in_schema = |i: &usize| match &asked.schema {
        Some(schema) => graph.tables[*i].schema == *schema,
        None => true,
    };
    let mut tables: Vec<usize> = (0..graph.tables.len()).filter(in_schema).collect();
    if tables.is_empty() && asked.schema.is_some() {
        return invalid("No hay tablas en ese esquema.");
    }
    let Some(name) = &asked.table else {
        tables.sort_by_key(|&i| graph.tables[i].qualified_name());
        return Ok(tables);
    };

    let named = |i: &&usize| {
        let table = &graph.tables[**i];
        table.name == *name || table.qualified_name() == *name
    };
    let center = match tables.iter().filter(named).collect::<Vec<_>>()[..] {
        [] => return invalid("No existe esa tabla."),
        [&one] => one,
        _ => return invalid("Hay varias tablas con ese nombre: usa «esquema.tabla»."),
    };
    let mut chosen = vec![center];
    let mut seen = HashSet::from([center]);
    for level in 1..=asked.levels.unwrap_or(1).min(MAX_LEVELS) {
        let near = graph.around(center, level).into_iter();
        chosen.extend(near.filter(in_schema).filter(|&i| seen.insert(i)));
    }
    Ok(chosen)
}

#[cfg(test)]
#[path = "diagram_tests.rs"]
mod tests;
