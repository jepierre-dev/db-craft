use std::sync::Arc;

use crate::domain::cell::CellRef;
use crate::domain::error::DbError;
use crate::domain::rows::block::Block;
use crate::domain::rows::column::ColumnBuilder;
use crate::domain::rows::pool::RowSpace;
use crate::domain::rows::store::RowStore;

const BLOCK_ROWS: usize = 4096;
/// Rows with huge values close their block early, so reading them never holds much memory.
const BLOCK_BYTES: usize = 1024 * 1024;

/// Packs rows as they arrive from the database.
pub struct RowStoreBuilder {
    space: Arc<RowSpace>,
    columns: Vec<ColumnBuilder>,
    next_col: usize,
    rows: usize,
    store: RowStore,
}

impl RowStoreBuilder {
    pub fn new(width: usize, space: Arc<RowSpace>) -> Self {
        Self {
            space,
            columns: new_columns(width),
            next_col: 0,
            rows: 0,
            store: RowStore::default(),
        }
    }

    /// Complete rows so far.
    pub fn len(&self) -> usize {
        self.store.len() + self.rows
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Adds the next value of the current row.
    pub fn push(&mut self, cell: CellRef<'_>) {
        if let Some(column) = self.columns.get_mut(self.next_col) {
            column.push(&cell);
            self.next_col += 1;
        }
    }

    /// Ends the current row. Values that were not given are NULL.
    pub fn end_row(&mut self) -> Result<(), DbError> {
        for column in &mut self.columns[self.next_col..] {
            column.push(&CellRef::Null);
        }
        self.next_col = 0;
        self.rows += 1;
        let size: usize = self.columns.iter().map(ColumnBuilder::size).sum();
        if self.rows == BLOCK_ROWS || size >= BLOCK_BYTES {
            self.seal()?;
        }
        Ok(())
    }

    pub fn finish(mut self) -> Result<RowStore, DbError> {
        self.seal()?;
        Ok(self.store)
    }

    fn seal(&mut self) -> Result<(), DbError> {
        if self.rows == 0 {
            return Ok(());
        }
        let width = self.columns.len();
        let columns = std::mem::replace(&mut self.columns, new_columns(width));
        let mut bytes = Vec::new();
        let layouts = columns.into_iter().map(|c| c.seal(&mut bytes)).collect();
        bytes.shrink_to_fit();
        let size = bytes.len();
        let body = self.space.place(bytes)?;
        let rows = std::mem::take(&mut self.rows);
        let block = Block::new(rows, layouts, size, body, Arc::clone(&self.space));
        self.store.push_block(Arc::new(block));
        Ok(())
    }
}

fn new_columns(width: usize) -> Vec<ColumnBuilder> {
    (0..width).map(|_| ColumnBuilder::default()).collect()
}
