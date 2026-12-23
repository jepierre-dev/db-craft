use std::collections::VecDeque;
use std::io;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError, Weak};

use crate::domain::error::DbError;
use crate::domain::rows::block::{Block, Body};
use crate::ports::spill::{SpillFile, SpillStorage};

/// Blocks read back from disk that stay in memory in case the user scrolls over them again.
const DISK_CACHE_BYTES: usize = 32 * 1024 * 1024;

/// Memory budget shared by every result of the program.
pub struct RowPool {
    limit: usize,
    used: AtomicUsize,
    storage: Option<Box<dyn SpillStorage>>,
    recent: Mutex<VecDeque<Weak<Block>>>,
}

impl RowPool {
    /// Past `limit` bytes new rows go to `storage`; without one, reading fails instead of
    /// exhausting the memory of the computer.
    pub fn new(limit: usize, storage: Option<Box<dyn SpillStorage>>) -> Arc<Self> {
        Arc::new(Self {
            limit,
            used: AtomicUsize::new(0),
            storage,
            recent: Mutex::default(),
        })
    }

    pub fn memory_used(&self) -> usize {
        self.used.load(Ordering::Relaxed)
    }

    pub(super) fn release(&self, bytes: usize) {
        self.used.fetch_sub(bytes, Ordering::Relaxed);
    }

    /// Notes that a block was just read from disk, and forgets the oldest ones.
    pub(super) fn remember(&self, block: &Arc<Block>) {
        let mut recent = self.recent.lock().unwrap_or_else(PoisonError::into_inner);
        recent.retain(|b| b.strong_count() > 0);
        recent.push_back(Arc::downgrade(block));
        let mut total: usize = recent
            .iter()
            .filter_map(Weak::upgrade)
            .map(|b| b.size())
            .sum();
        while total > DISK_CACHE_BYTES && recent.len() > 1 {
            if let Some(oldest) = recent.pop_front().and_then(|b| b.upgrade()) {
                total -= oldest.size();
                oldest.unload();
            }
        }
    }
}

/// Room for the rows of one result. Its temporary file, if it ever needs one, is deleted as
/// soon as nobody looks at those rows any more.
pub struct RowSpace {
    pool: Arc<RowPool>,
    file: Mutex<Option<Arc<dyn SpillFile>>>,
    unreadable: AtomicBool,
}

impl RowSpace {
    pub fn new(pool: Arc<RowPool>) -> Arc<Self> {
        Arc::new(Self {
            pool,
            file: Mutex::default(),
            unreadable: AtomicBool::new(false),
        })
    }

    /// Only for results that are known to be small.
    pub fn unlimited() -> Arc<Self> {
        Self::new(RowPool::new(usize::MAX, None))
    }

    pub(super) fn pool(&self) -> &RowPool {
        &self.pool
    }

    /// Notes that the file could not be read. True only the first time.
    pub(super) fn mark_unreadable(&self) -> bool {
        !self.unreadable.swap(true, Ordering::Relaxed)
    }

    pub(super) fn place(&self, bytes: Vec<u8>) -> Result<Body, DbError> {
        let len = bytes.len();
        let used = self.pool.used.fetch_add(len, Ordering::Relaxed);
        if used.saturating_add(len) <= self.pool.limit {
            return Ok(Body::Memory(Arc::new(bytes)));
        }
        self.pool.release(len);
        let file = self.file()?;
        let offset = file.append(&bytes).map_err(|e| not_stored(&e))?;
        Ok(Body::disk(file, offset))
    }

    fn file(&self) -> Result<Arc<dyn SpillFile>, DbError> {
        let mut file = self.file.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(file) = &*file {
            return Ok(Arc::clone(file));
        }
        let storage = self.pool.storage.as_ref().ok_or_else(|| {
            DbError::Storage(
                "Los resultados abiertos ocupan toda la memoria permitida; cierra alguno o \
                 filtra la consulta"
                    .to_string(),
            )
        })?;
        let created: Arc<dyn SpillFile> = Arc::from(storage.create().map_err(|e| not_stored(&e))?);
        *file = Some(Arc::clone(&created));
        Ok(created)
    }
}

fn not_stored(err: &io::Error) -> DbError {
    DbError::Storage(match err.kind() {
        io::ErrorKind::StorageFull | io::ErrorKind::QuotaExceeded => {
            "El disco está lleno y las filas ya no caben en memoria. Libera espacio, cierra \
             otros resultados o filtra la consulta"
                .to_string()
        }
        _ => format!("No se pudieron guardar las filas en el archivo temporal: {err}"),
    })
}

impl std::fmt::Debug for RowSpace {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "RowSpace({} bytes in use)", self.pool.memory_used())
    }
}
