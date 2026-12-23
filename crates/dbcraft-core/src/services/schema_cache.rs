use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use crate::domain::schema::SchemaModel;
use crate::domain::{DbError, TxState};
use crate::ports::DatabaseSession;

/// Room for about 18,000 tables of ten columns, at the 7 KB that each one was measured to take.
pub const DEFAULT_LIMIT: usize = 128 * 1024 * 1024;

/// The schema of one connection, kept in memory only: defaults and comments may contain
/// sensitive data. Create another one for each connection.
///
/// `get` never waits for the database. `refresh` does, so it belongs in a background task with
/// a session of its own; meanwhile everybody keeps the previous version. Applying a migration
/// must never rely on it.
///
/// Freeing a large model takes a while, and whoever drops the last copy pays for it.
pub struct SchemaCache {
    limit: usize,
    current: Mutex<Option<CachedSchema>>,
    refreshing: AtomicBool,
}

#[derive(Debug, Clone)]
pub struct CachedSchema {
    pub model: Arc<SchemaModel>,
    /// `None` if the engine cannot tell whether the schema has changed.
    version: Option<String>,
    confirmed: Instant,
}

impl CachedSchema {
    /// Time since the database last confirmed that this is its schema.
    pub fn age(&self) -> Duration {
        self.confirmed.elapsed()
    }

    /// Whether the next refresh can find out that nothing has changed without reading it all.
    pub fn has_version(&self) -> bool {
        self.version.is_some()
    }
}

#[derive(Debug, Clone)]
pub enum Refresh {
    /// Nothing has changed, so nothing was read.
    Unchanged(CachedSchema),
    Updated(CachedSchema),
    /// Too big to stay in memory. Whoever asked can use it, and the next time it is read again.
    TooLarge(Arc<SchemaModel>),
    /// Somebody else is already doing it.
    InProgress,
}

impl Default for SchemaCache {
    fn default() -> Self {
        Self::with_limit(DEFAULT_LIMIT)
    }
}

impl SchemaCache {
    /// `limit` is in bytes, as estimated by `SchemaModel::heap_size`.
    pub fn with_limit(limit: usize) -> Self {
        Self {
            limit,
            current: Mutex::new(None),
            refreshing: AtomicBool::new(false),
        }
    }

    /// The last version read, whatever its age.
    pub fn get(&self) -> Option<CachedSchema> {
        self.lock().clone()
    }

    pub fn clear(&self) {
        self.replace(None);
    }

    /// The previous model is freed after unlocking, so that `get` does not wait for it.
    fn replace(&self, new: Option<CachedSchema>) {
        let previous = std::mem::replace(&mut *self.lock(), new);
        drop(previous);
    }

    /// Reads the schema again only if it has changed, or if there is no way to know.
    pub async fn refresh(&self, session: &mut dyn DatabaseSession) -> Result<Refresh, DbError> {
        if self.refreshing.swap(true, Ordering::AcqRel) {
            return Ok(Refresh::InProgress);
        }
        let _done = Done(&self.refreshing);
        // It would see changes that may never be committed.
        if session.tx_state() != TxState::Idle {
            return Err(DbError::UnsupportedOperation(
                "no se puede guardar en memoria el esquema de una sesión con una transacción \
                 abierta"
                    .to_string(),
            ));
        }
        let confirmed = Instant::now();
        // The version goes first. If the schema changes right after, the model is newer than
        // its version, and the next refresh notices.
        let version = session.schema_version().await?;
        if version.is_some() {
            let mut current = self.lock();
            if let Some(cached) = current.as_mut().filter(|c| c.version == version) {
                cached.confirmed = confirmed;
                return Ok(Refresh::Unchanged(cached.clone()));
            }
        }
        let model = Arc::new(session.read_schema().await?);
        if model.heap_size() > self.limit {
            self.clear();
            return Ok(Refresh::TooLarge(model));
        }
        let cached = CachedSchema {
            model,
            version,
            confirmed,
        };
        self.replace(Some(cached.clone()));
        Ok(Refresh::Updated(cached))
    }

    fn lock(&self) -> MutexGuard<'_, Option<CachedSchema>> {
        // It is replaced as a whole, so it is valid even if another thread panicked.
        self.current.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Also when the refresh is abandoned halfway.
struct Done<'a>(&'a AtomicBool);

impl Drop for Done<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}
