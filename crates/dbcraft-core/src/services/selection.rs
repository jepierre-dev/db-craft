use std::collections::BTreeMap;
use std::fmt::Write;
use std::ops::Range;

use crate::domain::{CellRef, ColumnMeta, DbError, DbValue, RowStore};
use crate::services::exporter::cells_to_json;

/// Rectangle of cells, as half-open ranges.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CellRange {
    pub rows: Range<usize>,
    pub cols: Range<usize>,
}

impl CellRange {
    pub fn contains(&self, row: usize, col: usize) -> bool {
        self.rows.contains(&row) && self.cols.contains(&col)
    }

    pub fn cells(&self) -> usize {
        self.rows.len() * self.cols.len()
    }
}

/// Cells chosen by the user, with their unsaved edits on top. Cheap to build: rows are shared.
#[derive(Debug, Clone)]
pub struct Selection {
    pub columns: Vec<ColumnMeta>,
    pub rows: RowStore,
    pub edits: BTreeMap<(usize, usize), DbValue>,
    pub range: CellRange,
}

impl Selection {
    /// Calls `visit` with each row and its selected cells. May read from disk.
    pub fn each_row(
        &self,
        mut visit: impl FnMut(&[CellRef<'_>]) -> Result<(), DbError>,
    ) -> Result<(), DbError> {
        for (idx, view) in self.rows.scan(self.range.rows.clone()).enumerate() {
            let (view, row) = (view?, self.range.rows.start + idx);
            let cells: Vec<CellRef<'_>> = self
                .range
                .cols
                .clone()
                .map(|col| match self.edits.get(&(row, col)) {
                    Some(edit) => edit.into(),
                    None => view.cell(col),
                })
                .collect();
            visit(&cells)?;
        }
        Ok(())
    }

    /// Tab-separated values, which paste cleanly into a spreadsheet.
    pub fn to_tsv(&self, headers: bool, max_bytes: usize) -> Result<String, DbError> {
        let mut out = String::new();
        if headers {
            let names: Vec<String> = self.names().map(|n| single_line(n)).collect();
            out.push_str(&names.join("\t"));
            out.push('\n');
        }
        let mut text = String::new();
        self.each_row(|cells| {
            for (idx, cell) in cells.iter().enumerate() {
                if idx > 0 {
                    out.push('\t');
                }
                if !cell.is_null() {
                    text.clear();
                    let _ = cell.write_to(&mut text);
                    out.push_str(&single_line(&text));
                }
            }
            out.push('\n');
            check_size(out.len(), max_bytes)
        })?;
        out.pop();
        Ok(out)
    }

    /// One object for a single row, or an array of them.
    pub fn to_json(&self, max_bytes: usize) -> Result<String, DbError> {
        let columns = self
            .columns
            .get(self.range.cols.clone())
            .unwrap_or_default();
        let single = self.range.rows.len() == 1;
        let mut out = String::from(if single { "" } else { "[\n" });
        let mut first = true;
        self.each_row(|cells| {
            if !std::mem::take(&mut first) {
                out.push_str(",\n");
            }
            let object = cells_to_json(columns, cells.iter().copied());
            let text = if single {
                serde_json::to_string_pretty(&object)
            } else {
                serde_json::to_string(&object)
            };
            let _ = out.write_str(&text.unwrap_or_default());
            check_size(out.len(), max_bytes)
        })?;
        if !single {
            out.push_str("\n]");
        }
        Ok(out)
    }

    fn names(&self) -> impl Iterator<Item = &String> {
        self.range
            .cols
            .clone()
            .filter_map(|col| self.columns.get(col).map(|c| &c.name))
    }
}

fn single_line(text: &str) -> String {
    text.replace(['\t', '\n', '\r'], " ")
}

fn check_size(size: usize, max_bytes: usize) -> Result<(), DbError> {
    if size > max_bytes {
        return Err(DbError::UnsupportedOperation(format!(
            "la selección ocupa más de {} MB, demasiado para el portapapeles; expórtala a un \
             archivo",
            max_bytes / 1_048_576
        )));
    }
    Ok(())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) fn selection(rows: Vec<Vec<DbValue>>, range: CellRange) -> Selection {
        let width = rows.first().map_or(0, Vec::len);
        let column = |idx| ColumnMeta {
            name: format!("c{idx}"),
            data_type: String::new(),
            nullable: true,
            is_primary_key: false,
            default_value: None,
        };
        Selection {
            columns: (0..width).map(column).collect(),
            rows: rows.into(),
            edits: BTreeMap::new(),
            range,
        }
    }

    fn sample() -> Selection {
        let row = |n: i64, text: &str| {
            vec![
                DbValue::Int(n),
                DbValue::Text(text.to_string()),
                DbValue::Null,
            ]
        };
        let rows = vec![row(1, "a\tb"), row(2, "c"), row(3, "d")];
        selection(
            rows,
            CellRange {
                rows: 0..2,
                cols: 0..3,
            },
        )
    }

    #[test]
    fn copies_only_the_selected_cells_with_their_edits() {
        let mut s = sample();
        assert_eq!(s.to_tsv(false, 1000).unwrap(), "1\ta b\t\n2\tc\t");
        s.edits.insert((1, 1), DbValue::Text("nuevo".to_string()));
        s.range.cols = 1..2;
        assert_eq!(s.to_tsv(true, 1000).unwrap(), "c1\na b\nnuevo");
    }

    #[test]
    fn json_is_an_object_or_an_array() {
        let mut s = sample();
        let parsed: serde_json::Value = serde_json::from_str(&s.to_json(1000).unwrap()).unwrap();
        assert_eq!(parsed[1]["c0"], 2);
        s.range.rows = 0..1;
        let parsed: serde_json::Value = serde_json::from_str(&s.to_json(1000).unwrap()).unwrap();
        assert_eq!(parsed["c1"], "a\tb");
    }

    #[test]
    fn refuses_to_fill_the_clipboard() {
        assert!(sample().to_tsv(false, 4).is_err());
    }
}
