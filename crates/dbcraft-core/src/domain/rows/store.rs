use std::io;
use std::ops::Range;
use std::sync::Arc;

use crate::domain::cell::CellRef;
use crate::domain::error::DbError;
use crate::domain::rows::block::Block;
use crate::domain::rows::builder::RowStoreBuilder;
use crate::domain::rows::pool::RowSpace;
use crate::domain::value::DbValue;

/// Rows of a result. Cloning it shares the rows instead of copying them.
#[derive(Clone, Default)]
pub struct RowStore {
    blocks: Vec<Arc<Block>>,
    /// Index of the first row of each block.
    starts: Vec<usize>,
    len: usize,
}

/// A row ready to be read, or the rows that must be brought from disk first.
pub enum RowAccess {
    Ready(RowView),
    Pending(PendingRows),
}

/// One row. Holds its block, so it stays valid whatever happens to the store.
#[derive(Clone)]
pub struct RowView {
    block: Arc<Block>,
    body: Arc<Vec<u8>>,
    row: usize,
}

/// Rows that are only on disk.
pub struct PendingRows(Arc<Block>);

impl PendingRows {
    /// True if nobody asked for them yet: the caller must then call `load`.
    pub fn claim(&self) -> bool {
        self.0.claim_loading()
    }

    /// True if reading them failed. They must never be taken for empty or NULL values.
    pub fn is_lost(&self) -> bool {
        self.0.is_lost()
    }

    /// Reads them from disk. Blocks the thread, so never call it from the UI. Fails only once
    /// per result, to report a broken disk without repeating it for each group of rows.
    pub fn load(&self) -> io::Result<()> {
        self.0.load()
    }
}

impl RowView {
    pub fn cell(&self, col: usize) -> CellRef<'_> {
        self.block.cell(&self.body, self.row, col)
    }

    pub fn cells(&self) -> impl Iterator<Item = CellRef<'_>> {
        (0..self.block.width()).map(|col| self.cell(col))
    }

    pub fn to_values(&self) -> Vec<DbValue> {
        self.cells().map(|c| c.to_value()).collect()
    }
}

impl RowStore {
    pub fn len(&self) -> usize {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Adds the rows of the next page.
    pub fn append(&mut self, page: RowStore) {
        page.blocks.into_iter().for_each(|b| self.push_block(b));
    }

    pub(super) fn push_block(&mut self, block: Arc<Block>) {
        self.starts.push(self.len);
        self.len += block.rows;
        self.blocks.push(block);
    }

    /// Looks at a row without ever touching the disk. `None` when it does not exist.
    pub fn access(&self, row: usize) -> Option<RowAccess> {
        let (block, row) = self.locate(row)?;
        Some(match block.ready() {
            Some(body) => RowAccess::Ready(RowView {
                block: Arc::clone(block),
                body,
                row,
            }),
            None => RowAccess::Pending(PendingRows(Arc::clone(block))),
        })
    }

    /// The row if it is in memory.
    pub fn view(&self, row: usize) -> Option<RowView> {
        match self.access(row)? {
            RowAccess::Ready(view) => Some(view),
            RowAccess::Pending(_) => None,
        }
    }

    /// True if the row exists but could not be read back from disk.
    pub fn is_lost(&self, row: usize) -> bool {
        matches!(self.access(row), Some(RowAccess::Pending(rows)) if rows.is_lost())
    }

    /// Goes through some rows in order. Reads from disk, so never use it from the UI.
    pub fn scan(&self, range: Range<usize>) -> impl Iterator<Item = Result<RowView, DbError>> + '_ {
        let end = range.end.min(self.len);
        let mut current: Option<(usize, RowView)> = None;
        (range.start..end).map(move |row| {
            let idx = self.starts.partition_point(|start| *start <= row) - 1;
            let local = row - self.starts[idx];
            if let Some((_, view)) = current.as_mut().filter(|(open, _)| *open == idx) {
                view.row = local;
                return Ok(view.clone());
            }
            let block = &self.blocks[idx];
            let body = block.fetch().map_err(|e| {
                DbError::Storage(format!(
                    "Hay filas no disponibles porque falló la lectura del archivo temporal: {e}"
                ))
            })?;
            let view = RowView {
                block: Arc::clone(block),
                body,
                row: local,
            };
            current = Some((idx, view.clone()));
            Ok(view)
        })
    }

    pub fn iter(&self) -> impl Iterator<Item = Result<RowView, DbError>> + '_ {
        self.scan(0..self.len)
    }

    /// Copy of a row, even if it is on disk.
    pub fn row(&self, row: usize) -> Option<Vec<DbValue>> {
        let view = self.scan(row..row.checked_add(1)?).next()?.ok()?;
        Some(view.to_values())
    }

    /// Copy of a cell, even if it is on disk.
    pub fn value(&self, row: usize, col: usize) -> Option<DbValue> {
        self.row(row)?.into_iter().nth(col)
    }

    fn locate(&self, row: usize) -> Option<(&Arc<Block>, usize)> {
        if row >= self.len {
            return None;
        }
        let idx = self.starts.partition_point(|start| *start <= row) - 1;
        Some((&self.blocks[idx], row - self.starts[idx]))
    }
}

impl std::fmt::Debug for RowStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "RowStore({} rows)", self.len)
    }
}

/// For small sets of rows that are already in memory.
impl From<Vec<Vec<DbValue>>> for RowStore {
    fn from(rows: Vec<Vec<DbValue>>) -> Self {
        let width = rows.iter().map(Vec::len).max().unwrap_or(0);
        let mut builder = RowStoreBuilder::new(width, RowSpace::unlimited());
        let stored = rows.iter().try_for_each(|row| {
            row.iter().for_each(|v| builder.push(v.into()));
            builder.end_row()
        });
        stored
            .and_then(|()| builder.finish())
            .expect("an unlimited space always has room")
    }
}

#[cfg(test)]
#[path = "tests.rs"]
mod tests;
