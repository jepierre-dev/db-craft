use crate::domain::{ColumnMeta, DbValue, ResultSet};

/// Supported result export formats.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExportFormat {
    Csv,
    Json,
    SqlInsert,
}

impl ExportFormat {
    pub fn extension(self) -> &'static str {
        match self {
            ExportFormat::Csv => "csv",
            ExportFormat::Json => "json",
            ExportFormat::SqlInsert => "sql",
        }
    }
}

/// Exports a `ResultSet` to RFC 4180 compliant CSV.
pub fn export_csv(rs: &ResultSet) -> String {
    let mut out = String::new();

    for (idx, col) in rs.columns.iter().enumerate() {
        if idx > 0 {
            out.push(',');
        }
        out.push_str(&csv_escape(&col.name));
    }
    out.push('\n');

    for row in &rs.rows {
        for (idx, val) in row.iter().enumerate() {
            if idx > 0 {
                out.push(',');
            }
            if !val.is_null() {
                out.push_str(&csv_escape(&val.display_compact()));
            }
        }
        out.push('\n');
    }

    out
}

/// Exports a `ResultSet` to a pretty-printed JSON array of objects.
pub fn export_json(rs: &ResultSet) -> String {
    let items: Vec<serde_json::Value> = rs
        .rows
        .iter()
        .map(|row| row_to_json_value(&rs.columns, row))
        .collect();
    serde_json::to_string_pretty(&items).unwrap_or_else(|_| "[]".to_string())
}

/// Formats a single row as a JSON object string (for clipboard copy).
pub fn format_row_json(columns: &[ColumnMeta], row: &[DbValue]) -> String {
    let obj = row_to_json_value(columns, row);
    serde_json::to_string_pretty(&obj).unwrap_or_else(|_| "{}".to_string())
}

/// Formats a single row as tab-separated values (pastes cleanly into Excel / Sheets).
pub fn format_row_tsv(row: &[DbValue]) -> String {
    row.iter()
        .map(|v| {
            if v.is_null() {
                String::new()
            } else {
                v.display_compact().replace(['\t', '\n', '\r'], " ")
            }
        })
        .collect::<Vec<_>>()
        .join("\t")
}

/// Exports a `ResultSet` as SQL `INSERT INTO ... VALUES (...);` statements.
pub fn export_sql_inserts(rs: &ResultSet, table_name: &str, quote: char) -> String {
    if rs.columns.is_empty() || rs.rows.is_empty() {
        return String::new();
    }

    let quoted_table = quote_identifier(table_name, quote);
    let quoted_cols = rs
        .columns
        .iter()
        .map(|c| quote_identifier(&c.name, quote))
        .collect::<Vec<_>>()
        .join(", ");

    let mut out = String::new();
    for row in &rs.rows {
        let vals = row
            .iter()
            .map(db_value_to_sql_literal)
            .collect::<Vec<_>>()
            .join(", ");
        out.push_str(&format!(
            "INSERT INTO {quoted_table} ({quoted_cols}) VALUES ({vals});\n"
        ));
    }
    out
}

fn csv_escape(field: &str) -> String {
    if field.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", field.replace('"', "\"\""))
    } else {
        field.to_string()
    }
}

fn quote_identifier(ident: &str, quote: char) -> String {
    let escaped = format!("{quote}{quote}");
    format!("{quote}{}{quote}", ident.replace(quote, &escaped))
}

fn db_value_to_sql_literal(val: &DbValue) -> String {
    match val {
        DbValue::Null => "NULL".to_string(),
        DbValue::Bool(b) => if *b { "TRUE" } else { "FALSE" }.to_string(),
        DbValue::Int(i) => i.to_string(),
        DbValue::Float(f) => {
            if f.is_finite() {
                f.to_string()
            } else {
                format!("'{f}'")
            }
        }
        DbValue::Decimal(s) => s.clone(),
        DbValue::Text(s) | DbValue::Json(s) | DbValue::Uuid(s) | DbValue::DateTime(s) => {
            format!("'{}'", s.replace('\'', "''"))
        }
        DbValue::Bytes(bytes) => {
            let mut hex = String::with_capacity(bytes.len() * 2 + 4);
            hex.push_str("X'");
            for b in bytes {
                use std::fmt::Write;
                let _ = write!(&mut hex, "{b:02X}");
            }
            hex.push('\'');
            hex
        }
        DbValue::Array(_) => format!("'{}'", val.display_compact().replace('\'', "''")),
    }
}

fn db_value_to_json(val: &DbValue) -> serde_json::Value {
    match val {
        DbValue::Null => serde_json::Value::Null,
        DbValue::Bool(b) => serde_json::Value::Bool(*b),
        DbValue::Int(i) => serde_json::Value::Number((*i).into()),
        DbValue::Float(f) => serde_json::Number::from_f64(*f)
            .map(serde_json::Value::Number)
            .unwrap_or(serde_json::Value::Null),
        DbValue::Decimal(s) | DbValue::Text(s) | DbValue::Uuid(s) | DbValue::DateTime(s) => {
            serde_json::Value::String(s.clone())
        }
        DbValue::Json(raw) => {
            serde_json::from_str(raw).unwrap_or_else(|_| serde_json::Value::String(raw.clone()))
        }
        DbValue::Bytes(_) => serde_json::Value::String(val.display_compact()),
        DbValue::Array(items) => {
            serde_json::Value::Array(items.iter().map(db_value_to_json).collect())
        }
    }
}

fn row_to_json_value(columns: &[ColumnMeta], row: &[DbValue]) -> serde_json::Value {
    let mut map = serde_json::Map::with_capacity(columns.len());
    for (col, val) in columns.iter().zip(row.iter()) {
        map.insert(col.name.clone(), db_value_to_json(val));
    }
    serde_json::Value::Object(map)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_result_set() -> ResultSet {
        ResultSet {
            columns: vec![
                ColumnMeta {
                    name: "id".to_string(),
                    data_type: "int8".to_string(),
                    nullable: false,
                    is_primary_key: true,
                    default_value: None,
                },
                ColumnMeta {
                    name: "name".to_string(),
                    data_type: "text".to_string(),
                    nullable: true,
                    is_primary_key: false,
                    default_value: None,
                },
                ColumnMeta {
                    name: "amount".to_string(),
                    data_type: "numeric".to_string(),
                    nullable: true,
                    is_primary_key: false,
                    default_value: None,
                },
            ],
            rows: vec![
                vec![
                    DbValue::Int(1),
                    DbValue::Text("O'Reilly, \"Inc\"".to_string()),
                    DbValue::Decimal("1234.56".to_string()),
                ],
                vec![
                    DbValue::Int(2),
                    DbValue::Null,
                    DbValue::Decimal("0.00".to_string()),
                ],
            ],
            elapsed_ms: 5,
            truncated: false,
        }
    }

    #[test]
    fn exports_valid_rfc4180_csv() {
        let rs = sample_result_set();
        let csv = export_csv(&rs);
        let lines: Vec<&str> = csv.lines().collect();
        assert_eq!(lines[0], "id,name,amount");
        assert_eq!(lines[1], "1,\"O'Reilly, \"\"Inc\"\"\",1234.56");
        assert_eq!(lines[2], "2,,0.00");
    }

    #[test]
    fn exports_valid_json_preserving_decimal_strings() {
        let rs = sample_result_set();
        let json_str = export_json(&rs);
        let parsed: serde_json::Value = serde_json::from_str(&json_str).unwrap();
        assert_eq!(parsed.as_array().unwrap().len(), 2);
        assert_eq!(parsed[0]["id"], 1);
        assert_eq!(parsed[0]["amount"], "1234.56");
        assert!(parsed[1]["name"].is_null());
    }

    #[test]
    fn exports_escaped_sql_inserts() {
        let rs = sample_result_set();
        let sql = export_sql_inserts(&rs, "invoices", '"');
        assert!(sql.contains("INSERT INTO \"invoices\" (\"id\", \"name\", \"amount\") VALUES (1, 'O''Reilly, \"Inc\"', 1234.56);"));
        assert!(sql.contains("VALUES (2, NULL, 0.00);"));
    }

    #[test]
    fn formats_tsv_row_cleanly() {
        let row = vec![
            DbValue::Int(42),
            DbValue::Null,
            DbValue::Text("hello\tworld".to_string()),
        ];
        assert_eq!(format_row_tsv(&row), "42\t\thello world");
    }
}
