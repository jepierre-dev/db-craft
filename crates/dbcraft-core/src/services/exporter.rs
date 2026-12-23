use std::io::{self, Write};

use crate::domain::{CellRef, ColumnMeta, DbValue, EngineKind, ResultSet};
use crate::services::sql_literal::{quote_identifier, sql_literal};

/// Supported result export formats.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExportFormat {
    Csv,
    /// CSV whose text cells can never be evaluated as formulas by a spreadsheet.
    CsvSpreadsheet,
    Json,
    SqlInsert,
}

impl ExportFormat {
    pub fn extension(self) -> &'static str {
        match self {
            ExportFormat::Csv | ExportFormat::CsvSpreadsheet => "csv",
            ExportFormat::Json => "json",
            ExportFormat::SqlInsert => "sql",
        }
    }
}

/// Where the rows of an `INSERT` export would go.
#[derive(Debug, Clone)]
pub struct InsertTarget {
    pub table: String,
    pub quote: char,
    pub engine: EngineKind,
}

/// Writes the loaded rows of a result, one at a time: the export never has to fit in memory.
/// May read from disk.
pub fn write_export(
    rs: &ResultSet,
    format: ExportFormat,
    target: &InsertTarget,
    out: &mut impl Write,
) -> io::Result<()> {
    match format {
        ExportFormat::Csv => write_csv(rs, out, |text, _| csv_escape(text)),
        // Text that a spreadsheet would run as a formula is prefixed with an apostrophe.
        // Numbers are left untouched.
        ExportFormat::CsvSpreadsheet => write_csv(rs, out, |text, is_number| {
            if !is_number && text.starts_with(['=', '+', '-', '@', '\t', '\r']) {
                csv_escape(&format!("'{text}"))
            } else {
                csv_escape(text)
            }
        }),
        ExportFormat::Json => write_json(rs, out),
        ExportFormat::SqlInsert => write_inserts(rs, target, out),
    }
}

/// RFC 4180.
fn write_csv(
    rs: &ResultSet,
    out: &mut impl Write,
    cell: impl Fn(&str, bool) -> String,
) -> io::Result<()> {
    let header: Vec<String> = rs.columns.iter().map(|c| cell(&c.name, false)).collect();
    writeln!(out, "{}", header.join(","))?;

    let mut text = String::new();
    for row in rs.rows.iter() {
        for (idx, value) in row.map_err(io::Error::other)?.cells().enumerate() {
            if idx > 0 {
                out.write_all(b",")?;
            }
            if !value.is_null() {
                text.clear();
                value.write_to(&mut text).map_err(io::Error::other)?;
                out.write_all(cell(&text, value.is_number()).as_bytes())?;
            }
        }
        out.write_all(b"\n")?;
    }
    Ok(())
}

/// A pretty-printed array of objects.
fn write_json(rs: &ResultSet, out: &mut impl Write) -> io::Result<()> {
    if rs.rows.is_empty() {
        return out.write_all(b"[]");
    }
    out.write_all(b"[")?;
    for (idx, row) in rs.rows.iter().enumerate() {
        let row = row.map_err(io::Error::other)?;
        let object = cells_to_json(&rs.columns, row.cells());
        let text = serde_json::to_string_pretty(&object)?.replace('\n', "\n  ");
        let separator = if idx > 0 { "," } else { "" };
        write!(out, "{separator}\n  {text}")?;
    }
    out.write_all(b"\n]")
}

fn write_inserts(rs: &ResultSet, target: &InsertTarget, out: &mut impl Write) -> io::Result<()> {
    let table = quote_identifier(&target.table, target.quote);
    let columns = rs
        .columns
        .iter()
        .map(|c| quote_identifier(&c.name, target.quote))
        .collect::<Vec<_>>()
        .join(", ");
    for row in rs.rows.iter() {
        let values = row
            .map_err(io::Error::other)?
            .cells()
            .map(|v| sql_literal(&v.to_value(), target.engine))
            .collect::<Vec<_>>()
            .join(", ");
        writeln!(out, "INSERT INTO {table} ({columns}) VALUES ({values});")?;
    }
    Ok(())
}

fn csv_escape(field: &str) -> String {
    if field.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", field.replace('"', "\"\""))
    } else {
        field.to_string()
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

pub(crate) fn cells_to_json<'a>(
    columns: &[ColumnMeta],
    cells: impl Iterator<Item = CellRef<'a>>,
) -> serde_json::Value {
    let mut map = serde_json::Map::with_capacity(columns.len());
    for (col, val) in columns.iter().zip(cells) {
        map.insert(col.name.clone(), db_value_to_json(&val.to_value()));
    }
    serde_json::Value::Object(map)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::RowStore;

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
            rows: RowStore::from(vec![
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
            ]),
            elapsed_ms: 5,
            truncated: false,
            more: None,
        }
    }

    fn export(rs: &ResultSet, format: ExportFormat) -> String {
        let target = InsertTarget {
            table: "invoices".to_string(),
            quote: '"',
            engine: EngineKind::Postgres,
        };
        let mut out = Vec::new();
        write_export(rs, format, &target, &mut out).unwrap();
        String::from_utf8(out).unwrap()
    }

    #[test]
    fn exports_valid_rfc4180_csv() {
        let rs = sample_result_set();
        let csv = export(&rs, ExportFormat::Csv);
        let lines: Vec<&str> = csv.lines().collect();
        assert_eq!(lines[0], "id,name,amount");
        assert_eq!(lines[1], "1,\"O'Reilly, \"\"Inc\"\"\",1234.56");
        assert_eq!(lines[2], "2,,0.00");
    }

    #[test]
    fn exports_valid_json_preserving_decimal_strings() {
        let rs = sample_result_set();
        let json_str = export(&rs, ExportFormat::Json);
        let parsed: serde_json::Value = serde_json::from_str(&json_str).unwrap();
        assert_eq!(parsed.as_array().unwrap().len(), 2);
        assert_eq!(parsed[0]["id"], 1);
        assert_eq!(parsed[0]["amount"], "1234.56");
        assert!(parsed[1]["name"].is_null());
    }

    #[test]
    fn exports_escaped_sql_inserts() {
        let rs = sample_result_set();
        let sql = export(&rs, ExportFormat::SqlInsert);
        assert!(sql.contains("INSERT INTO \"invoices\" (\"id\", \"name\", \"amount\") VALUES (1, 'O''Reilly, \"Inc\"', 1234.56);"));
        assert!(sql.contains("VALUES (2, NULL, 0.00);"));
    }

    #[test]
    fn spreadsheet_csv_neutralizes_formulas_but_keeps_numbers() {
        let mut rs = sample_result_set();
        rs.rows = RowStore::from(vec![vec![
            DbValue::Int(-5),
            DbValue::Text("=HYPERLINK(\"http://x\")".to_string()),
            DbValue::Decimal("-1.50".to_string()),
        ]]);
        let safe = export(&rs, ExportFormat::CsvSpreadsheet);
        assert!(safe.contains("-5,\"'=HYPERLINK(\"\"http://x\"\")\",-1.50"));
        assert!(!export(&rs, ExportFormat::Csv).contains("'="));
    }
}
