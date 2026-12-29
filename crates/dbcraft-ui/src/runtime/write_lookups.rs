//! Looks at which other tables each proposal would change, before it is shown. It reads files and
//! connects to servers that may never answer, so it is always out of the thread that decides.

use std::collections::VecDeque;
use std::sync::Arc;
use std::time::Duration;

use dbcraft_core::{ConnectionConfig, DriverRegistry, Foresight};
use dbcraft_storage::StoreSource;
use tokio::runtime::Handle;
use tokio::task::AbortHandle;
use tokio::time::timeout;
use uuid::Uuid;

use crate::runtime::vault_turn::VaultTurn;
use crate::runtime::write_run::unlock;
use crate::state::write_review::WriteProposal;

/// For each one, with the vault and the connection.
pub(super) const TIME: Duration = Duration::from_secs(4);

type Tell = Arc<dyn Fn(Uuid, Foresight) + Send + Sync>;

/// One at a time. There are never more than proposals can wait.
pub struct Lookups {
    source: StoreSource,
    registry: DriverRegistry,
    runtime: Handle,
    vault: VaultTurn,
    tell: Tell,
    queue: VecDeque<(ConnectionConfig, Box<WriteProposal>)>,
    current: Option<(Box<WriteProposal>, AbortHandle)>,
}

impl Lookups {
    /// `tell` is called from another thread when one ends. Whoever hears it asks for the proposal
    /// with `take`.
    pub fn new(
        source: StoreSource,
        registry: DriverRegistry,
        runtime: Handle,
        vault: VaultTurn,
        tell: impl Fn(Uuid, Foresight) + Send + Sync + 'static,
    ) -> Self {
        Self {
            source,
            registry,
            runtime,
            vault,
            tell: Arc::new(tell),
            queue: VecDeque::new(),
            current: None,
        }
    }

    pub fn add(&mut self, config: ConnectionConfig, proposal: WriteProposal) {
        self.queue.push_back((config, Box::new(proposal)));
    }

    /// Forgets the ones that nobody waits for any more, and goes on with the next one.
    pub fn tend(&mut self, is_waiting: impl Fn(Uuid) -> bool) {
        self.queue.retain(|(_, proposal)| is_waiting(proposal.id()));
        if let Some((_, task)) = self.current.take_if(|(p, _)| !is_waiting(p.id())) {
            task.abort();
        }
        if self.current.is_none() {
            if let Some((config, proposal)) = self.queue.pop_front() {
                let task = self.start(config, &proposal);
                self.current = Some((proposal, task));
            }
        }
    }

    /// `None` if it was forgotten: the result came too late.
    pub fn take(&mut self, id: Uuid) -> Option<Box<WriteProposal>> {
        let (proposal, _) = self.current.take_if(|(p, _)| p.id() == id)?;
        Some(proposal)
    }

    fn start(&self, config: ConnectionConfig, proposal: &WriteProposal) -> AbortHandle {
        let (source, registry) = (self.source.clone(), self.registry.clone());
        let (vault, tell) = (self.vault.clone(), Arc::clone(&self.tell));
        let (id, target) = (proposal.id(), proposal.target().clone());
        let statements = proposal.sql_statements().into_iter();
        let statements: Vec<_> = statements.map(str::to_string).collect();
        let looking = async move {
            let statements: Vec<_> = statements.iter().map(String::as_str).collect();
            if !registry.connects_to_foresee(&config, &statements) {
                return registry.foresee(&config, &statements).await.ok();
            }
            let reading = vault.look(target.connection_id)?;
            let ready = unlock(source, target, Some(reading)).await;
            registry.foresee(&ready.ok()?, &statements).await.ok()
        };
        // The clock can only be made inside of the runtime.
        let task = self
            .runtime
            .spawn(async move { timeout(TIME, looking).await });
        let abort = task.abort_handle();
        self.runtime.spawn(async move {
            // Not being able to look is no reason to stop, but it is said: the engine counts, and
            // refuses again, before saving.
            let found = task.await.ok().and_then(Result::ok).flatten();
            tell(
                id,
                found.unwrap_or(Foresight {
                    incomplete: true,
                    ..Foresight::default()
                }),
            );
        });
        abort
    }
}

impl Drop for Lookups {
    fn drop(&mut self) {
        if let Some((_, task)) = &self.current {
            task.abort();
        }
    }
}
