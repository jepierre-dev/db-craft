use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};

use dbcraft_core::ConnectionConfig;
use dbcraft_storage::{ConnectionVersion, SecretReader};
use tokio::sync::{oneshot, Mutex as AsyncMutex, Semaphore};
use uuid::Uuid;

use crate::gate::CallError;

/// Connections whose secret is being read at the same time. Each one takes a thread.
const MAX_READS: usize = 8;

/// The credential vault. On some systems it asks the user before answering, and nothing can stop
/// a read once it has started. So each one has a thread of its own, which whoever asked may stop
/// waiting for, and there is never more than one for the same connection.
#[derive(Clone)]
pub(crate) struct Vault {
    secrets: SecretReader,
    reading: Arc<Mutex<HashMap<Uuid, Arc<AsyncMutex<()>>>>>,
    room: Arc<Semaphore>,
}

impl Vault {
    pub fn new(secrets: SecretReader) -> Self {
        Self {
            secrets,
            reading: Arc::default(),
            room: Arc::new(Semaphore::new(MAX_READS)),
        }
    }

    /// Adds its secrets to a connection. It has no limit of time, but it can be dropped.
    pub async fn unlock(
        &self,
        config: ConnectionConfig,
        version: ConnectionVersion,
    ) -> Result<ConnectionConfig, CallError> {
        let alone = {
            let mut reading = self.reading.lock().unwrap_or_else(PoisonError::into_inner);
            Arc::clone(reading.entry(config.id).or_default())
        };
        // In this order, so that those waiting for the same connection take no room.
        let alone = alone.lock_owned().await;
        let room = Arc::clone(&self.room).acquire_owned().await;
        let (sender, answer) = oneshot::channel();
        let secrets = self.secrets.clone();
        let read = move || {
            let result = secrets.resolve(&config, &version);
            drop((alone, room));
            let _ = sender.send(result);
        };
        // Not in the threads of the runtime, which waits for them when it ends.
        let started = std::thread::Builder::new().spawn(read);
        match (started, answer.await) {
            (Ok(_), Ok(Ok(config))) => Ok(config),
            _ => {
                eprintln!("dbcraft-mcp: fallo al leer el llavero del sistema");
                Err(CallError::Storage)
            }
        }
    }
}
