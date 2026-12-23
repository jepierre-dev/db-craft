use std::sync::{Arc, Mutex, PoisonError};

use dbcraft_core::domain::schema::SchemaModel;
use dbcraft_core::EngineKind;

use crate::SchemaIndex;

/// Holds the index in use while another one is being built somewhere else.
#[derive(Debug)]
pub struct IndexSlot(Mutex<Arc<SchemaIndex>>);

impl IndexSlot {
    /// Without a schema yet: keywords and functions work from the start.
    pub fn new(engine: EngineKind) -> Self {
        let empty = Arc::new(SchemaModel::empty(engine));
        Self(Mutex::new(Arc::new(SchemaIndex::build(empty))))
    }

    /// Never waits for `update`, except for the instant of the change.
    pub fn get(&self) -> Arc<SchemaIndex> {
        let current = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        Arc::clone(&current)
    }

    /// Builds the index of `model` and replaces the current one. It takes a while, so it belongs
    /// in a background task. Does nothing if that model is already the current one.
    pub fn update(&self, model: &Arc<SchemaModel>) {
        if Arc::ptr_eq(self.get().model(), model) {
            return;
        }
        let mut index = Arc::new(SchemaIndex::build(Arc::clone(model)));
        {
            let mut current = self.0.lock().unwrap_or_else(PoisonError::into_inner);
            std::mem::swap(&mut *current, &mut index);
        }
        // The previous one is freed here, without the lock.
        drop(index);
    }
}
