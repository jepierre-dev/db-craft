use std::collections::BTreeMap;

use crate::domain::{ColumnMeta, DbError, DbValue, ObjectPath};

/// A pending cell edit on an existing row identified by its row index in the `ResultSet`.
#[derive(Debug, Clone, PartialEq)]
pub struct PendingCellEdit {
    pub row_index: usize,
    pub col_index: usize,
    pub new_value: DbValue,
}

/// Collection of staged grid mutations ready to be previewed as SQL or applied in a transaction.
#[derive(Debug, Clone, Default)]
pub struct GridChangeSet {
    /// `(row_index, col_index) -> new_value`
    pub updates: BTreeMap<(usize, usize), DbValue>,
    /// Rows marked for deletion (by row index in the original `ResultSet`).
    pub deleted_rows: Vec<usize>,
    /// Newly added rows (each matching `columns.len()`).
    pub inserted_rows: Vec<Vec<DbValue>>,
}

impl GridChangeSet {
    pub fn is_empty(&self) -> bool {
        self.updates.is_empty() && self.deleted_rows.is_empty() && self.inserted_rows.is_empty()
    }

    pub fn stage_update(&mut self, row_index: usize, col_index: usize, new_value: DbValue) {
        self.updates.insert((row_index, col_index), new_value);
    }

    pub fn toggle_delete_row(&mut self, row_index: usize) {
        if let Some(pos) = self.deleted_rows.iter().position(|&r| r == row_index) {
            self.deleted_rows.remove(pos);
        } else {
            self.deleted_rows.push(row_index);
            self.deleted_rows.sort_unstable();
        }
    }

    pub fn stage_insert(&mut self, row: Vec<DbValue>) {
        self.inserted_rows.push(row);
    }

    pub fn clear(&mut self) {
        self.updates.clear();
        self.deleted_rows.clear();
        self.inserted_rows.clear();
    }
}

/// Generates explicit, human-reviewable SQL statements (`DELETE`, `UPDATE`, `INSERT`)
/// for a `GridChangeSet`.
///
/// Primary key columns are preferred for `WHERE` clauses; if no primary key columns are flagged,
/// all non-null/null original column values are used to avoid unintended mass updates.
pub fn build_diff_sql(
    table: &ObjectPath,
    columns: &[ColumnMeta],
    original_rows: &[Vec<DbValue>],
    changes: &GridChangeSet,
    quote: char,
) -> Result<Vec<String>, DbError> {
    if columns.is_empty() {
        return Err(DbError::InvalidConfig(
            "No hay metadatos de columnas para generar el diff SQL".to_string(),
        ));
    }

    let quoted_table = table.quoted(quote);
    let pk_indices: Vec<usize> = columns
        .iter()
        .enumerate()
        .filter_map(|(idx, c)| c.is_primary_key.then_some(idx))
        .collect();

    let key_indices: Vec<usize> = if pk_indices.is_empty() {
        (0..columns.len()).collect()
    } else {
        pk_indices
    };

    let mut statements = Vec::new();

    // 1. DELETE statements
    for &row_idx in &changes.deleted_rows {
        let orig_row = original_rows.get(row_idx).ok_or_else(|| {
            DbError::InvalidConfig(format!("Fila {row_idx} fuera de rango para DELETE"))
        })?;
        let where_clause = build_where_clause(columns, orig_row, &key_indices, quote);
        statements.push(format!("DELETE FROM {quoted_table} WHERE {where_clause};"));
    }

    // 2. UPDATE statements grouped by row_index (skipping rows also marked for deletion)
    let mut edits_by_row: BTreeMap<usize, Vec<(usize, &DbValue)>> = BTreeMap::new();
    for ((row_idx, col_idx), new_val) in &changes.updates {
        if changes.deleted_rows.contains(row_idx) {
            continue;
        }
        edits_by_row
            .entry(*row_idx)
            .or_default()
            .push((*col_idx, new_val));
    }

    for (row_idx, col_edits) in edits_by_row {
        let orig_row = original_rows.get(row_idx).ok_or_else(|| {
            DbError::InvalidConfig(format!("Fila {row_idx} fuera de rango para UPDATE"))
        })?;
        let mut assignments = Vec::with_capacity(col_edits.len());
        for (col_idx, new_val) in col_edits {
            let col = columns.get(col_idx).ok_or_else(|| {
                DbError::InvalidConfig(format!("Columna {col_idx} fuera de rango"))
            })?;
            assignments.push(format!(
                "{} = {}",
                quote_ident(&col.name, quote),
                sql_literal(new_val)
            ));
        }
        let where_clause = build_where_clause(columns, orig_row, &key_indices, quote);
        statements.push(format!(
            "UPDATE {quoted_table} SET {} WHERE {where_clause};",
            assignments.join(", ")
        ));
    }

    // 3. INSERT statements
    if !changes.inserted_rows.is_empty() {
        let col_list = columns
            .iter()
            .map(|c| quote_ident(&c.name, quote))
            .collect::<Vec<_>>()
            .join(", ");

        for new_row in &changes.inserted_rows {
            if new_row.len() != columns.len() {
                return Err(DbError::InvalidConfig(format!(
                    "Fila nueva tiene {} valores, pero la tabla tiene {} columnas",
                    new_row.len(),
                    columns.len()
                )));
            }
            let vals = new_row
                .iter()
                .map(sql_literal)
                .collect::<Vec<_>>()
                .join(", ");
            statements.push(format!(
                "INSERT INTO {quoted_table} ({col_list}) VALUES ({vals});"
            ));
        }
    }

    Ok(statements)
}

fn build_where_clause(
    columns: &[ColumnMeta],
    row: &[DbValue],
    key_indices: &[usize],
    quote: char,
) -> String {
    key_indices
        .iter()
        .filter_map(|&idx| {
            let col = columns.get(idx)?;
            let val = row.get(idx)?;
            let ident = quote_ident(&col.name, quote);
            if val.is_null() {
                Some(format!("{ident} IS NULL"))
            } else {
                Some(format!("{ident} = {}", sql_literal(val)))
            }
        })
        .collect::<Vec<_>>()
        .join(" AND ")
}

fn quote_ident(name: &str, quote: char) -> String {
    let escaped = format!("{quote}{quote}");
    format!("{quote}{}{quote}", name.replace(quote, &escaped))
}

fn sql_literal(val: &DbValue) -> String {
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::ObjectKind;

    fn sample_columns() -> Vec<ColumnMeta> {
        vec![
            ColumnMeta {
                name: "id".to_string(),
                data_type: "integer".to_string(),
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
                name: "price".to_string(),
                data_type: "numeric".to_string(),
                nullable: true,
                is_primary_key: false,
                default_value: None,
            },
        ]
    }

    #[test]
    fn generates_update_delete_and_insert_using_primary_key() {
        let table = ObjectPath::new(
            ObjectKind::Table,
            vec!["public".to_string(), "products".to_string()],
        );
        let cols = sample_columns();
        let rows = vec![
            vec![
                DbValue::Int(1),
                DbValue::Text("Coffee".to_string()),
                DbValue::Decimal("4.50".to_string()),
            ],
            vec![
                DbValue::Int(2),
                DbValue::Text("Tea".to_string()),
                DbValue::Decimal("3.00".to_string()),
            ],
        ];

        let mut changes = GridChangeSet::default();
        changes.stage_update(0, 1, DbValue::Text("Espresso's Best".to_string()));
        changes.stage_update(0, 2, DbValue::Decimal("5.25".to_string()));
        changes.toggle_delete_row(1);
        changes.stage_insert(vec![
            DbValue::Int(3),
            DbValue::Text("Matcha".to_string()),
            DbValue::Null,
        ]);

        let stmts = build_diff_sql(&table, &cols, &rows, &changes, '"').unwrap();
        assert_eq!(stmts.len(), 3);
        assert_eq!(
            stmts[0],
            "DELETE FROM \"public\".\"products\" WHERE \"id\" = 2;"
        );
        assert_eq!(
            stmts[1],
            "UPDATE \"public\".\"products\" SET \"name\" = 'Espresso''s Best', \"price\" = 5.25 WHERE \"id\" = 1;"
        );
        assert_eq!(
            stmts[2],
            "INSERT INTO \"public\".\"products\" (\"id\", \"name\", \"price\") VALUES (3, 'Matcha', NULL);"
        );
    }

    #[test]
    fn falls_back_to_all_columns_with_is_null_when_no_primary_key() {
        let table = ObjectPath::new(ObjectKind::Table, vec!["logs".to_string()]);
        let mut cols = sample_columns();
        cols[0].is_primary_key = false;
        let rows = vec![vec![
            DbValue::Int(10),
            DbValue::Null,
            DbValue::Decimal("1.0".to_string()),
        ]];

        let mut changes = GridChangeSet::default();
        changes.stage_update(0, 1, DbValue::Text("fixed".to_string()));

        let stmts = build_diff_sql(&table, &cols, &rows, &changes, '"').unwrap();
        assert_eq!(
            stmts[0],
            "UPDATE \"logs\" SET \"name\" = 'fixed' WHERE \"id\" = 10 AND \"name\" IS NULL AND \"price\" = 1.0;"
        );
    }
}
