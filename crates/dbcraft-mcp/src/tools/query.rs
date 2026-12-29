use std::time::Duration;

use dbcraft_core::{AgentAccess, DbValue, GuardedAction, GuardedRows, ReadLimits, Truncation};
use serde::Deserialize;
use serde_json::{json, Value};

use super::job::Job;
use crate::gate::CallError;
use crate::reply::{safe_json, Reply};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Arguments {
    connection: String,
    sql: String,
    max_rows: Option<usize>,
    timeout_seconds: Option<u64>,
}

pub(super) async fn run(
    job: &mut Job<'_>,
    arguments: Arguments,
    action: GuardedAction,
) -> Result<Reply, CallError> {
    let limits = *job.limits();
    if arguments.sql.len() > limits.max_sql_bytes {
        return Err(CallError::Invalid("El SQL es demasiado largo.".to_string()));
    }
    let time = arguments.timeout_seconds.map(Duration::from_secs);
    let time = time.unwrap_or(limits.default_timeout);
    let rows = match action {
        GuardedAction::Rows => arguments.max_rows.unwrap_or(limits.default_rows),
        GuardedAction::Plan => limits.max_rows,
    };
    let read_limits = ReadLimits {
        max_rows: rows.clamp(1, limits.max_rows),
        max_result_bytes: limits.max_response_bytes,
        max_cell_bytes: limits.max_cell_bytes,
        timeout: time.clamp(Duration::from_secs(1), limits.max_timeout),
    };
    let granted = job
        .authorize(&arguments.connection, AgentAccess::Read)
        .await?;
    let result = job
        .read_rows(&granted, arguments.sql, action, read_limits)
        .await?;
    match action {
        GuardedAction::Rows => rows_reply(result, limits.max_response_bytes),
        GuardedAction::Plan => Ok(plan_reply(result, limits.max_response_bytes)),
    }
}

/// The driver already bounded the data, but as JSON it takes more room.
fn rows_reply(result: GuardedRows, max_bytes: usize) -> Result<Reply, CallError> {
    let columns: Vec<_> = result
        .columns
        .iter()
        .map(|(name, kind)| json!({ "name": name, "type": kind }))
        .collect();
    let columns = json!(columns);
    let mut bytes = safe_json(&columns).len();
    if bytes > max_bytes {
        let message = "La consulta devuelve demasiadas columnas: elige las necesarias.";
        return Err(CallError::Invalid(message.to_string()));
    }

    let mut truncated = result.truncated;
    let mut rows = Vec::new();
    for row in &result.rows {
        let row: Value = row.iter().map(to_json).collect();
        bytes += safe_json(&row).len() + 1;
        if bytes > max_bytes {
            truncated = Some(Truncation::Bytes);
            break;
        }
        rows.push(row);
    }
    let cut_cells: Vec<_> = result
        .cut_cells
        .iter()
        .filter(|(row, _)| *row < rows.len())
        .map(|(row, column)| json!([row, column]))
        .collect();

    let count = rows.len();
    let mut notes = vec![format!("Filas devueltas: {count}.")];
    match truncated {
        Some(Truncation::Rows) => notes.push(format!(
            "RESULTADO RECORTADO: hay más filas; solo se devuelven las {count} primeras."
        )),
        Some(Truncation::Bytes) => notes.push(format!(
            "RESULTADO RECORTADO: hay más filas, pero solo caben las {count} primeras. Pide menos \
             columnas o valores más cortos."
        )),
        None => {}
    }
    if !cut_cells.is_empty() {
        notes.push(format!(
            "VALORES RECORTADOS: {}. «cut_cells» indica su fila y columna, desde 0.",
            cut_cells.len()
        ));
    }
    notes.extend(result.notices);
    let is_cut = truncated.is_some() || !cut_cells.is_empty();
    let mut data = json!({ "columns": columns, "rows": rows });
    if !cut_cells.is_empty() {
        data["cut_cells"] = json!(cut_cells);
    }
    Ok(Reply {
        notes,
        data: Some(data),
        rows: Some(count as u64),
        truncated: is_cut,
        ..Reply::default()
    })
}

fn plan_reply(result: GuardedRows, max_bytes: usize) -> Reply {
    let mut truncated = result.truncated.is_some() || !result.cut_cells.is_empty();
    let mut bytes = 0;
    let mut steps = Vec::new();
    for row in &result.rows {
        // PostgreSQL gives one text; SQLite, identifiers followed by the text.
        let step = match row.as_slice() {
            [DbValue::Int(id), DbValue::Int(parent), _, detail] => {
                json!({ "id": id, "parent": parent, "detail": to_json(detail) })
            }
            [line] => to_json(line),
            other => other.iter().map(to_json).collect(),
        };
        bytes += safe_json(&step).len() + 1;
        if bytes > max_bytes {
            truncated = true;
            break;
        }
        steps.push(step);
    }
    let mut notes = vec!["Plan estimado: la consulta no se ha ejecutado.".to_string()];
    if truncated {
        notes.push("RESULTADO RECORTADO: el plan es más largo.".to_string());
    }
    notes.extend(result.notices);
    Reply {
        notes,
        data: Some(json!({ "plan": steps })),
        rows: None,
        truncated,
        ..Reply::default()
    }
}

/// Decimals stay as text because JSON readers would round them.
fn to_json(value: &DbValue) -> Value {
    match value {
        DbValue::Null => Value::Null,
        DbValue::Bool(b) => json!(b),
        DbValue::Int(n) => json!(n),
        // JSON has no infinities.
        DbValue::Float(n) if !n.is_finite() => json!(n.to_string()),
        DbValue::Float(n) => json!(n),
        DbValue::Bytes(bytes) => {
            let hex: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
            json!(format!("0x{hex}"))
        }
        DbValue::Array(items) => items.iter().map(to_json).collect(),
        DbValue::Decimal(text)
        | DbValue::Text(text)
        | DbValue::Json(text)
        | DbValue::Uuid(text)
        | DbValue::DateTime(text) => json!(text),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_answer_is_bounded_once_escaped_and_says_so() {
        let rows = GuardedRows {
            columns: vec![("a".into(), "text".into())],
            rows: vec![vec![DbValue::Text("\u{1}".repeat(100))]; 10],
            cut_cells: vec![(0, 0), (9, 0)],
            ..GuardedRows::default()
        };
        let reply = rows_reply(rows, 2_000).unwrap();
        assert_eq!(reply.rows, Some(3));
        assert!(reply.truncated && reply.notes[1].starts_with("RESULTADO RECORTADO"));
        let data = reply.data.unwrap();
        assert!(safe_json(&data).len() < 2_100);
        assert_eq!(data["cut_cells"], json!([[0, 0]]));
    }

    #[test]
    fn values_are_exact() {
        for (value, expected) in [
            (DbValue::Decimal("1.10".into()), json!("1.10")),
            (DbValue::Int(i64::MAX), json!(i64::MAX)),
            (DbValue::Float(f64::INFINITY), json!("inf")),
            (DbValue::Bytes(vec![0, 255]), json!("0x00ff")),
            (DbValue::Null, Value::Null),
        ] {
            assert_eq!(to_json(&value), expected);
        }
    }
}
