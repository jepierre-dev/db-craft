use dbcraft_core::domain::schema::SchemaModel;
use dbcraft_core::{
    AgentAccess, ConnectionConfig, GuardedAction, GuardedRequest, GuardedRows, ReadLimits,
};
use dbcraft_storage::{AgentCall, ProposalContent, ProposalStatus};
use tokio::sync::SemaphorePermit;
use tokio::time::{timeout, Instant};
use uuid::Uuid;

use crate::desk::{Delivery, Outgoing};
use crate::gate::{CallError, Gate};
use crate::limits::Limits;
use crate::server::Server;
use crate::supervise::{cancelled, CancelSignal, Supervisor};

/// A call in progress. It is the only thing tools have to reach a database, so none of them can
/// skip the permissions, the record or the limits.
pub(super) struct Job<'a> {
    server: &'a Server,
    signal: CancelSignal,
    template: AgentCall,
    started: Instant,
    /// Entries of the activity record that have to be closed at the end. `None` once a proposal
    /// has taken its own, which stays open until the user answers.
    entries: Option<Vec<i64>>,
}

/// Proof that the connection was allowed, and for what. It has no password yet.
pub(super) struct Granted {
    pub config: ConnectionConfig,
    access: AgentAccess,
}

impl<'a> Job<'a> {
    pub fn new(
        server: &'a Server,
        signal: CancelSignal,
        template: AgentCall,
        started: Instant,
    ) -> Self {
        Self {
            server,
            signal,
            template,
            started,
            entries: Some(Vec::new()),
        }
    }

    pub fn into_entries(self) -> Option<Vec<i64>> {
        self.entries
    }

    pub fn limits(&self) -> &Limits {
        &self.server.limits
    }

    pub async fn connections(&self) -> Result<Vec<(ConnectionConfig, AgentAccess)>, CallError> {
        self.server.gate.connections().await
    }

    /// Checks the permission and records the call. If it cannot be recorded, it is not done.
    pub async fn authorize(
        &mut self,
        reference: &str,
        access: AgentAccess,
    ) -> Result<Granted, CallError> {
        let config = self.server.gate.find(reference, access).await?;
        self.record((config.id, config.name.clone())).await?;
        Gate::check_path(&config)?;
        Ok(Granted { config, access })
    }

    async fn record(&mut self, connection: (Uuid, String)) -> Result<(), CallError> {
        let call = AgentCall {
            connection: Some(connection),
            ..self.template.clone()
        };
        let entry = self.server.gate.begin(call).await?;
        self.entries.get_or_insert_default().push(entry);
        Ok(())
    }

    /// Records the call and tells what the connection allows. It opens nothing.
    pub async fn admit(
        &mut self,
        reference: &str,
    ) -> Result<(ConnectionConfig, AgentAccess), CallError> {
        let (config, access) = self.server.gate.look_up(reference).await?;
        self.record((config.id, config.name.clone())).await?;
        Ok((config, access))
    }

    /// The same for a question about a proposal. `false` if this process did not make it.
    pub async fn admit_proposal(&mut self, id: Uuid) -> Result<bool, CallError> {
        let Some(connection) = self.server.gate.proposed_for(id).await? else {
            return Ok(false);
        };
        self.record(connection).await?;
        Ok(true)
    }

    /// Leaves a change for the user to decide, in a connection already admitted.
    pub async fn deliver(
        &mut self,
        content: ProposalContent,
        config: &ConnectionConfig,
    ) -> Result<Delivery, CallError> {
        Gate::check_path(config)?;
        let recorded = self.entries.as_ref().and_then(|entries| entries.last());
        let outgoing = Outgoing {
            content,
            connection_name: config.name.clone(),
            entry: *recorded.ok_or(CallError::Storage)?,
            started: self.started,
        };
        let max = self.limits().max_proposals;
        let delivery = self.server.gate.deliver(outgoing, max).await?;
        if matches!(delivery, Delivery::Sent(_)) {
            self.entries = None;
        }
        Ok(delivery)
    }

    pub async fn proposal(&self, id: Uuid) -> Result<Option<ProposalStatus>, CallError> {
        self.server.gate.proposal(id).await
    }

    pub async fn withdraw(&self, id: Uuid) -> Result<Option<ProposalStatus>, CallError> {
        self.server.gate.withdraw(id).await
    }

    /// Name the client gives to itself.
    pub fn client(&self) -> Option<String> {
        self.template.client.clone()
    }

    pub fn is_cancelled(&self) -> bool {
        *self.signal.borrow()
    }

    pub async fn cancelled(&self) {
        cancelled(self.signal.clone()).await;
    }

    pub async fn read_schema(&self, granted: &Granted) -> Result<SchemaModel, CallError> {
        let config = self.unlock(granted).await?;
        let _turn = self.turn(granted).await?;
        let deadline = Instant::now() + self.server.limits.schema_timeout;
        let supervisor = self.supervisor(&config, granted, deadline);
        let engines = &self.server.engines;
        let mut session = supervisor
            .run(engines.open_for_schema(&config), None)
            .await?;
        let cancel = session.cancel_handle();
        let work = async move {
            let model = session.read_schema().await;
            let _ = session.close().await;
            model
        };
        let model = supervisor.run(work, Some(cancel)).await?;
        self.server
            .gate
            .check_again(&config, granted.access)
            .await?;
        Ok(model)
    }

    /// Runs SQL written by the agent.
    pub async fn read_rows(
        &self,
        granted: &Granted,
        sql: String,
        action: GuardedAction,
        limits: ReadLimits,
    ) -> Result<GuardedRows, CallError> {
        let config = self.unlock(granted).await?;
        let _turn = self.turn(granted).await?;
        let deadline = Instant::now() + limits.timeout;
        let supervisor = self.supervisor(&config, granted, deadline);
        let engines = &self.server.engines;
        let session = supervisor.run(engines.open_guarded(&config), None).await?;
        let cancel = session.cancel_handle();
        let request = GuardedRequest {
            sql,
            action,
            limits: ReadLimits {
                timeout: supervisor.remaining(),
                ..limits
            },
        };
        let rows = supervisor.run(session.read(request), Some(cancel)).await?;
        // The user may have changed their mind while it ran.
        self.server
            .gate
            .check_again(&config, granted.access)
            .await?;
        Ok(rows)
    }

    /// Before taking a turn: a vault waiting for the user must not leave the others without one.
    async fn unlock(&self, granted: &Granted) -> Result<ConnectionConfig, CallError> {
        let limit = self.server.limits.vault_timeout;
        let work = self
            .server
            .gate
            .unlock(&granted.config, granted.access, limit);
        self.supervisor(&granted.config, granted, Instant::now() + limit)
            .wait(work)
            .await
    }

    fn supervisor<'s>(
        &'s self,
        config: &'s ConnectionConfig,
        granted: &Granted,
        deadline: Instant,
    ) -> Supervisor<'s> {
        Supervisor {
            gate: &self.server.gate,
            config,
            needed: granted.access,
            signal: self.signal.clone(),
            deadline,
        }
    }

    /// Waits for a turn and checks the permission again: the vault and the queue take time, and
    /// the user may have pointed the connection to another server.
    async fn turn(&self, granted: &Granted) -> Result<SemaphorePermit<'_>, CallError> {
        let wait = timeout(
            self.server.limits.queue_timeout,
            self.server.turns.acquire(),
        );
        let turn = tokio::select! {
            turn = wait => match turn {
                Ok(Ok(turn)) => turn,
                _ => return Err(CallError::Busy),
            },
            () = cancelled(self.signal.clone()) => return Err(CallError::Cancelled),
        };
        let gate = &self.server.gate;
        gate.check_again(&granted.config, granted.access).await?;
        Ok(turn)
    }
}
