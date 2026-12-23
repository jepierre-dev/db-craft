use dbcraft_core::domain::schema::{
    DestructiveChange, EnumType, ObjectId, QualifiedName, SchemaModel,
};
use dbcraft_core::services::sql_literal::{quote_identifier, sql_literal};
use dbcraft_core::DbValue;
use dbcraft_schema::mentions_type;

/// How to know what a loss amounts to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LossCount {
    pub object: ObjectId,
    /// Returns a single number. `None` if there is no way to ask.
    pub sql: Option<String>,
    pub unit: LossUnit,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LossUnit {
    Rows,
    Values,
    /// Rows with one of the values that an enum no longer has.
    Uses,
}

impl LossUnit {
    /// In Spanish, with the number already written.
    pub fn describe(self, count: i64) -> String {
        let text = match (self, count) {
            (Self::Rows, 1) => "fila",
            (Self::Rows, _) => "filas",
            (Self::Values, 1) => "valor no nulo",
            (Self::Values, _) => "valores no nulos",
            (Self::Uses, 1) => "fila que lo usa",
            (Self::Uses, _) => "filas que lo usan",
        };
        format!("{} {text}", grouped(count))
    }
}

/// `1120` is written `1.120`.
fn grouped(count: i64) -> String {
    let digits = count.unsigned_abs().to_string();
    let mut text = if count < 0 {
        "-".to_string()
    } else {
        String::new()
    };
    for (i, digit) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            text.push('.');
        }
        text.push(digit);
    }
    text
}

/// One per loss, in the same order and in the terms of the database as it is now.
pub fn loss_counts(
    base: &SchemaModel,
    design: &SchemaModel,
    losses: &[DestructiveChange],
) -> Vec<LossCount> {
    let count = |loss: &DestructiveChange| {
        let (sql, unit) = question(base, design, &loss.object);
        LossCount {
            object: loss.object.clone(),
            sql,
            unit,
        }
    };
    losses.iter().map(count).collect()
}

fn question(
    base: &SchemaModel,
    design: &SchemaModel,
    object: &ObjectId,
) -> (Option<String>, LossUnit) {
    for table in &base.tables {
        let name = qualified(&table.name);
        if &table.id == object {
            return (Some(format!("SELECT count(*) FROM {name}")), LossUnit::Rows);
        }
        if let Some(column) = table.columns.iter().find(|c| &c.id == object) {
            let column = quote_identifier(&column.name, '"');
            let sql = format!("SELECT count({column}) FROM {name}");
            return (Some(sql), LossUnit::Values);
        }
    }
    let find = |model: &'_ SchemaModel| model.enums.iter().find(|e| &e.id == object).cloned();
    match (find(base), find(design)) {
        (Some(old), Some(new)) => (enum_uses(base, &old, &new), LossUnit::Uses),
        // Something kept as text: only its engine knows what it holds.
        _ => (None, LossUnit::Rows),
    }
}

fn enum_uses(base: &SchemaModel, old: &EnumType, new: &EnumType) -> Option<String> {
    let gone = old.values.iter().filter(|v| !new.values.contains(v));
    let gone: Vec<String> = gone
        .map(|v| sql_literal(&DbValue::Text(v.clone()), base.engine))
        .collect();
    let gone = gone.join(", ");
    let mut parts = Vec::new();
    for table in &base.tables {
        for column in &table.columns {
            let native = &column.column_type.native;
            if !mentions_type(native, &old.name) {
                continue;
            }
            if native.trim_end().ends_with(']') {
                return None;
            }
            let column = quote_identifier(&column.name, '"');
            let table = qualified(&table.name);
            parts.push(format!(
                "(SELECT count(*) FROM {table} WHERE {column}::text IN ({gone}))"
            ));
        }
    }
    let sum = if parts.is_empty() {
        "0".to_string()
    } else {
        parts.join(" + ")
    };
    Some(format!("SELECT {sum}"))
}

fn qualified(name: &QualifiedName) -> String {
    let own = quote_identifier(&name.name, '"');
    match name.schema.is_empty() {
        true => own,
        false => format!("{}.{own}", quote_identifier(&name.schema, '"')),
    }
}
