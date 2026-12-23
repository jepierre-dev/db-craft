use std::collections::BTreeMap;

use crate::domain::{ColumnMeta, DbError, DbValue, EngineKind, ObjectPath};
use crate::services::sql_literal::{quote_identifier, sql_literal};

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
    /// Rows as they were read, for those with changes. Kept apart because the result may have
    /// moved them to disk by the time the SQL is generated.
    originals: BTreeMap<usize, Vec<DbValue>>,
    revision: u64,
}

impl GridChangeSet {
    pub fn is_empty(&self) -> bool {
        self.updates.is_empty() && self.deleted_rows.is_empty() && self.inserted_rows.is_empty()
    }

    pub fn stage_update(&mut self, row_index: usize, col_index: usize, new_value: DbValue) {
        self.updates.insert((row_index, col_index), new_value);
        self.revision += 1;
    }

    /// Leaves a cell as it is in the database.
    pub fn unstage_update(&mut self, row_index: usize, col_index: usize) {
        self.updates.remove(&(row_index, col_index));
        self.revision += 1;
    }

    /// Must be called before changing or deleting a row.
    pub fn keep_original(&mut self, row_index: usize, values: Vec<DbValue>) {
        self.originals.entry(row_index).or_insert(values);
    }

    pub fn original(&self, row_index: usize) -> Option<&Vec<DbValue>> {
        self.originals.get(&row_index)
    }

    /// Changes every time the draft does.
    pub fn revision(&self) -> u64 {
        self.revision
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
        self.originals.clear();
        self.revision += 1;
    }
}

/// Generates explicit, human-reviewable SQL statements (`DELETE`, `UPDATE`, `INSERT`)
/// for a `GridChangeSet`.
///
/// Primary key columns are preferred for `WHERE` clauses; if no primary key columns are flagged,
/// all non-null/null original column values are used to avoid unintended mass updates.
/// `original_row` returns a row as it was read.
pub fn build_diff_sql(
    table: &ObjectPath,
    columns: &[ColumnMeta],
    original_row: impl Fn(usize) -> Option<Vec<DbValue>>,
    changes: &GridChangeSet,
    quote: char,
    engine: EngineKind,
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
        let orig_row = original_row(row_idx).ok_or_else(|| {
            DbError::InvalidConfig(format!("Fila {row_idx} fuera de rango para DELETE"))
        })?;
        let where_clause = build_where_clause(columns, &orig_row, &key_indices, quote, engine);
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
        let orig_row = original_row(row_idx).ok_or_else(|| {
            DbError::InvalidConfig(format!("Fila {row_idx} fuera de rango para UPDATE"))
        })?;
        let mut assignments = Vec::with_capacity(col_edits.len());
        for (col_idx, new_val) in col_edits {
            let col = columns.get(col_idx).ok_or_else(|| {
                DbError::InvalidConfig(format!("Columna {col_idx} fuera de rango"))
            })?;
            assignments.push(format!(
                "{} = {}",
                quote_identifier(&col.name, quote),
                sql_literal(new_val, engine)
            ));
        }
        let where_clause = build_where_clause(columns, &orig_row, &key_indices, quote, engine);
        statements.push(format!(
            "UPDATE {quoted_table} SET {} WHERE {where_clause};",
            assignments.join(", ")
        ));
    }

    // 3. INSERT statements
    if !changes.inserted_rows.is_empty() {
        let col_list = columns
            .iter()
            .map(|c| quote_identifier(&c.name, quote))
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
                .map(|v| sql_literal(v, engine))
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
    engine: EngineKind,
) -> String {
    key_indices
        .iter()
        .filter_map(|&idx| {
            let col = columns.get(idx)?;
            let val = row.get(idx)?;
            let ident = quote_identifier(&col.name, quote);
            if val.is_null() {
                Some(format!("{ident} IS NULL"))
            } else {
                Some(format!("{ident} = {}", sql_literal(val, engine)))
            }
        })
        .collect::<Vec<_>>()
        .join(" AND ")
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
        let rows = [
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

        let stmts = build_diff_sql(
            &table,
            &cols,
            |r| rows.get(r).cloned(),
            &changes,
            '"',
            EngineKind::Postgres,
        )
        .unwrap();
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
        let rows = [vec![
            DbValue::Int(10),
            DbValue::Null,
            DbValue::Decimal("1.0".to_string()),
        ]];

        let mut changes = GridChangeSet::default();
        changes.stage_update(0, 1, DbValue::Text("fixed".to_string()));

        let stmts = build_diff_sql(
            &table,
            &cols,
            |r| rows.get(r).cloned(),
            &changes,
            '"',
            EngineKind::Postgres,
        )
        .unwrap();
        assert_eq!(
            stmts[0],
            "UPDATE \"logs\" SET \"name\" = 'fixed' WHERE \"id\" = 10 AND \"name\" IS NULL AND \"price\" = 1.0;"
        );
    }

    #[test]
    fn a_numeric_edit_cannot_remove_the_where_clause() {
        let table = ObjectPath::new(ObjectKind::Table, vec!["products".to_string()]);
        let rows = [vec![
            DbValue::Int(1),
            DbValue::Null,
            DbValue::Decimal("4.50".to_string()),
        ]];
        let mut changes = GridChangeSet::default();
        changes.stage_update(0, 2, DbValue::Decimal("0 --".to_string()));

        let cols = sample_columns();
        let stmts = build_diff_sql(
            &table,
            &cols,
            |r| rows.get(r).cloned(),
            &changes,
            '"',
            EngineKind::Postgres,
        )
        .unwrap();
        assert_eq!(
            stmts[0],
            "UPDATE \"products\" SET \"price\" = '0 --' WHERE \"id\" = 1;"
        );
    }
}
