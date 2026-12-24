//! The vault of the system may ask the user for permission and wait for the answer without a
//! limit. Nothing here runs in the thread of the interface.

use std::collections::HashMap;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::mpsc::{channel, Receiver, Sender, TryRecvError};
use std::sync::{Arc, Weak};
use std::time::Duration;

use dbcraft_core::ConnectionConfig;
use dbcraft_storage::{AppStore, StorageError, StoreSource};
use uuid::Uuid;

use crate::runtime::vault_chain::{Chain, Done};

pub enum VaultEvent {
    /// The connection with its secrets.
    Resolved {
        request: Uuid,
        result: Result<Box<ConnectionConfig>, VaultFailure>,
    },
    Changed {
        request: Uuid,
        result: Result<Done, VaultFailure>,
    },
}

#[derive(Debug)]
pub struct VaultFailure {
    pub text: String,
    /// Another window had already changed the connection, and nothing was done.
    pub is_conflict: bool,
    /// Only the vault failed. A connection can be tried anyway: maybe it needs no password.
    pub is_only_vault: bool,
}

impl From<StorageError> for VaultFailure {
    fn from(err: StorageError) -> Self {
        Self {
            text: err.to_string(),
            is_only_vault: matches!(err, StorageError::Secret(_)),
            is_conflict: matches!(err, StorageError::ConnectionChanged),
        }
    }
}

impl From<String> for VaultFailure {
    fn from(text: String) -> Self {
        Self {
            text,
            is_only_vault: false,
            is_conflict: false,
        }
    }
}

/// Where the details of a connection come from.
#[derive(Clone)]
pub enum Details {
    /// What was saved the last time, whatever the window shows.
    Saved,
    /// What the form says, if its secrets are still the ones of what it was filled with.
    Typed(Chain),
}

impl Details {
    pub fn resolve(
        &self,
        store: &AppStore,
        config: &ConnectionConfig,
    ) -> Result<ConnectionConfig, StorageError> {
        match self {
            Self::Saved => store.resolve_saved(config),
            Self::Typed(chain) => store.resolve_version(config, chain.read().as_ref()),
        }
    }
}

/// A read that somebody is waiting for. Dropping it gives it up: if it has not started, the vault
/// is not asked. Its answer may still arrive, so whoever gets one has to compare `request`.
pub struct PendingRead {
    pub request: Uuid,
    _wanted: Arc<()>,
}

/// Each request has its own thread, because one that waits for the user must not stop the others
/// and a thread of the shared runtime would keep the app from closing. Those of the same
/// connection go one after another. Each one opens the database by itself, which nobody holds
/// while the vault waits.
pub struct Vault {
    ctx: egui::Context,
    tx: Sender<VaultEvent>,
    events: Receiver<VaultEvent>,
    /// The last request of each connection. The channel closes when it ends.
    last: HashMap<Uuid, Receiver<()>>,
}

impl Vault {
    pub fn new(ctx: egui::Context) -> Self {
        let (tx, events) = channel();
        Self {
            ctx,
            tx,
            events,
            last: HashMap::new(),
        }
    }

    pub fn resolve(
        &mut self,
        source: StoreSource,
        config: ConnectionConfig,
        details: Details,
    ) -> PendingRead {
        let (request, wanted) = (Uuid::new_v4(), Arc::new(()));
        let still_wanted = Arc::downgrade(&wanted);
        let id = config.id;
        let read = move || {
            Weak::upgrade(&still_wanted)?;
            let resolved = source
                .open()
                .and_then(|store| details.resolve(&store, &config));
            Some(resolved.map(Box::new))
        };
        let answer = move |result| VaultEvent::Resolved { request, result };
        self.start(id, read, answer);
        PendingRead {
            request,
            _wanted: wanted,
        }
    }

    /// `id` is the connection. Returns the number of the request.
    pub fn change(
        &mut self,
        id: Uuid,
        source: StoreSource,
        change: impl FnOnce(&AppStore) -> Result<Done, StorageError> + Send + 'static,
    ) -> Uuid {
        let request = Uuid::new_v4();
        let answer = move |result| VaultEvent::Changed { request, result };
        let work = move || Some(source.open().and_then(|store| change(&store)));
        self.start(id, work, answer);
        request
    }

    pub fn drain_events(&self) -> Vec<VaultEvent> {
        self.events.try_iter().collect()
    }

    pub fn wait_for_event(&self, longest: Duration) -> Option<VaultEvent> {
        self.events.recv_timeout(longest).ok()
    }

    /// Without an answer if `work` returns `None`.
    fn start<T: 'static>(
        &mut self,
        id: Uuid,
        work: impl FnOnce() -> Option<Result<T, StorageError>> + Send + 'static,
        answer: impl Fn(Result<T, VaultFailure>) -> VaultEvent + Clone + Send + 'static,
    ) {
        let ended = |last: &Receiver<()>| last.try_recv() == Err(TryRecvError::Disconnected);
        self.last.retain(|_, last| !ended(last));
        let (end, ends) = channel::<()>();
        let previous = self.last.insert(id, ends);
        let (tx, ctx, answered) = (self.tx.clone(), self.ctx.clone(), answer.clone());
        let thread = std::thread::Builder::new().name("dbcraft-vault".to_string());
        let started = thread.spawn(move || {
            if let Some(previous) = previous {
                // Nothing is ever sent: it returns when the other one ends.
                let _ = previous.recv();
            }
            // Without an answer, whoever is waiting would do it forever.
            let done = catch_unwind(AssertUnwindSafe(work));
            let result = match done {
                Ok(None) => return,
                Ok(Some(result)) => result.map_err(VaultFailure::from),
                Err(_) => Err("error interno al usar el llavero".to_string().into()),
            };
            let _ = tx.send(answered(result));
            ctx.request_repaint();
            drop(end);
        });
        if let Err(err) = started {
            let _ = self.tx.send(answer(Err(err.to_string().into())));
        }
    }
}

#[cfg(test)]
#[path = "vault_tests.rs"]
pub(crate) mod tests;
