use dbcraft_core::domain::schema::{OpaqueObject, SchemaModel};
use dbcraft_core::AgentAccess;
use serde::Deserialize;
use serde_json::{json, Value};

use super::job::Job;
use super::schema_json::{enum_json, name_json, opaque_json, table_json};
use crate::gate::CallError;
use crate::reply::{safe_json, Reply};

const DEFAULT_LIMIT: usize = 50;
const MAX_LIMIT: usize = 200;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Arguments {
    connection: String,
    filter: Option<String>,
    #[serde(default)]
    detail: Detail,
    #[serde(default)]
    include_definitions: bool,
    #[serde(default)]
    offset: usize,
    limit: Option<usize>,
}

#[derive(Deserialize, Default, Clone, Copy, PartialEq)]
#[serde(rename_all = "lowercase")]
enum Detail {
    Names,
    #[default]
    Full,
}

pub(super) async fn describe(job: &mut Job<'_>, arguments: Arguments) -> Result<Reply, CallError> {
    let max_bytes = job.limits().max_response_bytes;
    let granted = job
        .authorize(&arguments.connection, AgentAccess::Schema)
        .await?;
    let model = job.read_schema(&granted).await?;
    Ok(page(&model, &arguments, max_bytes))
}

fn page(model: &SchemaModel, arguments: &Arguments, max_bytes: usize) -> Reply {
    let filter = arguments.filter.as_deref().unwrap_or_default().trim();
    let filter = filter.to_lowercase();
    let mut objects = objects(model, arguments);
    objects.retain(|object| object.key.contains(&filter));
    objects.sort_by(|a, b| a.key.cmp(&b.key));

    let total = objects.len();
    let limit = arguments.limit.unwrap_or(DEFAULT_LIMIT).clamp(1, MAX_LIMIT);
    let mut shown = Vec::new();
    let mut bytes = 0;
    let mut oversized = 0;
    for object in objects.iter().skip(arguments.offset).take(limit) {
        let mut json = (object.describe)();
        let mut size = safe_json(&json).len() + 1;
        if size > max_bytes {
            // Too large even alone: skipping it silently would be worse.
            json = (object.summary)();
            json["too_large"] = json!(true);
            size = safe_json(&json).len() + 1;
            oversized += 1;
        }
        bytes += size;
        if bytes > max_bytes {
            break;
        }
        shown.push(json);
    }

    let next = arguments.offset.saturating_add(shown.len());
    let mut notes = vec![format!("Objetos: {} de {total}.", shown.len())];
    let has_more = next < total && !shown.is_empty();
    if has_more {
        notes.push(format!(
            "HAY MÁS: sigue con offset={next}, o usa «filter» o detail=\"names\"."
        ));
    }
    if oversized > 0 {
        notes.push(format!(
            "Objetos demasiado grandes, de los que solo se da el nombre: {oversized}."
        ));
    }
    let mut data = json!({
        "engine": model.engine.display_name(),
        "total": total,
        "objects": shown,
    });
    if has_more {
        data["next_offset"] = json!(next);
    }
    Reply {
        notes,
        data: Some(data),
        rows: None,
        truncated: has_more || oversized > 0,
        ..Reply::default()
    }
}

/// Described only when it is its turn: a database may have thousands.
struct Object<'a> {
    key: String,
    summary: Box<dyn Fn() -> Value + 'a>,
    describe: Box<dyn Fn() -> Value + 'a>,
}

fn objects<'a>(model: &'a SchemaModel, arguments: &'a Arguments) -> Vec<Object<'a>> {
    let full = arguments.detail == Detail::Full;
    let definitions = full && arguments.include_definitions;
    let tables = model.tables.iter().map(|table| Object {
        key: table.name.to_string().to_lowercase(),
        summary: Box::new(|| name_json("table", &table.name)),
        describe: Box::new(move || {
            if full {
                table_json(table)
            } else {
                name_json("table", &table.name)
            }
        }),
    });
    let enums = model.enums.iter().map(|item| Object {
        key: item.name.to_string().to_lowercase(),
        summary: Box::new(|| name_json("enum", &item.name)),
        describe: Box::new(move || {
            if full {
                enum_json(item)
            } else {
                name_json("enum", &item.name)
            }
        }),
    });
    let opaque = model.opaque.iter().map(|object: &OpaqueObject| Object {
        key: object.name.to_string().to_lowercase(),
        summary: Box::new(|| opaque_json(object, false)),
        describe: Box::new(move || opaque_json(object, definitions)),
    });
    tables.chain(enums).chain(opaque).collect()
}

#[cfg(test)]
mod tests {
    use dbcraft_core::domain::schema::{ObjectId, QualifiedName, Table};
    use dbcraft_core::EngineKind;

    use super::*;

    fn model(tables: usize) -> SchemaModel {
        let mut model = SchemaModel::empty(EngineKind::Postgres);
        model.tables = (0..tables)
            .rev()
            .map(|i| Table {
                id: ObjectId::generate(),
                name: QualifiedName::new("Ventas", format!("t{i:03}")),
                columns: Vec::new(),
                constraints: Vec::new(),
                indexes: Vec::new(),
                options: Vec::new(),
                comment: (i == 7).then(|| "x".repeat(5_000)),
            })
            .collect();
        model
    }

    fn arguments(json: Value) -> Arguments {
        let mut json = json;
        json["connection"] = json!("x");
        serde_json::from_value(json).unwrap()
    }

    #[test]
    fn pages_cover_everything_once_whatever_the_limit() {
        let model = model(120);
        for (limit, max_bytes) in [(50, 64_000), (200, 1_000)] {
            let mut names = Vec::new();
            let mut offset = 0;
            loop {
                let arguments = arguments(json!({ "limit": limit, "offset": offset }));
                let data = page(&model, &arguments, max_bytes).data.unwrap();
                assert!(safe_json(&data).len() < max_bytes + 200);
                for object in data["objects"].as_array().unwrap() {
                    names.push(object["name"].as_str().unwrap().to_string());
                }
                match data["next_offset"].as_u64() {
                    Some(next) => offset = next,
                    None => break,
                }
            }
            let expected: Vec<_> = (0..120).map(|i| format!("t{i:03}")).collect();
            assert_eq!(names, expected);
        }
    }

    #[test]
    fn filters_by_the_qualified_name() {
        let model = model(120);
        let found = |filter: &str| {
            let arguments = arguments(json!({ "filter": filter, "detail": "names" }));
            page(&model, &arguments, 64_000).data.unwrap()["total"].clone()
        };
        assert_eq!(found("VENTAS.t01"), 10);
        assert_eq!(found("nada"), 0);
        let beyond = page(&model, &arguments(json!({ "offset": 500 })), 64_000);
        assert!(!beyond.truncated);
    }
}
