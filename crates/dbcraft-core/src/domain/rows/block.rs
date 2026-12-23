use std::io;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use crate::domain::cell::CellRef;
use crate::domain::rows::column::ColumnLayout;
use crate::domain::rows::pool::RowSpace;
use crate::ports::spill::SpillFile;

/// Consecutive rows, packed by columns. Never changes once built.
pub(super) struct Block {
    pub rows: usize,
    columns: Vec<ColumnLayout>,
    size: usize,
    body: Body,
    space: Arc<RowSpace>,
}

pub(super) enum Body {
    Memory(Arc<Vec<u8>>),
    Disk {
        file: Arc<dyn SpillFile>,
        offset: u64,
        cached: Mutex<Option<Arc<Vec<u8>>>>,
        loading: AtomicBool,
        /// The file failed: these rows will never be shown.
        lost: AtomicBool,
    },
}

impl Body {
    pub fn disk(file: Arc<dyn SpillFile>, offset: u64) -> Self {
        Body::Disk {
            file,
            offset,
            cached: Mutex::default(),
            loading: AtomicBool::new(false),
            lost: AtomicBool::new(false),
        }
    }
}

impl Block {
    pub fn new(
        rows: usize,
        columns: Vec<ColumnLayout>,
        size: usize,
        body: Body,
        space: Arc<RowSpace>,
    ) -> Self {
        Self {
            rows,
            columns,
            size,
            body,
            space,
        }
    }

    pub fn size(&self) -> usize {
        self.size
    }

    pub fn cell<'a>(&self, body: &'a [u8], row: usize, col: usize) -> CellRef<'a> {
        self.columns
            .get(col)
            .map_or(CellRef::Null, |layout| layout.cell(body, row))
    }

    pub fn width(&self) -> usize {
        self.columns.len()
    }

    /// The bytes if they are in memory. Never touches the disk.
    pub fn ready(&self) -> Option<Arc<Vec<u8>>> {
        match &self.body {
            Body::Memory(bytes) => Some(Arc::clone(bytes)),
            Body::Disk { cached, .. } => cached
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .clone(),
        }
    }

    /// The bytes, reading them from disk if needed. Blocks the thread.
    pub fn fetch(&self) -> io::Result<Arc<Vec<u8>>> {
        if let Some(bytes) = self.ready() {
            return Ok(bytes);
        }
        let Body::Disk { file, offset, .. } = &self.body else {
            unreachable!("blocks in memory are always ready");
        };
        let mut bytes = vec![0; self.size];
        file.read(*offset, &mut bytes)?;
        Ok(Arc::new(bytes))
    }

    /// True for the first caller only, so a block is requested once and not on every frame.
    pub fn claim_loading(&self) -> bool {
        match &self.body {
            Body::Memory(_) => false,
            Body::Disk { loading, .. } => !loading.swap(true, Ordering::Relaxed),
        }
    }

    pub fn is_lost(&self) -> bool {
        matches!(&self.body, Body::Disk { lost, .. } if lost.load(Ordering::Relaxed))
    }

    /// Reads the block from disk and keeps it for a while. Blocks the thread.
    ///
    /// A block that fails stays claimed: asking again on every frame would never end. Only the
    /// first failure of a result is returned, because the rest have the same cause.
    pub fn load(self: &Arc<Self>) -> io::Result<()> {
        let Body::Disk {
            cached,
            loading,
            lost,
            ..
        } = &self.body
        else {
            return Ok(());
        };
        match self.fetch() {
            Ok(bytes) => {
                *cached.lock().unwrap_or_else(PoisonError::into_inner) = Some(bytes);
                self.space.pool().remember(self);
                loading.store(false, Ordering::Relaxed);
                Ok(())
            }
            Err(err) => {
                lost.store(true, Ordering::Relaxed);
                if self.space.mark_unreadable() {
                    Err(err)
                } else {
                    Ok(())
                }
            }
        }
    }

    pub fn unload(&self) {
        if let Body::Disk { cached, .. } = &self.body {
            *cached.lock().unwrap_or_else(PoisonError::into_inner) = None;
        }
    }
}

impl Drop for Block {
    fn drop(&mut self) {
        if let Body::Memory(_) = self.body {
            self.space.pool().release(self.size);
        }
    }
}
