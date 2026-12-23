use dbcraft_core::domain::schema::{
    Column, ConstraintKind, EnumType, Index, IndexKey, OpaqueKind, OpaqueObject, QualifiedName,
    Table,
};
use dbcraft_core::redact_sql_secrets;
use serde_json::{json, Map, Value};

use crate::reply::clip;

const MAX_DEFINITION_BYTES: usize = 8 * 1024;

pub(super) fn name_json(kind: &str, name: &QualifiedName) -> Value {
    let mut json = json!({ "kind": kind, "name": name.name });
    if !name.schema.is_empty() {
        json["schema"] = json!(name.schema);
    }
    json
}

/// What is absent or usual is left out, to spend as little of the agent's context as possible.
pub(super) fn table_json(table: &Table) -> Value {
    let mut json = name_json("table", &table.name);
    json["columns"] = table.columns.iter().map(column_json).collect();
    if let Some(key) = table.primary_key() {
        json["primary_key"] = json!(key);
    }
    let foreign_keys: Vec<_> = table
        .foreign_keys()
        .map(|(_, fk)| {
            json!({
                "columns": fk.columns,
                "references": fk.referenced_table.to_string(),
                "referenced_columns": fk.referenced_columns,
                "on_delete": fk.on_delete.sql(),
            })
        })
        .collect();
    let mut unique = Vec::new();
    let mut checks = Vec::new();
    for constraint in &table.constraints {
        match &constraint.kind {
            ConstraintKind::Unique { columns } => unique.push(json!(columns)),
            ConstraintKind::Check { expression } => checks.push(json!(expression)),
            ConstraintKind::PrimaryKey { .. } | ConstraintKind::ForeignKey(_) => {}
        }
    }
    let indexes: Vec<_> = table.indexes.iter().map(index_json).collect();
    for (key, items) in [
        ("foreign_keys", foreign_keys),
        ("unique", unique),
        ("checks", checks),
        ("indexes", indexes),
    ] {
        if !items.is_empty() {
            json[key] = Value::Array(items);
        }
    }
    if let Some(comment) = &table.comment {
        json["comment"] = json!(comment);
    }
    json
}

fn column_json(column: &Column) -> Value {
    let mut json = Map::new();
    json.insert("name".into(), json!(column.name));
    json.insert("type".into(), json!(column.column_type.native));
    if !column.nullable {
        json.insert("not_null".into(), json!(true));
    }
    if let Some(default) = &column.default {
        json.insert("default".into(), json!(redact_sql_secrets(default)));
    }
    if column.identity.is_some() {
        json.insert("auto_increment".into(), json!(true));
    }
    if let Some(generated) = &column.generated {
        json.insert("generated_as".into(), json!(generated.expression));
    }
    if let Some(comment) = &column.comment {
        json.insert("comment".into(), json!(comment));
    }
    Value::Object(json)
}

fn index_json(index: &Index) -> Value {
    let keys: Vec<_> = index
        .parts
        .iter()
        .map(|part| match &part.key {
            IndexKey::Column(text) | IndexKey::Expression(text) => text,
        })
        .collect();
    let mut json = json!({ "name": index.name, "keys": keys });
    if index.unique {
        json["unique"] = json!(true);
    }
    if let Some(predicate) = &index.predicate {
        json["where"] = json!(predicate);
    }
    if let Some(method) = &index.method {
        json["method"] = json!(method);
    }
    json
}

pub(super) fn enum_json(item: &EnumType) -> Value {
    let mut json = name_json("enum", &item.name);
    json["values"] = json!(item.values);
    json
}

/// Definitions are SQL written by someone and may carry the credentials of another server.
pub(super) fn opaque_json(object: &OpaqueObject, with_definition: bool) -> Value {
    let kind = match &object.kind {
        OpaqueKind::Other(name) => name.clone(),
        kind => snake_case(&format!("{kind:?}")),
    };
    let mut json = name_json(&kind, &object.name);
    if let Some(parent) = &object.parent {
        json["parent"] = json!(parent.to_string());
    }
    if let Some(definition) = object.definition.as_ref().filter(|_| with_definition) {
        let definition = redact_sql_secrets(definition);
        json["definition"] = json!(clip(&definition, MAX_DEFINITION_BYTES));
        if definition.len() > MAX_DEFINITION_BYTES {
            json["definition_cut"] = json!(true);
        }
    }
    json
}

fn snake_case(name: &str) -> String {
    let mut out = String::new();
    for c in name.chars() {
        if c.is_ascii_uppercase() && !out.is_empty() {
            out.push('_');
        }
        out.push(c.to_ascii_lowercase());
    }
    out
}

#[cfg(test)]
mod tests {
    use dbcraft_core::domain::schema::ObjectId;

    use super::*;

    #[test]
    fn definitions_are_optional_and_never_carry_credentials() {
        let object = OpaqueObject {
            id: ObjectId::generate(),
            kind: OpaqueKind::MaterializedView,
            name: QualifiedName::new("public", "v"),
            parent: None,
            definition: Some("SELECT dblink('host=x password=s3cr3t', 'SELECT 1')".to_string()),
        };
        let json = opaque_json(&object, true);
        assert_eq!(json["kind"], "materialized_view");
        assert!(json["definition"].is_string());
        assert!(!json.to_string().contains("s3cr3t"));
        assert_eq!(opaque_json(&object, false).get("definition"), None);
    }
}
